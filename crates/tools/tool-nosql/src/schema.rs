//! A collection's shape, read from a sample of its documents
//! (docs/tools/nosql.md §9): per path the types it held with their share,
//! how often it was there, and an example; and the same as a JSON Schema
//! (draft 2020-12).

use std::collections::BTreeMap;

use serde_json::{Value, json};

/// Fields kept, over the whole tree. A collection whose keys are data (a
/// map by user id) has as many paths as it has users.
pub const MAX_FIELDS: usize = 2_000;
/// An example is a glimpse, not the value.
const EXAMPLE_CHARS: usize = 80;

/// One row of the report.
#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    /// `customer.email`, `lines[].sku`.
    pub path: String,
    /// Each type with how many values had it, the commonest first.
    pub types: Vec<(String, u64)>,
    /// How many of the `of` objects that could hold the field did.
    pub present: u64,
    pub of: u64,
    pub example: String,
}

impl Field {
    /// The types as the table shows them: `string`, or `int 90% · null 10%`.
    pub fn types_text(&self) -> String {
        if let [(only, _)] = self.types.as_slice() {
            return only.clone();
        }
        let all: u64 = self.types.iter().map(|(_, n)| n).sum();
        self.types
            .iter()
            .map(|(t, n)| format!("{t} {}", percent(*n, all)))
            .collect::<Vec<_>>()
            .join(" · ")
    }

    pub fn present_text(&self) -> String {
        percent(self.present, self.of)
    }
}

/// `100%` and `0%` mean all and none, so anything between them is never
/// rounded to either.
fn percent(n: u64, of: u64) -> String {
    if of == 0 || n == 0 {
        return "0%".into();
    }
    if n >= of {
        return "100%".into();
    }
    let p = n as f64 * 100.0 / of as f64;
    if p < 1.0 {
        "<1%".into()
    } else if p > 99.0 {
        ">99%".into()
    } else {
        format!("{p:.0}%")
    }
}

/// The values seen at one path.
#[derive(Debug, Clone, Default, PartialEq)]
struct Shape {
    seen: u64,
    types: BTreeMap<String, u64>,
    /// Extended JSON's wrapper key for a type that has one (`$oid`).
    wrappers: BTreeMap<String, String>,
    fields: BTreeMap<String, Shape>,
    items: Option<Box<Shape>>,
    example: Option<String>,
}

/// What a sample said.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Schema {
    pub docs: u64,
    /// More than [`MAX_FIELDS`] paths: the rest were left out.
    pub cut: bool,
    root: Shape,
    count: usize,
}

impl Schema {
    pub fn of(docs: &[Value]) -> Self {
        let mut s = Schema::default();
        for d in docs {
            s.add(d);
        }
        s
    }

    pub fn add(&mut self, doc: &Value) {
        self.docs += 1;
        let mut root = std::mem::take(&mut self.root);
        self.see(&mut root, doc);
        self.root = root;
    }

    fn see(&mut self, at: &mut Shape, v: &Value) {
        // Some reads say that an integer is a 64-bit one, some do not.
        let long = v["$numberLong"]
            .as_str()
            .and_then(|s| s.parse::<i64>().ok());
        let long = long.map(Value::from);
        let v = long.as_ref().unwrap_or(v);
        at.seen += 1;
        let (name, wrapper) = type_of(v);
        *at.types.entry(name.to_string()).or_default() += 1;
        if let Some(w) = wrapper {
            at.wrappers.insert(name.to_string(), w.to_string());
        }
        if at.example.is_none() && !v.is_null() {
            at.example = Some(example(v, wrapper));
        }
        match v {
            Value::Object(map) if wrapper.is_none() => {
                for (k, x) in map {
                    if !at.fields.contains_key(k) {
                        if self.count >= MAX_FIELDS {
                            self.cut = true;
                            continue;
                        }
                        self.count += 1;
                    }
                    let mut child = at.fields.remove(k).unwrap_or_default();
                    self.see(&mut child, x);
                    at.fields.insert(k.clone(), child);
                }
            }
            Value::Array(items) => {
                let mut shape = at.items.take().unwrap_or_default();
                for x in items {
                    self.see(&mut shape, x);
                }
                at.items = Some(shape);
            }
            _ => {}
        }
    }

    /// The report, a parent before its children; `_id` leads.
    pub fn fields(&self) -> Vec<Field> {
        let mut out = Vec::with_capacity(self.count);
        rows("", &self.root, &mut out);
        out
    }

    /// The sample as a JSON Schema: a field every object had is required,
    /// and nothing is closed to more fields, since a sample is not all.
    pub fn json_schema(&self, title: &str) -> Value {
        let mut out = json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "title": title,
        });
        if self.docs > 0
            && let (Some(to), Value::Object(from)) = (out.as_object_mut(), describe(&self.root))
        {
            to.extend(from);
        }
        out
    }
}

fn rows(prefix: &str, shape: &Shape, out: &mut Vec<Field>) {
    let objects = shape.types.get("object").copied().unwrap_or(0);
    let names = shape
        .fields
        .get_key_value("_id")
        .into_iter()
        .chain(shape.fields.iter().filter(|(k, _)| *k != "_id"));
    for (name, child) in names {
        let path = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}.{name}")
        };
        let mut types: Vec<(String, u64)> =
            child.types.iter().map(|(t, n)| (t.clone(), *n)).collect();
        types.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
        out.push(Field {
            path: path.clone(),
            types,
            present: child.seen,
            of: objects,
            example: child.example.clone().unwrap_or_default(),
        });
        rows(&path, child, out);
        // An array of arrays is `grid[][]`; only its objects have fields.
        let (mut inner, mut at) = (child.items.as_deref(), path);
        while let Some(items) = inner {
            at.push_str("[]");
            rows(&at, items, out);
            inner = items.items.as_deref();
        }
    }
}

/// The type of a value in the words of its store, and the Extended JSON
/// key that said so.
fn type_of(v: &Value) -> (&str, Option<&str>) {
    match v {
        Value::Null => ("null", None),
        Value::Bool(_) => ("boolean", None),
        Value::Number(n) if n.is_f64() => ("number", None),
        Value::Number(_) => ("integer", None),
        Value::String(_) => ("string", None),
        Value::Array(_) => ("array", None),
        Value::Object(map) => match map.keys().next() {
            Some(k) if k.starts_with('$') => (
                match k.as_str() {
                    "$oid" => "objectId",
                    "$date" => "date",
                    "$numberDecimal" => "decimal",
                    "$numberLong" => "long",
                    "$numberInt" => "integer (typed)",
                    "$numberDouble" => "double",
                    "$binary" => "binary",
                    "$uuid" => "uuid",
                    "$timestamp" => "timestamp",
                    "$regularExpression" => "regex",
                    other => other,
                },
                Some(k),
            ),
            _ => ("object", None),
        },
    }
}

fn example(v: &Value, wrapper: Option<&str>) -> String {
    let text = match (wrapper, v) {
        (Some(w), v) => match &v[w] {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        },
        (None, Value::String(s)) => s.clone(),
        (None, Value::Object(m)) => format!("{{{}}}", m.len()),
        (None, Value::Array(a)) => format!("[{}]", a.len()),
        (None, other) => other.to_string(),
    };
    if text.chars().count() <= EXAMPLE_CHARS {
        return text;
    }
    text.chars().take(EXAMPLE_CHARS).chain(['…']).collect()
}

fn describe(shape: &Shape) -> Value {
    let mut any: Vec<Value> = Vec::new();
    // Every whole number is a number, and saying both says it twice.
    let whole_is_covered = shape.types.contains_key("number");
    for t in shape.types.keys() {
        any.push(match (t.as_str(), shape.wrappers.get(t)) {
            (_, Some(key)) => json!({"title": t, "type": "object", "required": [key]}),
            ("integer", _) if whole_is_covered => continue,
            ("object", _) => {
                let objects = shape.types["object"];
                let fields: serde_json::Map<String, Value> = shape
                    .fields
                    .iter()
                    .map(|(k, c)| (k.clone(), describe(c)))
                    .collect();
                let required: Vec<&String> = shape
                    .fields
                    .iter()
                    .filter(|(_, c)| c.seen == objects)
                    .map(|(k, _)| k)
                    .collect();
                let mut o = json!({"type": "object", "properties": fields});
                if !required.is_empty() {
                    o["required"] = json!(required);
                }
                o
            }
            ("array", _) => match shape.items.as_deref().filter(|i| i.seen > 0) {
                Some(items) => json!({"type": "array", "items": describe(items)}),
                None => json!({"type": "array"}),
            },
            (plain, _) => json!({"type": plain}),
        });
    }
    match any.len() {
        1 => any.remove(0),
        _ => json!({"anyOf": any}),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whether `v` satisfies the part of JSON Schema this module writes.
    fn valid(schema: &Value, v: &Value) -> bool {
        if let Some(any) = schema["anyOf"].as_array() {
            return any.iter().any(|s| valid(s, v));
        }
        let typed = match schema["type"].as_str() {
            None => true,
            Some("object") => v.is_object(),
            Some("array") => v.is_array(),
            Some("string") => v.is_string(),
            Some("boolean") => v.is_boolean(),
            Some("null") => v.is_null(),
            Some("integer") => v.is_i64() || v.is_u64(),
            Some("number") => v.is_number(),
            Some(other) => panic!("not a JSON Schema type: {other}"),
        };
        typed
            && schema["required"]
                .as_array()
                .is_none_or(|r| r.iter().all(|k| v.get(k.as_str().unwrap()).is_some()))
            && schema["properties"]
                .as_object()
                .is_none_or(|p| p.iter().all(|(k, s)| v.get(k).is_none_or(|x| valid(s, x))))
            && (schema["items"].is_null()
                || v.as_array()
                    .is_none_or(|a| a.iter().all(|x| valid(&schema["items"], x))))
    }

    fn sample() -> Vec<Value> {
        vec![
            json!({"_id": {"$oid": "68e8a1"}, "total": 12, "when": {"$date": "2026-12-27T00:00:00Z"},
                "customer": {"email": "ada@example.com"},
                "lines": [{"sku": "A", "n": 1}, {"sku": "B"}]}),
            json!({"_id": {"$oid": "68e8a2"}, "total": 9.5, "customer": {"email": null}, "lines": []}),
            json!({"_id": {"$oid": "68e8a3"}, "total": "12", "grid": [[{"x": 1}], []]}),
            json!({"_id": "typed-by-hand", "total": 3, "tags": ["a", 1, null]}),
        ]
    }

    fn row<'a>(f: &'a [Field], path: &str) -> &'a Field {
        f.iter()
            .find(|f| f.path == path)
            .unwrap_or_else(|| panic!("no {path} in {f:?}"))
    }

    #[test]
    fn each_path_has_its_types_its_share_and_an_example() {
        let fields = Schema::of(&sample()).fields();
        assert_eq!(fields[0].path, "_id");
        assert_eq!(fields[0].types_text(), "objectId 75% · string 25%");
        let total = row(&fields, "total");
        assert_eq!(total.types_text(), "integer 50% · number 25% · string 25%");
        assert_eq!(
            (total.present_text(), total.example.as_str()),
            ("100%".into(), "12")
        );
        assert_eq!(row(&fields, "when").present_text(), "25%");
        assert_eq!(row(&fields, "when").types_text(), "date");
        // Of the two objects that are a customer, both have the field.
        let email = row(&fields, "customer.email");
        assert_eq!((email.present, email.of), (2, 2));
        assert_eq!(email.types_text(), "null 50% · string 50%");
        // An array's documents: one of the two lines has an `n`.
        let n = row(&fields, "lines[].n");
        assert_eq!((n.present, n.of), (1, 2));
        assert_eq!(row(&fields, "grid[][].x").types_text(), "integer");
        assert_eq!(row(&fields, "lines").example, "[2]");
    }

    #[test]
    fn a_share_is_never_rounded_to_all_or_none() {
        assert_eq!(percent(999, 1000), ">99%");
        assert_eq!(percent(1, 1000), "<1%");
        assert_eq!(percent(1000, 1000), "100%");
        assert_eq!(percent(0, 0), "0%");
    }

    #[test]
    fn the_json_schema_takes_every_document_it_came_from() {
        let docs = sample();
        let schema = Schema::of(&docs).json_schema("orders");
        assert_eq!(
            schema["$schema"],
            "https://json-schema.org/draft/2020-12/schema"
        );
        assert_eq!(schema["required"], json!(["_id", "total"]));
        for d in &docs {
            assert!(valid(&schema, d), "{d} against {schema}");
        }
        // And it says something: these are not documents of the sample.
        assert!(!valid(&schema, &json!({"_id": "a"})));
        assert!(!valid(&schema, &json!({"_id": "a", "total": true})));
    }

    #[test]
    fn an_empty_collection_has_no_fields() {
        let s = Schema::of(&[]);
        assert!(s.fields().is_empty());
        assert_eq!(s.json_schema("none").get("type"), None);
    }

    #[test]
    fn keys_that_are_data_are_cut_and_said() {
        let mut map = serde_json::Map::new();
        for i in 0..MAX_FIELDS + 10 {
            map.insert(format!("user-{i:05}"), json!(1));
        }
        let s = Schema::of(&[Value::Object(map)]);
        assert!(s.cut);
        assert_eq!(s.fields().len(), MAX_FIELDS);
    }
}
