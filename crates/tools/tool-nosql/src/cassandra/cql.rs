//! A document back into CQL (docs/tools/nosql.md, *Cassandra / ScyllaDB*:
//! editing): each value written as a literal of its column's type, and the
//! `SELECT`, `UPDATE … WHERE`, `INSERT` and `DELETE … WHERE` built from
//! them. The statement is text the review shows and then runs as it is, so
//! every name is a quoted identifier and every string a quoted literal -
//! nothing the user typed is pasted in, except the filter of a `SELECT`,
//! which is refused when it holds a `;` outside a string.

use scylla::frame::response::result::{CollectionType, ColumnType, NativeType};
use serde_json::{Map, Value};

/// What `update` answers when the edit changed nothing; the tab says it
/// as a note, not as a failure.
pub const NOTHING_CHANGED: &str = "nothing changed";

/// A table as the statements need it: its keys in key order, and every
/// column with its type (the keys first, then the rest by name).
#[derive(Debug, Clone, PartialEq)]
pub struct TableShape {
    pub keyspace: String,
    pub table: String,
    pub partition_key: Vec<String>,
    pub clustering_key: Vec<String>,
    pub columns: Vec<(String, ColumnType<'static>)>,
    /// A materialised view: read, never written.
    pub view: bool,
}

impl TableShape {
    pub fn typ(&self, name: &str) -> Option<&ColumnType<'static>> {
        self.columns.iter().find(|(n, _)| n == name).map(|(_, t)| t)
    }

    pub fn is_key(&self, name: &str) -> bool {
        self.partition_key.iter().any(|k| k == name)
            || self.clustering_key.iter().any(|k| k == name)
    }

    /// Partition key then clustering columns, in order.
    pub fn keys(&self) -> impl Iterator<Item = &String> {
        self.partition_key.iter().chain(self.clustering_key.iter())
    }

    pub fn has_counters(&self) -> bool {
        self.columns
            .iter()
            .any(|(_, t)| matches!(t, ColumnType::Native(NativeType::Counter)))
    }

    fn name(&self) -> String {
        format!("{}.{}", ident(&self.keyspace), ident(&self.table))
    }
}

/// A name as a quoted identifier: exact case, any character, `"` doubled.
pub fn ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// Text as a CQL string literal, `'` doubled.
pub fn string_literal(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

/// The filter box's text for after `WHERE`, trimmed, with a final `;`
/// dropped. A `;` anywhere else outside a string would end the `SELECT`
/// and start another statement, so it is refused.
pub fn check_filter(filter: &str) -> Result<String, String> {
    let f = filter.trim();
    let f = f.strip_suffix(';').unwrap_or(f).trim_end();
    let mut quote: Option<char> = None;
    for c in f.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == '\'' || c == '"' => quote = Some(c),
            None if c == ';' => {
                return Err(
                    "the filter is what follows WHERE in one SELECT: a ; inside it would start another statement".into(),
                );
            }
            None => {}
        }
    }
    Ok(f.to_string())
}

/// `SELECT * FROM "ks"."t" [WHERE …]`. `ALLOW FILTERING` is never added:
/// a filter that needs it is the server's to refuse, with its reason.
pub fn select(keyspace: &str, table: &str, filter: &str) -> Result<String, String> {
    with_filter(
        format!("SELECT * FROM {}.{}", ident(keyspace), ident(table)),
        filter,
    )
}

/// `SELECT COUNT(*) FROM "ks"."t" [WHERE …]`: a full scan without a filter.
pub fn count(keyspace: &str, table: &str, filter: &str) -> Result<String, String> {
    with_filter(
        format!("SELECT COUNT(*) FROM {}.{}", ident(keyspace), ident(table)),
        filter,
    )
}

fn with_filter(base: String, filter: &str) -> Result<String, String> {
    let f = check_filter(filter)?;
    Ok(if f.is_empty() {
        base
    } else {
        format!("{base} WHERE {f}")
    })
}

/// The whole primary key of `row` as a `WHERE` clause.
pub fn key_where(shape: &TableShape, row: &Map<String, Value>) -> Result<String, String> {
    let mut parts = Vec::new();
    for k in shape.keys() {
        let v = row
            .get(k)
            .filter(|v| !v.is_null())
            .ok_or_else(|| format!("{k} is part of the primary key and has no value"))?;
        let typ = shape
            .typ(k)
            .ok_or_else(|| format!("the table has no column named {k}"))?;
        parts.push(format!("{} = {}", ident(k), column_literal(k, typ, v)?));
    }
    if parts.is_empty() {
        return Err("the table's primary key is not known".into());
    }
    Ok(parts.join(" AND "))
}

/// `UPDATE … SET … WHERE <the whole key>`, from what changed between the
/// row as read and as edited. A column taken out of the JSON is left as it
/// is (never set to null); a key column, a counter and a column the table
/// does not have are refused in words.
pub fn update(
    shape: &TableShape,
    original: &Map<String, Value>,
    edited: &Map<String, Value>,
) -> Result<String, String> {
    refuse_view(shape)?;
    unknown_columns(shape, edited)?;
    let mut sets = Vec::new();
    for (name, typ) in &shape.columns {
        let Some(new) = edited.get(name) else {
            continue;
        };
        if original.get(name) == Some(new) || (original.get(name).is_none() && new.is_null()) {
            continue;
        }
        if shape.is_key(name) {
            return Err(format!(
                "{name} is part of the primary key and cannot be edited: the row would be a different row"
            ));
        }
        if matches!(typ, ColumnType::Native(NativeType::Counter)) {
            return Err(format!(
                "{name} is a counter: it changes by adding to it, not by a save"
            ));
        }
        sets.push(format!(
            "{} = {}",
            ident(name),
            column_literal(name, typ, new)?
        ));
    }
    if sets.is_empty() {
        return Err(NOTHING_CHANGED.into());
    }
    Ok(format!(
        "UPDATE {} SET {} WHERE {}",
        shape.name(),
        sets.join(", "),
        key_where(shape, original)?
    ))
}

/// `INSERT INTO … (…) VALUES (…)` of every column that has a value. CQL's
/// insert overwrites a row with the same key; the review says so.
pub fn insert(shape: &TableShape, row: &Map<String, Value>) -> Result<String, String> {
    refuse_view(shape)?;
    unknown_columns(shape, row)?;
    if shape.has_counters() {
        return Err(
            "a table with counters takes no INSERT: its counters change by adding to them".into(),
        );
    }
    for k in shape.keys() {
        if row.get(k).is_none_or(Value::is_null) {
            return Err(format!("{k} is part of the primary key and needs a value"));
        }
    }
    let mut names = Vec::new();
    let mut values = Vec::new();
    for (name, typ) in &shape.columns {
        match row.get(name) {
            Some(v) if !v.is_null() => {
                names.push(ident(name));
                values.push(column_literal(name, typ, v)?);
            }
            _ => {}
        }
    }
    Ok(format!(
        "INSERT INTO {} ({}) VALUES ({})",
        shape.name(),
        names.join(", "),
        values.join(", ")
    ))
}

/// `DELETE FROM … WHERE <the whole key>`.
pub fn delete(shape: &TableShape, row: &Map<String, Value>) -> Result<String, String> {
    refuse_view(shape)?;
    Ok(format!(
        "DELETE FROM {} WHERE {}",
        shape.name(),
        key_where(shape, row)?
    ))
}

/// Whether a reviewed statement is one of the three writes this pane
/// makes; anything else is refused before it is sent.
pub fn is_row_write(statement: &str) -> bool {
    let first = statement
        .trim_start()
        .split(|c: char| c.is_whitespace())
        .next()
        .unwrap_or("")
        .to_ascii_uppercase();
    matches!(first.as_str(), "INSERT" | "UPDATE" | "DELETE")
}

fn refuse_view(shape: &TableShape) -> Result<(), String> {
    if shape.view {
        return Err(format!(
            "{} is a materialised view: it is written through its base table",
            shape.table
        ));
    }
    Ok(())
}

fn unknown_columns(shape: &TableShape, row: &Map<String, Value>) -> Result<(), String> {
    match row.keys().find(|k| shape.typ(k).is_none()) {
        Some(k) => Err(format!("the table has no column named {k}")),
        None => Ok(()),
    }
}

fn column_literal(name: &str, typ: &ColumnType<'_>, v: &Value) -> Result<String, String> {
    literal(typ, v).map_err(|e| format!("{name}: {e}"))
}

/// A JSON value as a CQL literal of `typ`.
pub fn literal(typ: &ColumnType<'_>, v: &Value) -> Result<String, String> {
    if v.is_null() {
        return Ok("null".into());
    }
    match typ {
        ColumnType::Native(n) => native(n, v),
        ColumnType::Collection { typ, .. } => match typ {
            CollectionType::List(t) => Ok(format!("[{}]", items(t, array(v, "a list")?)?)),
            CollectionType::Set(t) => Ok(format!("{{{}}}", items(t, array(v, "a set")?)?)),
            CollectionType::Map(kt, vt) => {
                let obj = v
                    .as_object()
                    .ok_or("expects a map, written as a JSON object")?;
                let mut parts = Vec::with_capacity(obj.len());
                for (k, val) in obj {
                    parts.push(format!(
                        "{}: {}",
                        literal(kt, &key_value(kt, k))?,
                        literal(vt, val)?
                    ));
                }
                Ok(format!("{{{}}}", parts.join(", ")))
            }
            _ => Err("this collection cannot be written from here".into()),
        },
        ColumnType::Tuple(types) => {
            let a = array(v, "a tuple")?;
            if a.len() != types.len() {
                return Err(format!(
                    "expects a tuple of {} values, written as a JSON array",
                    types.len()
                ));
            }
            let parts: Result<Vec<_>, _> =
                types.iter().zip(a).map(|(t, x)| literal(t, x)).collect();
            Ok(format!("({})", parts?.join(", ")))
        }
        ColumnType::UserDefinedType { definition, .. } => {
            let obj = v
                .as_object()
                .ok_or("expects a user-defined type, written as a JSON object")?;
            let mut parts = Vec::with_capacity(obj.len());
            for (field, val) in obj {
                let t = definition
                    .field_types
                    .iter()
                    .find(|(n, _)| n == field)
                    .map(|(_, t)| t)
                    .ok_or_else(|| format!("the type {} has no field {field}", definition.name))?;
                parts.push(format!("{}: {}", ident(field), literal(t, val)?));
            }
            Ok(format!("{{{}}}", parts.join(", ")))
        }
        _ => Err("this type is read-only here".into()),
    }
}

fn array<'a>(v: &'a Value, what: &str) -> Result<&'a Vec<Value>, String> {
    v.as_array()
        .ok_or_else(|| format!("expects {what}, written as a JSON array"))
}

fn items(t: &ColumnType<'_>, a: &[Value]) -> Result<String, String> {
    let parts: Result<Vec<_>, _> = a.iter().map(|x| literal(t, x)).collect();
    Ok(parts?.join(", "))
}

/// A map's key from its JSON object key, which is always a string: a key
/// of a string type stays text, any other is read as JSON (`"7"` → 7).
fn key_value(t: &ColumnType<'_>, k: &str) -> Value {
    let stringy = matches!(
        t,
        ColumnType::Native(
            NativeType::Ascii
                | NativeType::Text
                | NativeType::Date
                | NativeType::Time
                | NativeType::Timestamp
                | NativeType::Inet
                | NativeType::Uuid
                | NativeType::Timeuuid
                | NativeType::Duration
                | NativeType::Blob
                | NativeType::Decimal
                | NativeType::Varint
        )
    );
    if stringy {
        return Value::String(k.to_string());
    }
    serde_json::from_str(k).unwrap_or_else(|_| Value::String(k.to_string()))
}

fn native(n: &NativeType, v: &Value) -> Result<String, String> {
    match n {
        NativeType::Ascii | NativeType::Text => match v {
            Value::String(s) => Ok(string_literal(s)),
            _ => Err("expects text, written as a JSON string".into()),
        },
        NativeType::Boolean => match v {
            Value::Bool(b) => Ok(b.to_string()),
            _ => Err("expects true or false".into()),
        },
        NativeType::TinyInt | NativeType::SmallInt | NativeType::Int | NativeType::BigInt | NativeType::Varint => {
            integer(v)
        }
        NativeType::Counter => Err("a counter changes by adding to it, not by a save".into()),
        NativeType::Float | NativeType::Double => match v {
            Value::Number(x) => Ok(x.to_string()),
            Value::String(s) if matches!(s.as_str(), "NaN" | "Infinity" | "-Infinity") => {
                Ok(s.clone())
            }
            _ => Err("expects a number (or NaN, Infinity, -Infinity)".into()),
        },
        NativeType::Decimal => match v {
            Value::Number(x) => Ok(x.to_string()),
            Value::String(s) if is_decimal(s) => Ok(s.clone()),
            _ => Err("expects a decimal number, as a number or a string of digits".into()),
        },
        NativeType::Timestamp => match v {
            Value::Number(x) if x.is_i64() => Ok(x.to_string()),
            Value::String(s) => Ok(string_literal(&timestamp_literal(s))),
            _ => Err("expects a timestamp, as 2026-12-01T13:30:54.234Z or milliseconds".into()),
        },
        NativeType::Date | NativeType::Time | NativeType::Inet => match v {
            Value::String(s) => Ok(string_literal(s)),
            _ => Err("expects a string".into()),
        },
        NativeType::Uuid | NativeType::Timeuuid => match v {
            Value::String(s) if is_uuid(s) => Ok(s.to_ascii_lowercase()),
            _ => Err("expects a UUID, as 8-4-4-4-12 hex digits".into()),
        },
        NativeType::Duration => match v {
            Value::String(s) if is_duration(s) => Ok(s.clone()),
            _ => Err("expects a duration, as 1h30m or P1DT2H".into()),
        },
        NativeType::Blob => match v {
            Value::String(s) if is_hex_blob(s) => Ok(s.to_ascii_lowercase()),
            _ => Err(
                "a blob is shown shortened and cannot be saved as shown: type a new value as 0x followed by hex digits".into(),
            ),
        },
        _ => Err("this type is read-only here".into()),
    }
}

fn integer(v: &Value) -> Result<String, String> {
    match v {
        Value::Number(x) if x.is_i64() || x.is_u64() => Ok(x.to_string()),
        Value::String(s) if is_integer(s) => Ok(s.clone()),
        _ => Err("expects a whole number".into()),
    }
}

fn is_integer(s: &str) -> bool {
    let d = s.strip_prefix('-').unwrap_or(s);
    !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit())
}

fn is_decimal(s: &str) -> bool {
    let (mantissa, exp) = match s.find(['e', 'E']) {
        Some(i) => (&s[..i], Some(&s[i + 1..])),
        None => (s, None),
    };
    let m = mantissa.strip_prefix('-').unwrap_or(mantissa);
    let (whole, frac) = match m.split_once('.') {
        Some((w, f)) => (w, Some(f)),
        None => (m, None),
    };
    let digits = |x: &str| !x.is_empty() && x.bytes().all(|b| b.is_ascii_digit());
    digits(whole)
        && frac.is_none_or(digits)
        && exp.is_none_or(|e| digits(e.strip_prefix(['-', '+']).unwrap_or(e)))
}

fn is_uuid(s: &str) -> bool {
    let parts: Vec<&str> = s.split('-').collect();
    parts.len() == 5
        && parts
            .iter()
            .zip([8, 4, 4, 4, 12])
            .all(|(p, n)| p.len() == n && p.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// `1y2mo3d4h5m6s7ms`, `-1d`, `P1DT2H`: letters, digits and a leading
/// minus only, so nothing else can ride along unquoted.
fn is_duration(s: &str) -> bool {
    let body = s.strip_prefix('-').unwrap_or(s);
    !body.is_empty()
        && body.chars().all(|c| c.is_ascii_alphanumeric() || c == 'µ')
        && body
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_digit() || c == 'P')
}

fn is_hex_blob(s: &str) -> bool {
    s.strip_prefix("0x")
        .or_else(|| s.strip_prefix("0X"))
        .is_some_and(|h| h.len() % 2 == 0 && h.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// The ISO form the document shows (`2026-12-01T13:30:54.234Z`) in the
/// form every Cassandra release parses (`2026-12-01 13:30:54.234+0000`);
/// any other text goes as it was typed.
fn timestamp_literal(s: &str) -> String {
    match s.strip_suffix('Z') {
        Some(body) if body.len() >= 19 && body.as_bytes().get(10) == Some(&b'T') => {
            format!("{} {}+0000", &body[..10], &body[11..])
        }
        _ => s.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().cloned().unwrap()
    }

    fn native_t(n: NativeType) -> ColumnType<'static> {
        ColumnType::Native(n)
    }

    /// `hstest.orders`-like, with a composite key: partition `customer_id`,
    /// clustering `placed_at` then `order_id`.
    fn orders() -> TableShape {
        TableShape {
            keyspace: "shop".into(),
            table: "orders_by_customer".into(),
            partition_key: vec!["customer_id".into()],
            clustering_key: vec!["placed_at".into(), "order_id".into()],
            columns: vec![
                ("customer_id".into(), native_t(NativeType::Int)),
                ("placed_at".into(), native_t(NativeType::Timestamp)),
                ("order_id".into(), native_t(NativeType::Uuid)),
                ("note".into(), native_t(NativeType::Text)),
                ("status".into(), native_t(NativeType::Text)),
                ("total".into(), native_t(NativeType::Decimal)),
            ],
            view: false,
        }
    }

    fn row() -> Map<String, Value> {
        obj(json!({
            "customer_id": 42,
            "placed_at": "2026-12-01T13:30:54.234Z",
            "order_id": "6f1c2d3e-4b5a-4c6d-8e7f-90a1b2c3d4e5",
            "note": null,
            "status": "paid",
            "total": "19.99"
        }))
    }

    const KEY: &str = r#""customer_id" = 42 AND "placed_at" = '2026-12-01 13:30:54.234+0000' AND "order_id" = 6f1c2d3e-4b5a-4c6d-8e7f-90a1b2c3d4e5"#;

    #[test]
    fn names_and_strings_are_quoted_so_nothing_rides_along() {
        assert_eq!(ident("Orders"), r#""Orders""#);
        assert_eq!(ident(r#"a"b"#), r#""a""b""#);
        assert_eq!(string_literal("it's"), "'it''s'");
        assert_eq!(
            string_literal("x'); DROP TABLE t; --"),
            "'x''); DROP TABLE t; --'"
        );
    }

    #[test]
    fn the_filter_is_one_where_clause() {
        assert_eq!(
            select("shop", "orders_by_customer", "").unwrap(),
            r#"SELECT * FROM "shop"."orders_by_customer""#
        );
        assert_eq!(
            select("shop", "t", " customer_id = 42 AND day >= '2026-12-01'; ").unwrap(),
            r#"SELECT * FROM "shop"."t" WHERE customer_id = 42 AND day >= '2026-12-01'"#
        );
        // A ; inside a string is text; outside it would start a statement.
        assert!(check_filter("note = 'a;b'").is_ok());
        let e = check_filter("a = 1; DROP TABLE shop.t").unwrap_err();
        assert!(e.contains("another statement"), "{e}");
        // ALLOW FILTERING is never added by the pane.
        assert!(
            !select("shop", "t", "status = 'paid'")
                .unwrap()
                .contains("ALLOW")
        );
        assert_eq!(
            count("shop", "t", "").unwrap(),
            r#"SELECT COUNT(*) FROM "shop"."t""#
        );
    }

    #[test]
    fn an_update_sets_what_changed_on_the_whole_composite_key() {
        let mut edited = row();
        edited.insert("status".into(), json!("refunded"));
        edited.insert("note".into(), json!("it's late"));
        assert_eq!(
            update(&orders(), &row(), &edited).unwrap(),
            format!(
                r#"UPDATE "shop"."orders_by_customer" SET "note" = 'it''s late', "status" = 'refunded' WHERE {KEY}"#
            )
        );
        // A column taken out of the JSON is left as it is.
        let mut fewer = row();
        fewer.remove("total");
        fewer.insert("status".into(), json!("sent"));
        let s = update(&orders(), &row(), &fewer).unwrap();
        assert!(!s.contains("total"), "{s}");
        // Nothing changed is said, not sent.
        assert_eq!(
            update(&orders(), &row(), &row()).unwrap_err(),
            "nothing changed"
        );
    }

    #[test]
    fn a_key_column_a_counter_and_an_unknown_column_are_refused() {
        let mut edited = row();
        edited.insert("customer_id".into(), json!(43));
        let e = update(&orders(), &row(), &edited).unwrap_err();
        assert!(
            e.contains("customer_id") && e.contains("primary key"),
            "{e}"
        );

        let mut extra = row();
        extra.insert("colour".into(), json!("red"));
        assert!(
            update(&orders(), &row(), &extra)
                .unwrap_err()
                .contains("colour")
        );
        assert!(insert(&orders(), &extra).unwrap_err().contains("colour"));

        let views = TableShape {
            keyspace: "shop".into(),
            table: "page_views".into(),
            partition_key: vec!["site".into()],
            clustering_key: vec!["page".into()],
            columns: vec![
                ("site".into(), native_t(NativeType::Text)),
                ("page".into(), native_t(NativeType::Text)),
                ("views".into(), native_t(NativeType::Counter)),
            ],
            view: false,
        };
        let r = obj(json!({"site": "docs", "page": "/api", "views": 5}));
        let mut more = r.clone();
        more.insert("views".into(), json!(6));
        assert!(update(&views, &r, &more).unwrap_err().contains("counter"));
        assert!(insert(&views, &r).unwrap_err().contains("counters"));
        // A view is read, never written.
        let v = TableShape {
            view: true,
            ..orders()
        };
        assert!(delete(&v, &row()).unwrap_err().contains("view"));
    }

    #[test]
    fn an_insert_names_every_column_with_a_value_and_needs_the_key() {
        assert_eq!(
            insert(&orders(), &row()).unwrap(),
            r#"INSERT INTO "shop"."orders_by_customer" ("customer_id", "placed_at", "order_id", "status", "total") VALUES (42, '2026-12-01 13:30:54.234+0000', 6f1c2d3e-4b5a-4c6d-8e7f-90a1b2c3d4e5, 'paid', 19.99)"#
        );
        let mut keyless = row();
        keyless.remove("order_id");
        assert!(
            insert(&orders(), &keyless)
                .unwrap_err()
                .contains("order_id")
        );
    }

    #[test]
    fn a_delete_names_the_whole_key() {
        assert_eq!(
            delete(&orders(), &row()).unwrap(),
            format!(r#"DELETE FROM "shop"."orders_by_customer" WHERE {KEY}"#)
        );
        let mut half = row();
        half.insert("placed_at".into(), Value::Null);
        assert!(delete(&orders(), &half).unwrap_err().contains("placed_at"));
    }

    #[test]
    fn each_type_is_written_back_as_its_literal() {
        let l = |n: NativeType, v: Value| literal(&ColumnType::Native(n), &v);
        assert_eq!(
            l(NativeType::Int, json!(-2147483648)).unwrap(),
            "-2147483648"
        );
        assert_eq!(
            l(NativeType::BigInt, json!(i64::MIN)).unwrap(),
            i64::MIN.to_string()
        );
        assert_eq!(
            l(NativeType::Varint, json!("-123456789012345678901234567890")).unwrap(),
            "-123456789012345678901234567890"
        );
        assert!(l(NativeType::Int, json!("1; DROP")).is_err());
        assert!(l(NativeType::Int, json!(1.5)).is_err());
        assert_eq!(
            l(NativeType::Decimal, json!("-1234567890.123456789012345678")).unwrap(),
            "-1234567890.123456789012345678"
        );
        assert!(l(NativeType::Decimal, json!("1.2.3")).is_err());
        assert_eq!(l(NativeType::Double, json!(2.5)).unwrap(), "2.5");
        assert_eq!(l(NativeType::Double, json!("NaN")).unwrap(), "NaN");
        assert_eq!(
            l(NativeType::Float, json!("-Infinity")).unwrap(),
            "-Infinity"
        );
        assert_eq!(l(NativeType::Boolean, json!(false)).unwrap(), "false");
        assert_eq!(
            l(NativeType::Text, json!("naïve 'x'")).unwrap(),
            "'naïve ''x'''"
        );
        assert_eq!(l(NativeType::Ascii, json!("")).unwrap(), "''");
        assert_eq!(
            l(NativeType::Date, json!("1970-01-01")).unwrap(),
            "'1970-01-01'"
        );
        assert_eq!(
            l(NativeType::Time, json!("23:59:59.999999999")).unwrap(),
            "'23:59:59.999999999'"
        );
        assert_eq!(
            l(NativeType::Inet, json!("2001:db8::1")).unwrap(),
            "'2001:db8::1'"
        );
        assert_eq!(
            l(NativeType::Timestamp, json!("1999-12-31T23:59:59.999Z")).unwrap(),
            "'1999-12-31 23:59:59.999+0000'"
        );
        assert_eq!(l(NativeType::Timestamp, json!(0)).unwrap(), "0");
        assert_eq!(
            l(
                NativeType::Uuid,
                json!("6F1C2D3E-4B5A-4C6D-8E7F-90A1B2C3D4E5")
            )
            .unwrap(),
            "6f1c2d3e-4b5a-4c6d-8e7f-90a1b2c3d4e5"
        );
        assert!(l(NativeType::Timeuuid, json!("not-a-uuid")).is_err());
        assert_eq!(
            l(NativeType::Duration, json!("1y2mo3d4h5m6s7ms")).unwrap(),
            "1y2mo3d4h5m6s7ms"
        );
        assert!(l(NativeType::Duration, json!("1h; DROP")).is_err());
        // A blob as shown is refused; a typed hex value is taken.
        assert!(l(NativeType::Blob, json!("4 bytes: 0xcafebabe")).is_err());
        assert_eq!(l(NativeType::Blob, json!("0xCAFE")).unwrap(), "0xcafe");
        assert!(l(NativeType::Counter, json!(1)).is_err());
        assert_eq!(l(NativeType::Text, Value::Null).unwrap(), "null");
    }

    #[test]
    fn collections_tuples_and_types_are_written_back_by_their_parts() {
        let list = ColumnType::Collection {
            frozen: false,
            typ: CollectionType::List(Box::new(native_t(NativeType::Int))),
        };
        assert_eq!(literal(&list, &json!([1, 2, 3])).unwrap(), "[1, 2, 3]");
        let set = ColumnType::Collection {
            frozen: false,
            typ: CollectionType::Set(Box::new(native_t(NativeType::Text))),
        };
        assert_eq!(
            literal(&set, &json!(["blue", "green"])).unwrap(),
            "{'blue', 'green'}"
        );
        assert_eq!(literal(&set, &json!([])).unwrap(), "{}");
        // A map's keys come back by their own type.
        let by_int = ColumnType::Collection {
            frozen: false,
            typ: CollectionType::Map(
                Box::new(native_t(NativeType::Int)),
                Box::new(native_t(NativeType::Double)),
            ),
        };
        assert_eq!(literal(&by_int, &json!({"7": 1.5})).unwrap(), "{7: 1.5}");
        let by_text = ColumnType::Collection {
            frozen: false,
            typ: CollectionType::Map(
                Box::new(native_t(NativeType::Text)),
                Box::new(native_t(NativeType::Int)),
            ),
        };
        assert_eq!(literal(&by_text, &json!({"7": 1})).unwrap(), "{'7': 1}");
        let tuple = ColumnType::Tuple(vec![
            native_t(NativeType::Int),
            native_t(NativeType::Text),
            native_t(NativeType::Boolean),
        ]);
        assert_eq!(
            literal(&tuple, &json!([null, "no number", false])).unwrap(),
            "(null, 'no number', false)"
        );
        assert!(literal(&tuple, &json!([1, "x"])).is_err());
        let udt = ColumnType::UserDefinedType {
            frozen: true,
            definition: std::sync::Arc::new(scylla::frame::response::result::UserDefinedType {
                name: "dimensions".into(),
                keyspace: "shop".into(),
                field_types: vec![
                    ("length_cm".into(), native_t(NativeType::Double)),
                    ("weight_kg".into(), native_t(NativeType::Double)),
                ],
            }),
        };
        assert_eq!(
            literal(&udt, &json!({"length_cm": 10.0, "weight_kg": null})).unwrap(),
            r#"{"length_cm": 10.0, "weight_kg": null}"#
        );
        assert!(
            literal(&udt, &json!({"colour": 1}))
                .unwrap_err()
                .contains("colour")
        );
    }

    #[test]
    fn only_the_three_row_writes_run_from_a_review() {
        assert!(is_row_write("UPDATE \"a\".\"b\" SET x = 1 WHERE k = 1"));
        assert!(is_row_write("  insert INTO t (k) VALUES (1)"));
        assert!(is_row_write("DELETE FROM t WHERE k = 1"));
        for s in ["TRUNCATE t", "DROP TABLE t", "SELECT * FROM t", "BATCH", ""] {
            assert!(!is_row_write(s), "{s}");
        }
    }
}
