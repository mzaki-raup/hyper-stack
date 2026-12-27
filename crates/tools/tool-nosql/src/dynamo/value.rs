//! DynamoDB's attribute values as plain JSON and back (nosql.md,
//! *DynamoDB*). What JSON cannot say keeps a mark, so a save writes the type
//! that was read.

use serde_json::{Map, Number, Value, json};

use crate::store::{Error, Result};

/// A set of strings, of numbers, of binaries; a binary; a number JSON would
/// round; and a map that would be read as one of these.
const MARKS: &[&str] = &["$ss", "$ns", "$bs", "$b", "$n", "$m"];

pub fn is_mark(key: &str) -> bool {
    MARKS.contains(&key)
}

/// The number as JSON, when nothing of its 38 digits is lost.
fn number(text: &str) -> Option<Number> {
    if let Ok(i) = text.parse::<i64>() {
        return (i.to_string() == text).then(|| i.into());
    }
    let f = text.parse::<f64>().ok()?;
    (f.to_string() == text)
        .then(|| Number::from_f64(f))
        .flatten()
}

/// `{"S": "x"}` as `"x"`.
pub fn plain(av: &Value) -> Value {
    let Some((tag, v)) = av.as_object().and_then(|o| o.iter().next()) else {
        return Value::Null;
    };
    match tag.as_str() {
        "S" | "BOOL" => v.clone(),
        "N" => {
            let text = v.as_str().unwrap_or_default();
            number(text).map_or_else(|| json!({ "$n": text }), Value::Number)
        }
        "L" => v.as_array().into_iter().flatten().map(plain).collect(),
        "M" => {
            let map = plain_item(v);
            let marked = map.len() == 1 && map.keys().any(|k| is_mark(k));
            if marked {
                json!({ "$m": map })
            } else {
                Value::Object(map)
            }
        }
        "SS" => json!({ "$ss": v }),
        "NS" => json!({ "$ns": v }),
        "BS" => json!({ "$bs": v }),
        "B" => json!({ "$b": v }),
        _ => Value::Null,
    }
}

/// An item, or a map's inside, as plain JSON.
pub fn plain_item(item: &Value) -> Map<String, Value> {
    item.as_object()
        .into_iter()
        .flatten()
        .map(|(k, v)| (k.clone(), plain(v)))
        .collect()
}

/// Plain JSON as an attribute value.
pub fn typed(v: &Value) -> Result<Value> {
    Ok(match v {
        Value::Null => json!({ "NULL": true }),
        Value::Bool(b) => json!({ "BOOL": b }),
        Value::Number(n) => json!({ "N": n.to_string() }),
        Value::String(s) => json!({ "S": s }),
        Value::Array(a) => json!({ "L": a.iter().map(typed).collect::<Result<Vec<_>>>()? }),
        Value::Object(o) => match o.iter().next() {
            Some((mark, inside)) if o.len() == 1 && is_mark(mark) => marked(mark, inside)?,
            _ => json!({ "M": typed_item(o)? }),
        },
    })
}

fn marked(mark: &str, inside: &Value) -> Result<Value> {
    let wrong = |what: &str| Error::msg(format!("{mark} takes {what}"));
    match mark {
        "$n" | "$b" => {
            let text = inside.as_str().ok_or_else(|| wrong("a text"))?;
            Ok(json!({ if mark == "$n" { "N" } else { "B" }: text }))
        }
        "$m" => {
            let map = inside.as_object().ok_or_else(|| wrong("an object"))?;
            Ok(json!({ "M": typed_item(map)? }))
        }
        _ => {
            let list = inside
                .as_array()
                .filter(|a| !a.is_empty())
                .ok_or_else(|| wrong("a list with something in it"))?;
            let texts = list
                .iter()
                .map(|v| match v {
                    Value::String(s) => Ok(s.clone()),
                    Value::Number(n) if mark == "$ns" => Ok(n.to_string()),
                    _ => Err(wrong("texts")),
                })
                .collect::<Result<Vec<_>>>()?;
            Ok(json!({ mark[1..].to_uppercase(): texts }))
        }
    }
}

pub fn typed_item(o: &Map<String, Value>) -> Result<Map<String, Value>> {
    o.iter().map(|(k, v)| Ok((k.clone(), typed(v)?))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_type_goes_there_and_back() {
        let item = json!({
            "s": {"S": "x"}, "i": {"N": "42"}, "f": {"N": "-0.25"}, "t": {"BOOL": true},
            "z": {"NULL": true}, "l": {"L": [{"N": "1"}, {"S": "a"}]},
            "m": {"M": {"city": {"S": "Ipoh"}}}, "ss": {"SS": ["a", "b"]},
            "ns": {"NS": ["1", "2.5"]}, "bs": {"BS": ["AQ=="]}, "b": {"B": "AQI="},
            "big": {"N": "12345678901234567890123456789012345678"},
            "trap": {"M": {"$b": {"S": "not binary"}}}
        });
        let p = plain_item(&item);
        assert_eq!(p["i"], json!(42));
        assert_eq!(p["f"], json!(-0.25));
        assert_eq!(p["z"], Value::Null);
        assert_eq!(p["m"], json!({"city": "Ipoh"}));
        assert_eq!(p["ss"], json!({"$ss": ["a", "b"]}));
        assert_eq!(
            p["big"],
            json!({"$n": "12345678901234567890123456789012345678"})
        );
        assert_eq!(p["trap"], json!({"$m": {"$b": "not binary"}}));
        assert_eq!(Value::Object(typed_item(&p).unwrap()), item);
    }

    #[test]
    fn a_mark_with_the_wrong_inside_is_refused() {
        for bad in [
            json!({"$n": 1}),
            json!({"$ss": []}),
            json!({"$ss": [1]}),
            json!({"$m": 1}),
        ] {
            assert!(typed(&bad).is_err(), "{bad}");
        }
        assert_eq!(
            typed(&json!({"$ns": [1, 2]})).unwrap(),
            json!({"NS": ["1", "2"]})
        );
    }
}
