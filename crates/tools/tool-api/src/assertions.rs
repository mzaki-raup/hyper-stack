//! Assertions without code (docs/tools/api-client.md §8): a request's
//! table of checks - what to look at, a comparison, the expected value -
//! run against the response beside the scripts' `pm.test` calls.
//!
//! Evaluation is a pure function over the response, so it runs on the
//! blocking pool with the scripts and is tested without a server.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::script::TestResult;

/// What an assertion looks at.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    #[default]
    Status,
    Header,
    JsonPath,
    Body,
    Time,
    Size,
}

impl Source {
    pub const ALL: [Source; 6] = [
        Source::Status,
        Source::Header,
        Source::JsonPath,
        Source::Body,
        Source::Time,
        Source::Size,
    ];

    pub fn label_key(self) -> &'static str {
        match self {
            Source::Status => "api-assert-source-status",
            Source::Header => "api-assert-source-header",
            Source::JsonPath => "api-assert-source-json",
            Source::Body => "api-assert-source-body",
            Source::Time => "api-assert-source-time",
            Source::Size => "api-assert-source-size",
        }
    }

    /// The name a generated Postman test uses; the app's own labels come
    /// from Fluent through [`Source::label_key`].
    fn english(self) -> &'static str {
        match self {
            Source::Status => "Status",
            Source::Header => "Header",
            Source::JsonPath => "JSON path",
            Source::Body => "Body",
            Source::Time => "Response time",
            Source::Size => "Size",
        }
    }

    /// A header's name or a JSON path; the other sources are the whole
    /// of what they name.
    pub fn takes_target(self) -> bool {
        matches!(self, Source::Header | Source::JsonPath)
    }

    /// The comparisons that mean something for this source.
    pub fn ops(self) -> &'static [Op] {
        use Op::*;
        match self {
            Source::Status => &[Equals, NotEquals, Less, Greater],
            Source::Header => &[
                Equals,
                NotEquals,
                Contains,
                NotContains,
                Matches,
                Exists,
                NotExists,
            ],
            Source::JsonPath => &[
                Equals,
                NotEquals,
                Contains,
                NotContains,
                Matches,
                Less,
                Greater,
                Exists,
                NotExists,
                IsType,
                Length,
            ],
            Source::Body => &[Equals, NotEquals, Contains, NotContains, Matches],
            Source::Time => &[Less, Greater],
            Source::Size => &[Equals, Less, Greater],
        }
    }
}

/// How the value is compared with what is expected.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Op {
    #[default]
    Equals,
    NotEquals,
    Contains,
    NotContains,
    Matches,
    Less,
    Greater,
    Exists,
    NotExists,
    IsType,
    Length,
}

impl Op {
    pub fn label_key(self) -> &'static str {
        match self {
            Op::Equals => "api-assert-op-equals",
            Op::NotEquals => "api-assert-op-not-equals",
            Op::Contains => "api-assert-op-contains",
            Op::NotContains => "api-assert-op-not-contains",
            Op::Matches => "api-assert-op-matches",
            Op::Less => "api-assert-op-less",
            Op::Greater => "api-assert-op-greater",
            Op::Exists => "api-assert-op-exists",
            Op::NotExists => "api-assert-op-not-exists",
            Op::IsType => "api-assert-op-type",
            Op::Length => "api-assert-op-length",
        }
    }

    fn english(self) -> &'static str {
        match self {
            Op::Equals => "equals",
            Op::NotEquals => "does not equal",
            Op::Contains => "contains",
            Op::NotContains => "does not contain",
            Op::Matches => "matches",
            Op::Less => "is less than",
            Op::Greater => "is greater than",
            Op::Exists => "exists",
            Op::NotExists => "does not exist",
            Op::IsType => "is of type",
            Op::Length => "has length",
        }
    }

    /// Exists and its opposite compare with nothing.
    pub fn takes_expected(self) -> bool {
        !matches!(self, Op::Exists | Op::NotExists)
    }
}

/// One row of a request's Assertions table.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Assertion {
    pub enabled: bool,
    pub source: Source,
    /// A header's name or a JSON path; empty for the other sources.
    pub target: String,
    pub op: Op,
    pub expected: String,
}

impl Assertion {
    /// The row Add Assertion makes: the check most requests start with.
    pub fn new() -> Self {
        Self {
            enabled: true,
            expected: "200".into(),
            ..Self::default()
        }
    }

    /// After another source is picked: a comparison the new source does
    /// not have gives way to its first, and a header's name or a path is
    /// not kept by a source that takes neither, where it could not be
    /// seen to be removed.
    pub fn source_changed(&mut self) {
        if !self.source.ops().contains(&self.op) {
            self.op = self.source.ops()[0];
        }
        if !self.source.takes_target() {
            self.target.clear();
        }
    }

    /// "Status equals 200", "Header Content-Type contains json": the
    /// result's name in the Tests tab, from the labels `source` and `op`
    /// are shown with.
    pub fn name(&self, source: &str, op: &str) -> String {
        let mut out = source.to_string();
        for part in [
            self.source.takes_target().then_some(self.target.trim()),
            Some(op),
            self.op.takes_expected().then_some(self.expected.trim()),
        ]
        .into_iter()
        .flatten()
        .filter(|p| !p.is_empty())
        {
            out.push(' ');
            out.push_str(part);
        }
        out
    }
}

/// The parts of a response an assertion can look at.
pub struct Reply<'a> {
    pub status: u16,
    pub headers: &'a [(String, String)],
    pub body: &'a str,
    pub millis: u64,
    pub size: usize,
}

/// Run each `(name, assertion)` against `reply`. The caller has resolved
/// the variables in each target and expected value, and left disabled
/// rows out.
pub fn evaluate(list: &[(String, Assertion)], reply: &Reply<'_>) -> Vec<TestResult> {
    // The body is parsed once, and only when a row asks for a path.
    let mut json: Option<Result<Value, String>> = None;
    list.iter()
        .map(|(name, a)| {
            let outcome = actual(a, reply, &mut json).and_then(|v| compare(a, v.as_ref()));
            TestResult {
                name: name.clone(),
                passed: outcome.is_ok(),
                message: outcome.err().unwrap_or_default(),
            }
        })
        .collect()
}

/// The value the assertion looks at; `None` when the header or the path
/// is not there, which only Exists and its opposite accept.
fn actual(
    a: &Assertion,
    reply: &Reply<'_>,
    json: &mut Option<Result<Value, String>>,
) -> Result<Option<Value>, String> {
    Ok(match a.source {
        Source::Status => Some(Value::from(reply.status)),
        Source::Time => Some(Value::from(reply.millis)),
        Source::Size => Some(Value::from(reply.size)),
        Source::Body => Some(Value::from(reply.body)),
        Source::Header => {
            let name = a.target.trim();
            if name.is_empty() {
                return Err("no header is named".into());
            }
            reply
                .headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(name))
                .map(|(_, v)| Value::from(v.as_str()))
        }
        Source::JsonPath => {
            let steps = parse_path(&a.target)?;
            let root = json
                .get_or_insert_with(|| {
                    serde_json::from_str::<Value>(reply.body).map_err(|e| e.to_string())
                })
                .as_ref()
                .map_err(|e| format!("the body is not JSON: {e}"))?;
            lookup(root, &steps).cloned()
        }
    })
}

fn compare(a: &Assertion, value: Option<&Value>) -> Result<(), String> {
    let expected = a.expected.trim();
    let value = match (a.op, value) {
        (Op::Exists, Some(_)) | (Op::NotExists, None) => return Ok(()),
        (Op::Exists, None) => return Err(missing(a)),
        (Op::NotExists, Some(v)) => return Err(got(v)),
        (_, None) => return Err(missing(a)),
        (_, Some(v)) => v,
    };
    let pass = match a.op {
        Op::Equals => equals(a.source, value, expected),
        Op::NotEquals => !equals(a.source, value, expected),
        Op::Contains => contains(value, expected),
        Op::NotContains => !contains(value, expected),
        Op::Matches => regex::Regex::new(expected)
            .map_err(|e| format!("not a regular expression: {e}"))?
            .is_match(&text(value)),
        Op::Less => number(value)? < expected_number(expected)?,
        Op::Greater => number(value)? > expected_number(expected)?,
        Op::IsType => type_name(value) == normal_type(expected),
        Op::Length => {
            let want: usize = expected
                .parse()
                .map_err(|_| format!("\"{expected}\" is not a length"))?;
            let have = match value {
                Value::String(s) => s.chars().count(),
                Value::Array(a) => a.len(),
                Value::Object(o) => o.len(),
                other => return Err(format!("{} has no length", type_name(other))),
            };
            if have != want {
                return Err(format!("got length {have}"));
            }
            true
        }
        Op::Exists | Op::NotExists => true,
    };
    if pass {
        Ok(())
    } else if a.op == Op::IsType {
        Err(format!("got {}", type_name(value)))
    } else {
        Err(got(value))
    }
}

fn missing(a: &Assertion) -> String {
    match a.source {
        Source::Header => format!("the response has no {} header", a.target.trim()),
        _ => format!("nothing at {}", a.target.trim()),
    }
}

/// "got …", cut to a line: a body can be megabytes.
fn got(value: &Value) -> String {
    const SHOWN: usize = 120;
    let t = text(value);
    if t.chars().count() > SHOWN {
        let cut: String = t.chars().take(SHOWN).collect();
        format!("got {cut}…")
    } else {
        format!("got {t}")
    }
}

/// A value as it is compared and shown: a string as itself, anything else
/// as its JSON.
fn text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn equals(source: Source, value: &Value, expected: &str) -> bool {
    // "2xx": any status of that hundred.
    if source == Source::Status
        && let Some(class) = status_class(expected)
    {
        return value.as_u64().is_some_and(|code| code / 100 == class);
    }
    // 1 and 1.0 are the same number; "1" the string is not compared as one.
    if let (Value::Number(n), Ok(want)) = (value, expected.parse::<f64>()) {
        return n.as_f64() == Some(want);
    }
    text(value) == expected
}

fn status_class(expected: &str) -> Option<u64> {
    let b = expected.as_bytes();
    (b.len() == 3 && b[0].is_ascii_digit() && b[1..].eq_ignore_ascii_case(b"xx"))
        .then(|| u64::from(b[0] - b'0'))
}

fn contains(value: &Value, expected: &str) -> bool {
    match value {
        Value::Array(items) => items.iter().any(|v| text(v) == expected),
        other => text(other).contains(expected),
    }
}

fn number(value: &Value) -> Result<f64, String> {
    match value {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
    .ok_or_else(|| format!("{} is not a number", got(value).trim_start_matches("got ")))
}

fn expected_number(expected: &str) -> Result<f64, String> {
    expected
        .parse()
        .map_err(|_| format!("\"{expected}\" is not a number"))
}

fn type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn normal_type(expected: &str) -> String {
    match expected.to_ascii_lowercase().as_str() {
        "bool" => "boolean".into(),
        "int" | "integer" | "float" => "number".into(),
        other => other.into(),
    }
}

/// One step of a path: a key of an object or a place in an array (from
/// the end when negative).
#[derive(Debug, Clone, PartialEq, Eq)]
enum Step {
    Key(String),
    Index(i64),
}

/// The subset of JSONPath the table takes: `$.a.b`, `$.a[0]`, `$.a[-1]`,
/// `$['a b']`, with the leading `$.` optional (`data.id`). No wildcards,
/// slices or filters - a script does those.
fn parse_path(path: &str) -> Result<Vec<Step>, String> {
    let bad = || format!("\"{}\" is not a path", path.trim());
    let mut rest = path.trim();
    if rest.is_empty() {
        return Err("no path is given".into());
    }
    rest = rest.strip_prefix('$').unwrap_or(rest);
    let mut steps = Vec::new();
    let mut first = true;
    while !rest.is_empty() {
        if let Some(inner) = rest.strip_prefix('[') {
            let end = inner.find(']').ok_or_else(bad)?;
            let token = inner[..end].trim();
            let quoted = token
                .strip_prefix('\'')
                .and_then(|t| t.strip_suffix('\''))
                .or_else(|| token.strip_prefix('"').and_then(|t| t.strip_suffix('"')));
            steps.push(match quoted {
                Some(key) => Step::Key(key.to_string()),
                None => Step::Index(token.parse().map_err(|_| bad())?),
            });
            rest = &inner[end + 1..];
        } else {
            let name = match rest.strip_prefix('.') {
                Some(after) => after,
                None if first => rest,
                None => return Err(bad()),
            };
            let end = name.find(['.', '[']).unwrap_or(name.len());
            if end == 0 {
                return Err(bad());
            }
            steps.push(Step::Key(name[..end].to_string()));
            rest = &name[end..];
        }
        first = false;
    }
    Ok(steps)
}

fn lookup<'a>(root: &'a Value, steps: &[Step]) -> Option<&'a Value> {
    steps.iter().try_fold(root, |at, step| match step {
        Step::Key(key) => at.get(key.as_str()),
        Step::Index(i) => {
            let items = at.as_array()?;
            let place = if *i < 0 {
                items.len().checked_sub(i.unsigned_abs() as usize)?
            } else {
                *i as usize
            };
            items.get(place)
        }
    })
}

/// The table as Postman tests, for a collection exported to Postman,
/// which has no table of its own. Empty when no row is enabled.
pub fn to_script(list: &[Assertion]) -> String {
    let mut out = String::new();
    for a in list.iter().filter(|a| a.enabled) {
        let Some(check) = js_check(a) else { continue };
        let name = a.name(a.source.english(), a.op.english());
        out.push_str(&format!(
            "pm.test({}, function () {{ {check}; }});\n",
            js_string(&name)
        ));
    }
    out
}

fn js_string(s: &str) -> String {
    Value::from(s).to_string()
}

/// The chai expectation for one row, or `None` for a path that is not one.
fn js_check(a: &Assertion) -> Option<String> {
    let expected = a.expected.trim();
    let value = match a.source {
        Source::Status => "pm.response.code".to_string(),
        Source::Time => "pm.response.responseTime".to_string(),
        Source::Size => "pm.response.responseSize".to_string(),
        Source::Body => "pm.response.text()".to_string(),
        Source::Header => format!("pm.response.headers.get({})", js_string(a.target.trim())),
        Source::JsonPath => {
            let mut v = "pm.response.json()".to_string();
            for step in parse_path(&a.target).ok()? {
                match step {
                    Step::Key(k) => v.push_str(&format!("[{}]", js_string(&k))),
                    Step::Index(i) if i < 0 => v = format!("{v}.slice({i})[0]"),
                    Step::Index(i) => v.push_str(&format!("[{i}]")),
                }
            }
            v
        }
    };
    // A number where the value is one, so `200` is not compared with "200".
    let numeric = !matches!(a.source, Source::Header | Source::Body);
    let literal = match expected.parse::<f64>() {
        Ok(_) if numeric => expected.to_string(),
        _ => js_string(expected),
    };
    Some(match a.op {
        Op::Equals | Op::NotEquals => {
            let not = if a.op == Op::NotEquals { "not." } else { "" };
            match status_class(expected).filter(|_| a.source == Source::Status) {
                Some(class) => {
                    format!("pm.expect(Math.floor({value} / 100)).to.{not}eql({class})")
                }
                None => format!("pm.expect({value}).to.{not}eql({literal})"),
            }
        }
        Op::Contains => format!("pm.expect({value}).to.include({literal})"),
        Op::NotContains => format!("pm.expect({value}).to.not.include({literal})"),
        Op::Matches => format!(
            "pm.expect({value}).to.match(new RegExp({}))",
            js_string(expected)
        ),
        Op::Less => format!("pm.expect({value}).to.be.below({literal})"),
        Op::Greater => format!("pm.expect({value}).to.be.above({literal})"),
        Op::Exists => format!("pm.expect({value}).to.not.be.undefined"),
        Op::NotExists => format!("pm.expect({value}).to.be.undefined"),
        Op::IsType => format!(
            "pm.expect({value}).to.be.a({})",
            js_string(&normal_type(expected))
        ),
        Op::Length => format!("pm.expect({value}).to.have.lengthOf({literal})"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const BODY: &str = r#"{"id": 7, "name": "Ada", "ratio": 1.0, "ok": true, "none": null,
        "tags": ["a", "b", "c"], "user": {"roles": [{"name": "admin"}, {"name": "dev"}]},
        "a b": {"c.d": 5}}"#;

    fn reply<'a>(headers: &'a [(String, String)], body: &'a str) -> Reply<'a> {
        Reply {
            status: 201,
            headers,
            body,
            millis: 140,
            size: body.len(),
        }
    }

    fn run(source: Source, target: &str, op: Op, expected: &str) -> Result<(), String> {
        let headers = vec![(
            "Content-Type".to_string(),
            "application/json; charset=utf-8".to_string(),
        )];
        let a = Assertion {
            enabled: true,
            source,
            target: target.into(),
            op,
            expected: expected.into(),
        };
        let r = evaluate(&[("check".into(), a)], &reply(&headers, BODY)).remove(0);
        assert_eq!(r.name, "check");
        if r.passed { Ok(()) } else { Err(r.message) }
    }

    #[test]
    fn a_status_is_compared_as_a_number_or_by_its_hundred() {
        assert!(run(Source::Status, "", Op::Equals, "201").is_ok());
        assert!(run(Source::Status, "", Op::Equals, "2xx").is_ok());
        assert!(run(Source::Status, "", Op::Equals, "2XX").is_ok());
        assert!(run(Source::Status, "", Op::NotEquals, "4xx").is_ok());
        assert!(run(Source::Status, "", Op::Less, "300").is_ok());
        assert!(run(Source::Status, "", Op::Greater, "199").is_ok());
        assert_eq!(
            run(Source::Status, "", Op::Equals, "200").unwrap_err(),
            "got 201"
        );
        assert_eq!(
            run(Source::Status, "", Op::Equals, "4xx").unwrap_err(),
            "got 201"
        );
    }

    #[test]
    fn a_header_is_found_whatever_its_case() {
        assert!(run(Source::Header, "content-type", Op::Contains, "json").is_ok());
        assert!(run(Source::Header, "Content-Type", Op::Exists, "").is_ok());
        assert!(run(Source::Header, "X-Trace", Op::NotExists, "").is_ok());
        assert!(run(Source::Header, "Content-Type", Op::Matches, "^application/").is_ok());
        assert!(run(Source::Header, "Content-Type", Op::NotContains, "xml").is_ok());
        assert_eq!(
            run(Source::Header, "X-Trace", Op::Equals, "1").unwrap_err(),
            "the response has no X-Trace header"
        );
        assert_eq!(
            run(Source::Header, " ", Op::Exists, "").unwrap_err(),
            "no header is named"
        );
    }

    #[test]
    fn a_json_path_reaches_into_objects_and_arrays() {
        assert!(run(Source::JsonPath, "$.id", Op::Equals, "7").is_ok());
        assert!(run(Source::JsonPath, "id", Op::Equals, "7").is_ok());
        assert!(run(Source::JsonPath, "$.name", Op::Equals, "Ada").is_ok());
        assert!(run(Source::JsonPath, "$.tags[0]", Op::Equals, "a").is_ok());
        assert!(run(Source::JsonPath, "$.tags[-1]", Op::Equals, "c").is_ok());
        assert!(run(Source::JsonPath, "$.user.roles[1].name", Op::Equals, "dev").is_ok());
        assert!(run(Source::JsonPath, "$['a b']['c.d']", Op::Equals, "5").is_ok());
        assert!(run(Source::JsonPath, "$[\"a b\"]", Op::IsType, "object").is_ok());
        assert!(run(Source::JsonPath, "$", Op::IsType, "object").is_ok());
    }

    #[test]
    fn a_path_that_is_not_there_fails_with_a_sentence() {
        assert_eq!(
            run(Source::JsonPath, "$.user.email", Op::Equals, "x").unwrap_err(),
            "nothing at $.user.email"
        );
        assert_eq!(
            run(Source::JsonPath, "$.tags[9]", Op::Exists, "").unwrap_err(),
            "nothing at $.tags[9]"
        );
        assert!(run(Source::JsonPath, "$.tags[-9]", Op::NotExists, "").is_ok());
        assert!(run(Source::JsonPath, "$.user.email", Op::NotExists, "").is_ok());
        // Null is a value: the key is there.
        assert!(run(Source::JsonPath, "$.none", Op::Exists, "").is_ok());
        assert!(run(Source::JsonPath, "$.none", Op::IsType, "null").is_ok());
    }

    #[test]
    fn a_bad_path_or_a_body_that_is_not_json_says_so() {
        for bad in ["$.tags[", "$.tags[x]", "$..id", "$.a b[", "$[0]x"] {
            let e = run(Source::JsonPath, bad, Op::Exists, "").unwrap_err();
            assert!(e.ends_with("is not a path"), "{bad}: {e}");
        }
        assert_eq!(
            run(Source::JsonPath, "", Op::Exists, "").unwrap_err(),
            "no path is given"
        );
        let a = Assertion {
            enabled: true,
            source: Source::JsonPath,
            target: "$.id".into(),
            op: Op::Exists,
            expected: String::new(),
        };
        let r = evaluate(&[("c".into(), a)], &reply(&[], "<html>")).remove(0);
        assert!(!r.passed);
        assert!(
            r.message.starts_with("the body is not JSON: "),
            "{}",
            r.message
        );
    }

    #[test]
    fn numbers_compare_as_numbers_and_strings_as_text() {
        assert!(run(Source::JsonPath, "$.ratio", Op::Equals, "1").is_ok());
        assert!(run(Source::JsonPath, "$.id", Op::Equals, "7.0").is_ok());
        assert!(run(Source::JsonPath, "$.id", Op::Less, "8").is_ok());
        assert!(run(Source::JsonPath, "$.id", Op::Greater, "6.5").is_ok());
        assert!(run(Source::JsonPath, "$.ok", Op::Equals, "true").is_ok());
        assert_eq!(
            run(Source::JsonPath, "$.name", Op::Less, "8").unwrap_err(),
            "Ada is not a number"
        );
        assert_eq!(
            run(Source::JsonPath, "$.id", Op::Less, "soon").unwrap_err(),
            "\"soon\" is not a number"
        );
        assert!(run(Source::Time, "", Op::Less, "500").is_ok());
        assert_eq!(
            run(Source::Time, "", Op::Less, "100").unwrap_err(),
            "got 140"
        );
        assert!(run(Source::Size, "", Op::Greater, "10").is_ok());
    }

    #[test]
    fn contains_looks_in_text_and_among_an_arrays_items() {
        assert!(run(Source::Body, "", Op::Contains, "\"Ada\"").is_ok());
        assert!(run(Source::Body, "", Op::NotContains, "Grace").is_ok());
        assert!(run(Source::JsonPath, "$.tags", Op::Contains, "b").is_ok());
        assert!(run(Source::JsonPath, "$.tags", Op::NotContains, "z").is_ok());
        assert!(run(Source::JsonPath, "$.name", Op::Contains, "d").is_ok());
        assert!(run(Source::JsonPath, "$.name", Op::Matches, "^A.a$").is_ok());
        let e = run(Source::JsonPath, "$.name", Op::Matches, "(").unwrap_err();
        assert!(e.starts_with("not a regular expression: "), "{e}");
    }

    #[test]
    fn type_and_length() {
        assert!(run(Source::JsonPath, "$.tags", Op::IsType, "Array").is_ok());
        assert!(run(Source::JsonPath, "$.ok", Op::IsType, "bool").is_ok());
        assert!(run(Source::JsonPath, "$.id", Op::IsType, "integer").is_ok());
        assert_eq!(
            run(Source::JsonPath, "$.id", Op::IsType, "string").unwrap_err(),
            "got number"
        );
        assert!(run(Source::JsonPath, "$.tags", Op::Length, "3").is_ok());
        assert!(run(Source::JsonPath, "$.name", Op::Length, "3").is_ok());
        assert!(run(Source::JsonPath, "$.user", Op::Length, "1").is_ok());
        assert_eq!(
            run(Source::JsonPath, "$.tags", Op::Length, "2").unwrap_err(),
            "got length 3"
        );
        assert_eq!(
            run(Source::JsonPath, "$.id", Op::Length, "1").unwrap_err(),
            "number has no length"
        );
        assert_eq!(
            run(Source::JsonPath, "$.tags", Op::Length, "many").unwrap_err(),
            "\"many\" is not a length"
        );
    }

    #[test]
    fn a_long_value_is_cut_in_the_message() {
        let long = format!("\"{}\"", "x".repeat(500));
        let a = Assertion {
            enabled: true,
            source: Source::Body,
            target: String::new(),
            op: Op::Equals,
            expected: "y".into(),
        };
        let r = evaluate(&[("c".into(), a)], &reply(&[], &long)).remove(0);
        assert_eq!(r.message.chars().count(), "got ".len() + 120 + 1);
    }

    #[test]
    fn every_source_offers_comparisons_and_a_new_row_is_one_of_them() {
        for s in Source::ALL {
            assert!(!s.ops().is_empty());
        }
        let a = Assertion::new();
        assert!(a.enabled);
        assert!(a.source.ops().contains(&a.op));
        assert_eq!(a.name("Status", "equals"), "Status equals 200");
    }

    #[test]
    fn another_source_keeps_only_what_it_can_use() {
        let mut a = Assertion {
            enabled: true,
            source: Source::Header,
            target: "Content-Type".into(),
            op: Op::Contains,
            expected: "json".into(),
        };
        a.source = Source::Time;
        a.source_changed();
        assert_eq!(a.op, Op::Less);
        assert_eq!(a.target, "");
        a.source = Source::JsonPath;
        a.target = "$.id".into();
        a.source_changed();
        assert_eq!((a.op, a.target.as_str()), (Op::Less, "$.id"));
    }

    #[test]
    fn a_name_leaves_out_what_the_row_does_not_use() {
        let mut a = Assertion {
            enabled: true,
            source: Source::Header,
            target: " ETag ".into(),
            op: Op::Exists,
            expected: "ignored".into(),
        };
        assert_eq!(a.name("Header", "exists"), "Header ETag exists");
        a.source = Source::Time;
        a.op = Op::Less;
        a.expected = "500".into();
        assert_eq!(a.name("Time", "is less than"), "Time is less than 500");
    }

    #[test]
    fn an_older_request_without_the_field_reads_as_no_assertions() {
        let r: crate::model::Request =
            serde_json::from_str(r#"{"name": "Old", "method": "GET", "url": "http://x"}"#)
                .expect("an older request");
        assert!(r.assertions.is_empty());
        let row: Assertion = serde_json::from_str(r#"{"source": "json_path"}"#).expect("a row");
        assert_eq!(row.source, Source::JsonPath);
        assert_eq!(row.op, Op::Equals);
    }

    #[test]
    fn the_table_exports_as_postman_tests() {
        let rows = vec![
            Assertion::new(),
            Assertion {
                enabled: true,
                source: Source::Status,
                target: String::new(),
                op: Op::Equals,
                expected: "2xx".into(),
            },
            Assertion {
                enabled: true,
                source: Source::JsonPath,
                target: "$.user.roles[-1].name".into(),
                op: Op::Equals,
                expected: "dev".into(),
            },
            Assertion {
                enabled: true,
                source: Source::Header,
                target: "Content-Type".into(),
                op: Op::Contains,
                expected: "json".into(),
            },
            Assertion {
                enabled: false,
                source: Source::Time,
                target: String::new(),
                op: Op::Less,
                expected: "500".into(),
            },
            Assertion {
                enabled: true,
                source: Source::JsonPath,
                target: "$.tags[".into(),
                op: Op::Exists,
                expected: String::new(),
            },
        ];
        let script = to_script(&rows);
        let lines: Vec<&str> = script.lines().collect();
        assert_eq!(lines.len(), 4, "{script}");
        assert_eq!(
            lines[0],
            r#"pm.test("Status equals 200", function () { pm.expect(pm.response.code).to.eql(200); });"#
        );
        assert!(lines[1].contains("Math.floor(pm.response.code / 100)).to.eql(2)"));
        assert!(
            lines[2].contains(
                r#"pm.expect(pm.response.json()["user"]["roles"].slice(-1)[0]["name"]).to.eql("dev")"#
            ),
            "{}",
            lines[2]
        );
        assert!(
            lines[3].contains(r#"pm.response.headers.get("Content-Type")).to.include("json")"#)
        );
        assert_eq!(to_script(&[]), "");
    }

    /// The generated tests run in the app's own `pm` shim too, so a
    /// collection exported and imported again checks what the table did.
    #[test]
    fn the_exported_tests_pass_in_the_script_engine() {
        let rows = vec![
            Assertion::new(),
            Assertion {
                enabled: true,
                source: Source::JsonPath,
                target: "$.tags[1]".into(),
                op: Op::Equals,
                expected: "b".into(),
            },
        ];
        let input = crate::script::Input {
            request: crate::script::request_value("r", "GET", "http://x", &[], &[], "", "", &[]),
            response: Some(crate::script::response_value(200, "OK", &[], BODY, 5)),
            ..Default::default()
        };
        let out = crate::script::run(&to_script(&rows), input);
        assert_eq!(out.error, None);
        assert_eq!(out.tests.len(), 2);
        assert!(out.tests.iter().all(|t| t.passed), "{:?}", out.tests);
    }
}
