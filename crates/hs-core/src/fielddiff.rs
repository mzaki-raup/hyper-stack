//! What differs between two answers, documents or messages, field by field
//! (docs/03, FEAT-0236, FEAT-0238, FEAT-0241). JSON is compared by path, so
//! the order of an object's keys and its layout count for nothing; anything
//! else line by line.

use std::time::Duration;

use serde_json::Value;
use similar::{Algorithm, DiffOp};

/// The most differences kept; [`Report::more`] counts the rest.
pub const MOST: usize = 5_000;
/// The largest text compared, a side.
pub const MAX_BYTES: usize = 4 * 1024 * 1024;
/// The most characters of a value kept.
const VALUE: usize = 4_000;
/// How long one search for the shortest difference may take. Past it a
/// longer one is given, still a true one.
const PATIENCE: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Added,
    Removed,
    Changed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub kind: Kind,
    /// The path of a field, the number of a line, or a fact's name.
    pub at: String,
    pub before: String,
    pub after: String,
}

/// One of the two things compared.
#[derive(Debug, Clone, Default)]
pub struct Side {
    /// Named values beside the text: a status, headers.
    pub facts: Vec<(String, String)>,
    /// `None` for one too large to have been kept.
    pub text: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    pub rows: Vec<Row>,
    /// Differences past [`MOST`].
    pub more: usize,
    /// The text was too large to compare; the facts were.
    pub too_large: bool,
}

impl Report {
    fn push(&mut self, kind: Kind, at: String, before: String, after: String) {
        if self.rows.len() < MOST {
            self.rows.push(Row {
                kind,
                at,
                before,
                after,
            });
        } else {
            self.more += 1;
        }
    }

    pub fn is_same(&self) -> bool {
        self.rows.is_empty() && !self.too_large
    }
}

pub fn compare(before: &Side, after: &Side) -> Report {
    let mut out = Report::default();
    facts(&before.facts, &after.facts, &mut out);
    let kept = |s: &'_ Side| s.text.as_ref().is_some_and(|t| t.len() <= MAX_BYTES);
    let (Some(a), Some(b), true) = (&before.text, &after.text, kept(before) && kept(after)) else {
        out.too_large = true;
        return out;
    };
    let json = |s: &str| {
        serde_json::from_str::<Value>(s)
            .ok()
            .filter(|v| v.is_object() || v.is_array())
    };
    match (json(a), json(b)) {
        (Some(x), Some(y)) => values("", &x, &y, &mut out),
        _ => lines(a, b, &mut out),
    }
    out
}

/// Two documents by path.
pub fn compare_values(before: &Value, after: &Value) -> Report {
    let mut out = Report::default();
    values("", before, after, &mut out);
    out
}

/// Facts by name; one that is there several times is one value.
fn facts(a: &[(String, String)], b: &[(String, String)], out: &mut Report) {
    let all = |of: &[(String, String)], name: &str| {
        let found: Vec<&str> = of
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
            .collect();
        (!found.is_empty()).then(|| found.join("\n"))
    };
    let mut seen: Vec<&str> = Vec::new();
    for (name, _) in a.iter().chain(b) {
        if seen.iter().any(|s| s.eq_ignore_ascii_case(name)) {
            continue;
        }
        seen.push(name);
        one(name, all(a, name), all(b, name), out);
    }
}

fn one(at: &str, a: Option<String>, b: Option<String>, out: &mut Report) {
    if a == b {
        return;
    }
    let kind = match (&a, &b) {
        (None, _) => Kind::Added,
        (_, None) => Kind::Removed,
        _ => Kind::Changed,
    };
    let text = |v: Option<String>| short(v.unwrap_or_default());
    out.push(kind, at.to_string(), text(a), text(b));
}

fn short(s: String) -> String {
    match s.char_indices().nth(VALUE) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s,
    }
}

fn child(at: &str, key: &str) -> String {
    let plain = !key.is_empty()
        && key
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '$' | '@'));
    match (plain, at.is_empty()) {
        (true, true) => key.to_string(),
        (true, false) => format!("{at}.{key}"),
        _ => format!("{at}[{}]", Value::from(key)),
    }
}

fn values(at: &str, a: &Value, b: &Value, out: &mut Report) {
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            for (k, v) in x {
                match y.get(k) {
                    Some(w) => values(&child(at, k), v, w, out),
                    None => one(&child(at, k), Some(v.to_string()), None, out),
                }
            }
            for (k, w) in y.iter().filter(|(k, _)| !x.contains_key(*k)) {
                one(&child(at, k), None, Some(w.to_string()), out);
            }
        }
        (Value::Array(x), Value::Array(y)) => items(at, x, y, out),
        _ if a == b => {}
        _ => one(
            if at.is_empty() { "$" } else { at },
            Some(a.to_string()),
            Some(b.to_string()),
            out,
        ),
    }
}

/// Two lists: what was put in or taken out is said as that, so one item
/// more at the head does not make every one after it differ.
fn items(at: &str, a: &[Value], b: &[Value], out: &mut Report) {
    let told = |v: &[Value]| v.iter().map(canonical).collect::<Vec<_>>();
    let (x, y) = (told(a), told(b));
    let until = Some(std::time::Instant::now() + PATIENCE);
    for op in similar::capture_diff_slices_deadline(Algorithm::Myers, &x, &y, until) {
        if matches!(op, DiffOp::Equal { .. }) {
            continue;
        }
        let (old, new) = (op.old_range(), op.new_range());
        let both = old.len().min(new.len());
        for i in 0..both {
            let (o, n) = (old.start + i, new.start + i);
            values(&format!("{at}[{n}]"), &a[o], &b[n], out);
        }
        for (i, v) in a.iter().enumerate().take(old.end).skip(old.start + both) {
            one(&format!("{at}[{i}]"), Some(v.to_string()), None, out);
        }
        for (i, v) in b.iter().enumerate().take(new.end).skip(new.start + both) {
            one(&format!("{at}[{i}]"), None, Some(v.to_string()), out);
        }
    }
}

/// A value's text with its keys in order, so that two that are the same
/// read the same.
fn canonical(v: &Value) -> String {
    match v {
        Value::Object(o) => {
            let mut keys: Vec<_> = o.iter().collect();
            keys.sort_unstable_by_key(|(k, _)| k.as_str());
            let inner: Vec<String> = keys
                .into_iter()
                .map(|(k, v)| format!("{}:{}", Value::from(k.as_str()), canonical(v)))
                .collect();
            format!("{{{}}}", inner.join(","))
        }
        Value::Array(a) => {
            let inner: Vec<String> = a.iter().map(canonical).collect();
            format!("[{}]", inner.join(","))
        }
        v => v.to_string(),
    }
}

fn lines(a: &str, b: &str, out: &mut Report) {
    let split = |s: &str| s.lines().map(str::to_string).collect::<Vec<_>>();
    let (x, y) = (split(a), split(b));
    let until = Some(std::time::Instant::now() + PATIENCE);
    for op in similar::capture_diff_slices_deadline(Algorithm::Myers, &x, &y, until) {
        if matches!(op, DiffOp::Equal { .. }) {
            continue;
        }
        let (old, new) = (op.old_range(), op.new_range());
        let both = old.len().min(new.len());
        for i in 0..both {
            let (o, n) = (old.start + i, new.start + i);
            let at = (n + 1).to_string();
            one(&at, Some(x[o].clone()), Some(y[n].clone()), out);
        }
        for (i, v) in x.iter().enumerate().take(old.end).skip(old.start + both) {
            one(&(i + 1).to_string(), Some(v.clone()), None, out);
        }
        for (i, v) in y.iter().enumerate().take(new.end).skip(new.start + both) {
            one(&(i + 1).to_string(), None, Some(v.clone()), out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(a: &str, b: &str) -> Vec<String> {
        let side = |t: &str| Side {
            text: Some(t.into()),
            ..Default::default()
        };
        compare(&side(a), &side(b))
            .rows
            .iter()
            .map(|r| {
                let sign = match r.kind {
                    Kind::Added => '+',
                    Kind::Removed => '-',
                    Kind::Changed => '~',
                };
                format!("{sign} {}: {} > {}", r.at, r.before, r.after)
            })
            .collect()
    }

    #[test]
    fn fields_are_compared_by_path_and_not_by_order() {
        assert!(
            told(
                r#"{"a":1,"b":{"c":[1,2]}}"#,
                "{\"b\":{\n\"c\":[1,2]},\"a\":1}"
            )
            .is_empty()
        );
        assert_eq!(
            told(
                r#"{"id":7,"gone":null,"who":{"name":"Dana","a b":1}}"#,
                r#"{"new":[],"id":"7","who":{"name":"Dana","a b":2}}"#
            ),
            [
                "~ id: 7 > \"7\"",
                "- gone: null > ",
                "~ who[\"a b\"]: 1 > 2",
                "+ new:  > []"
            ]
        );
    }

    #[test]
    fn an_item_put_in_front_is_one_difference() {
        assert_eq!(
            told(
                r#"[{"a":1,"b":1},{"a":2}]"#,
                r#"[{"a":0},{"b":1,"a":1},{"a":2}]"#
            ),
            ["+ [0]:  > {\"a\":0}"]
        );
        assert_eq!(told("[1,2,3]", "[1,5,3]"), ["~ [1]: 2 > 5"]);
        assert_eq!(told("[1,2,3]", "[1,3]"), ["- [1]: 2 > "]);
    }

    #[test]
    fn a_text_is_compared_by_line() {
        assert_eq!(
            told("a\nb\nc\n", "a\r\nx\nc\nd"),
            ["~ 2: b > x", "+ 4:  > d"]
        );
        // One side that is not JSON is enough.
        assert_eq!(told("{}", "gone").len(), 1);
    }

    #[test]
    fn facts_are_compared_by_name() {
        let side = |f: &[(&str, &str)]| Side {
            facts: f
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            text: Some(String::new()),
        };
        let r = compare(
            &side(&[
                ("Status", "200"),
                ("X-A", "1"),
                ("Set-Cookie", "a"),
                ("set-cookie", "b"),
            ]),
            &side(&[("Status", "500"), ("x-a", "1"), ("Set-Cookie", "a")]),
        );
        assert_eq!(r.rows.len(), 2, "{r:?}");
        assert_eq!(
            (r.rows[1].before.as_str(), r.rows[1].after.as_str()),
            ("a\nb", "a")
        );
    }

    #[test]
    fn a_great_deal_is_cut_and_counted() {
        let many = |of: usize| {
            let o: serde_json::Map<String, Value> = (0..6_000)
                .map(|i| (format!("k{i}"), Value::from(i + of)))
                .collect();
            Value::Object(o)
        };
        let r = compare_values(&many(0), &many(1));
        assert_eq!((r.rows.len(), r.more), (MOST, 1_000));
        // Lists with nothing in common stop looking in time.
        let list = |of: usize| Value::from((0..60_000).map(|i| i + of).collect::<Vec<_>>());
        let at = std::time::Instant::now();
        assert!(compare_values(&list(0), &list(1_000_000)).more > 0);
        assert!(at.elapsed() < Duration::from_secs(20));
        let big = Side {
            text: Some("x".repeat(MAX_BYTES + 1)),
            ..Default::default()
        };
        // Not looked at, so never called the same.
        assert!(compare(&big, &big).too_large && !compare(&big, &big).is_same());
        assert!(compare(&Side::default(), &Side::default()).too_large);
    }
}
