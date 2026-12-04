//! A CQL value as the document the editor shows (docs/tools/nosql.md,
//! *Cassandra / ScyllaDB*: "a row as a document"). `text`, the integers,
//! the floats and `boolean` are JSON's own; `uuid`, `timeuuid`,
//! `timestamp` (ISO 8601, UTC), `date`, `time`, `duration` and `inet` are
//! strings; `decimal` and `varint` are strings so no digit is lost; a
//! `blob` is its length and its first bytes in hex; `list`, `set` and a
//! tuple are arrays, a `map` and a user-defined type objects; a `counter`
//! is a number. A float JSON cannot hold (`NaN`, `Infinity`) is the CQL
//! literal as a string.

use scylla::value::{CqlDuration, CqlValue};
use serde_json::Value;

/// How many bytes of a blob are shown before it is cut.
pub const BLOB_SHOWN: usize = 32;

/// A cell as JSON. `None` (a null cell) is JSON's null.
pub fn to_json(v: Option<&CqlValue>) -> Value {
    let Some(v) = v else {
        return Value::Null;
    };
    match v {
        CqlValue::Ascii(s) | CqlValue::Text(s) => Value::String(s.clone()),
        CqlValue::Boolean(b) => Value::Bool(*b),
        CqlValue::Blob(b) => Value::String(blob_text(b)),
        CqlValue::Counter(c) => Value::from(c.0),
        CqlValue::Decimal(d) => {
            let (bytes, scale) = d.as_signed_be_bytes_slice_and_exponent();
            Value::String(decimal_text(bytes, scale))
        }
        CqlValue::Date(d) => Value::String(date_text(d.0)),
        CqlValue::Double(f) => float(*f),
        CqlValue::Float(f) => {
            // Through its shortest text, so 3.14f32 reads 3.14 and not
            // 3.140000104904175.
            match f.to_string().parse::<f64>() {
                Ok(x) if f.is_finite() => float(x),
                _ => float(f64::from(*f)),
            }
        }
        CqlValue::Duration(d) => Value::String(duration_text(d)),
        CqlValue::Empty => Value::Null,
        CqlValue::Int(i) => Value::from(*i),
        CqlValue::BigInt(i) => Value::from(*i),
        CqlValue::SmallInt(i) => Value::from(*i),
        CqlValue::TinyInt(i) => Value::from(*i),
        CqlValue::Timestamp(t) => Value::String(timestamp_text(t.0)),
        CqlValue::Inet(ip) => Value::String(ip.to_string()),
        CqlValue::List(items) | CqlValue::Set(items) | CqlValue::Vector(items) => {
            Value::Array(items.iter().map(|x| to_json(Some(x))).collect())
        }
        CqlValue::Map(pairs) => Value::Object(
            pairs
                .iter()
                .map(|(k, v)| (key_text(k), to_json(Some(v))))
                .collect(),
        ),
        CqlValue::UserDefinedType { fields, .. } => Value::Object(
            fields
                .iter()
                .map(|(name, v)| (name.clone(), to_json(v.as_ref())))
                .collect(),
        ),
        CqlValue::Time(t) => Value::String(time_text(t.0)),
        CqlValue::Timeuuid(u) => Value::String(u.to_string()),
        CqlValue::Tuple(items) => Value::Array(items.iter().map(|x| to_json(x.as_ref())).collect()),
        CqlValue::Uuid(u) => Value::String(u.to_string()),
        CqlValue::Varint(v) => Value::String(integer_text(v.as_signed_bytes_be_slice())),
        // A type a later driver adds: its debug form, read-only in effect
        // (the literal writer refuses what it does not know).
        other => Value::String(format!("{other:?}")),
    }
}

/// A value as the text a key or a cell shows: a string bare, anything else
/// as JSON writes it.
pub fn display(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// A map's key as an object key: JSON keys are strings.
fn key_text(k: &CqlValue) -> String {
    display(&to_json(Some(k)))
}

fn float(f: f64) -> Value {
    if f.is_nan() {
        Value::String("NaN".into())
    } else if f.is_infinite() {
        Value::String(if f > 0.0 { "Infinity" } else { "-Infinity" }.into())
    } else {
        serde_json::Number::from_f64(f).map_or(Value::Null, Value::Number)
    }
}

/// `4 bytes: 0xcafebabe`, cut after [`BLOB_SHOWN`] bytes with `…`.
pub fn blob_text(b: &[u8]) -> String {
    let shown: String = b
        .iter()
        .take(BLOB_SHOWN)
        .map(|x| format!("{x:02x}"))
        .collect();
    let more = if b.len() > BLOB_SHOWN { "…" } else { "" };
    if b.is_empty() {
        "0 bytes".into()
    } else {
        format!("{} bytes: 0x{shown}{more}", b.len())
    }
}

/// A two's-complement big-endian integer as decimal text, of any length.
pub fn integer_text(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return "0".into();
    }
    let negative = bytes[0] & 0x80 != 0;
    // The magnitude: for a negative number, invert and add one.
    let mut mag: Vec<u8> = if negative {
        let mut m: Vec<u8> = bytes.iter().map(|b| !b).collect();
        for b in m.iter_mut().rev() {
            let (v, carry) = b.overflowing_add(1);
            *b = v;
            if !carry {
                break;
            }
        }
        m
    } else {
        bytes.to_vec()
    };
    // Repeated division by ten, most significant byte first.
    let mut digits = Vec::new();
    while mag.iter().any(|b| *b != 0) {
        let mut rem: u32 = 0;
        for b in mag.iter_mut() {
            let cur = (rem << 8) | u32::from(*b);
            *b = (cur / 10) as u8;
            rem = cur % 10;
        }
        digits.push(b'0' + rem as u8);
    }
    if digits.is_empty() {
        return "0".into();
    }
    if negative {
        digits.push(b'-');
    }
    digits.reverse();
    String::from_utf8(digits).unwrap_or_default()
}

/// A decimal from its unscaled integer and scale: `-1234567890123456789012345678`
/// with scale 18 reads `-1234567890.123456789012345678`.
pub fn decimal_text(unscaled: &[u8], scale: i32) -> String {
    let int = integer_text(unscaled);
    let (sign, digits) = match int.strip_prefix('-') {
        Some(d) => ("-", d.to_string()),
        None => ("", int),
    };
    if scale <= 0 {
        if digits == "0" {
            return "0".into();
        }
        let zeros = "0".repeat(scale.unsigned_abs() as usize);
        return format!("{sign}{digits}{zeros}");
    }
    let scale = scale as usize;
    let padded = if digits.len() <= scale {
        format!("{}{digits}", "0".repeat(scale - digits.len() + 1))
    } else {
        digits
    };
    let (whole, frac) = padded.split_at(padded.len() - scale);
    format!("{sign}{whole}.{frac}")
}

/// A CQL `date` (days since -5877641-06-23, that is 2^31 days before the
/// epoch) as `YYYY-MM-DD`.
pub fn date_text(raw: u32) -> String {
    let days = i64::from(raw) - (1_i64 << 31);
    let (y, m, d) = hs_ui::datefield::civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Milliseconds since the epoch as ISO 8601 in UTC: `2026-12-01T13:30:54.234Z`.
pub fn timestamp_text(ms: i64) -> String {
    let days = ms.div_euclid(86_400_000);
    let rem = ms.rem_euclid(86_400_000);
    let (y, m, d) = hs_ui::datefield::civil_from_days(days);
    let (h, rem) = (rem / 3_600_000, rem % 3_600_000);
    let (min, rem) = (rem / 60_000, rem % 60_000);
    let (s, milli) = (rem / 1000, rem % 1000);
    format!("{y:04}-{m:02}-{d:02}T{h:02}:{min:02}:{s:02}.{milli:03}Z")
}

/// Nanoseconds since midnight as `HH:MM:SS`, with the fraction when there
/// is one (`13:30:54.234`, `23:59:59.999999999`).
pub fn time_text(ns: i64) -> String {
    let secs = ns.div_euclid(1_000_000_000);
    let frac = ns.rem_euclid(1_000_000_000);
    let (h, rem) = (secs / 3600, secs % 3600);
    let (m, s) = (rem / 60, rem % 60);
    let base = format!("{h:02}:{m:02}:{s:02}");
    if frac == 0 {
        return base;
    }
    let digits = format!("{frac:09}");
    format!("{base}.{}", digits.trim_end_matches('0'))
}

/// A duration as CQL writes one (`1y2mo3d4h5m6s7ms`), which is also how it
/// is typed back.
pub fn duration_text(d: &CqlDuration) -> String {
    let negative = d.months < 0 || d.days < 0 || d.nanoseconds < 0;
    let months = i64::from(d.months).unsigned_abs();
    let days = i64::from(d.days).unsigned_abs();
    let mut ns = d.nanoseconds.unsigned_abs();
    let mut out = String::new();
    if negative {
        out.push('-');
    }
    let mut part = |n: u64, unit: &str| {
        if n > 0 {
            out.push_str(&format!("{n}{unit}"));
        }
    };
    part(months / 12, "y");
    part(months % 12, "mo");
    part(days, "d");
    for (size, unit) in [
        (3_600_000_000_000, "h"),
        (60_000_000_000, "m"),
        (1_000_000_000, "s"),
        (1_000_000, "ms"),
        (1_000, "us"),
        (1, "ns"),
    ] {
        part(ns / size, unit);
        ns %= size;
    }
    if out.is_empty() || out == "-" {
        return "0s".into();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use scylla::value::{Counter, CqlDate, CqlDecimal, CqlTime, CqlTimestamp, CqlVarint};
    use serde_json::json;

    fn varint(text_bytes: &[u8]) -> String {
        integer_text(text_bytes)
    }

    #[test]
    fn integers_of_any_length_read_in_full() {
        assert_eq!(varint(&[]), "0");
        assert_eq!(varint(&[0]), "0");
        assert_eq!(varint(&[0x7f]), "127");
        assert_eq!(varint(&[0x80]), "-128");
        assert_eq!(varint(&[0xff]), "-1");
        assert_eq!(varint(&[0x00, 0xff]), "255");
        assert_eq!(varint(&[0x0f, 0x42, 0x40]), "1000000");
        // The bench's 30-digit varint, -123456789012345678901234567890.
        let n: i128 = -123_456_789_012_345_678_901_234_567_890;
        let bytes = n.to_be_bytes();
        assert_eq!(varint(&bytes), "-123456789012345678901234567890");
        let p: i128 = 123_456_789_012_345_678_901_234_567_890;
        assert_eq!(varint(&p.to_be_bytes()), "123456789012345678901234567890");
    }

    #[test]
    fn decimals_keep_every_digit() {
        let d = |n: i128, scale: i32| {
            let v = CqlDecimal::from_signed_be_bytes_and_exponent(n.to_be_bytes().to_vec(), scale);
            to_json(Some(&CqlValue::Decimal(v)))
        };
        assert_eq!(d(1999, 2), json!("19.99"));
        // The bench's extreme, -1234567890.123456789012345678.
        assert_eq!(
            d(-1_234_567_890_123_456_789_012_345_678, 18),
            json!("-1234567890.123456789012345678")
        );
        assert_eq!(d(5, 3), json!("0.005"));
        assert_eq!(d(-5, 3), json!("-0.005"));
        assert_eq!(d(0, 0), json!("0"));
        assert_eq!(d(0, 4), json!("0.0000"));
        // A negative scale multiplies.
        assert_eq!(d(12, -3), json!("12000"));
    }

    #[test]
    fn times_and_dates_read_as_iso_strings() {
        assert_eq!(timestamp_text(0), "1970-01-01T00:00:00.000Z");
        // 2026-12-01 13:30:54.234 UTC, the bench's typical row.
        assert_eq!(
            timestamp_text(1_796_131_854_234),
            "2026-12-01T13:30:54.234Z"
        );
        // Before the epoch.
        assert_eq!(timestamp_text(-1), "1969-12-31T23:59:59.999Z");
        assert_eq!(timestamp_text(946_684_799_999), "1999-12-31T23:59:59.999Z");
        assert_eq!(date_text(1 << 31), "1970-01-01");
        assert_eq!(date_text((1 << 31) + 20_423), "2025-12-01");
        assert_eq!(
            to_json(Some(&CqlValue::Date(CqlDate((1 << 31) + 1)))),
            json!("1970-01-02")
        );
        assert_eq!(time_text(0), "00:00:00");
        assert_eq!(time_text(48_654_234_000_000), "13:30:54.234");
        assert_eq!(time_text(86_399_999_999_999), "23:59:59.999999999");
        assert_eq!(
            to_json(Some(&CqlValue::Time(CqlTime(1_000_000_000)))),
            json!("00:00:01")
        );
        assert_eq!(
            to_json(Some(&CqlValue::Timestamp(CqlTimestamp(0)))),
            json!("1970-01-01T00:00:00.000Z")
        );
    }

    #[test]
    fn a_duration_reads_as_cql_writes_it() {
        let d = |months, days, nanoseconds| {
            duration_text(&CqlDuration {
                months,
                days,
                nanoseconds,
            })
        };
        assert_eq!(d(0, 0, 5_400_000_000_000), "1h30m");
        // 1y2mo3d4h5m6s7ms, the bench's extreme.
        assert_eq!(d(14, 3, 14_706_007_000_000), "1y2mo3d4h5m6s7ms");
        assert_eq!(d(0, 0, 0), "0s");
        assert_eq!(d(0, -1, 0), "-1d");
        assert_eq!(d(0, 0, 1_001), "1us1ns");
    }

    #[test]
    fn every_kind_of_value_becomes_its_document_value() {
        assert_eq!(to_json(None), Value::Null);
        assert_eq!(to_json(Some(&CqlValue::Text("a".into()))), json!("a"));
        assert_eq!(to_json(Some(&CqlValue::Ascii("b".into()))), json!("b"));
        assert_eq!(to_json(Some(&CqlValue::Boolean(true))), json!(true));
        assert_eq!(
            to_json(Some(&CqlValue::Int(-2_147_483_648))),
            json!(-2_147_483_648)
        );
        assert_eq!(to_json(Some(&CqlValue::BigInt(i64::MIN))), json!(i64::MIN));
        assert_eq!(to_json(Some(&CqlValue::SmallInt(-32768))), json!(-32768));
        assert_eq!(to_json(Some(&CqlValue::TinyInt(-128))), json!(-128));
        assert_eq!(to_json(Some(&CqlValue::Float(0.1))), json!(0.1));
        assert_eq!(
            to_json(Some(&CqlValue::Double(1.7976931348623157e308))),
            json!(1.7976931348623157e308)
        );
        // What JSON cannot hold is the CQL literal, as a string.
        assert_eq!(to_json(Some(&CqlValue::Double(f64::NAN))), json!("NaN"));
        assert_eq!(
            to_json(Some(&CqlValue::Float(f32::NEG_INFINITY))),
            json!("-Infinity")
        );
        assert_eq!(
            to_json(Some(&CqlValue::Counter(Counter(5_000_000_000)))),
            json!(5_000_000_000_i64)
        );
        assert_eq!(
            to_json(Some(&CqlValue::Varint(CqlVarint::from_signed_bytes_be(
                vec![0x0f, 0x42, 0x40]
            )))),
            json!("1000000")
        );
        assert_eq!(
            to_json(Some(&CqlValue::Inet(
                "2001:db8::ff00:42:8329".parse().unwrap()
            ))),
            json!("2001:db8::ff00:42:8329")
        );
        assert_eq!(
            to_json(Some(&CqlValue::Blob(vec![0xca, 0xfe, 0xba, 0xbe]))),
            json!("4 bytes: 0xcafebabe")
        );
        assert_eq!(to_json(Some(&CqlValue::Blob(vec![]))), json!("0 bytes"));
        let long = to_json(Some(&CqlValue::Blob(vec![0xab; 2048])));
        assert!(long.as_str().unwrap().starts_with("2048 bytes: 0xabab"));
        assert!(long.as_str().unwrap().ends_with('…'));
        // Collections, a tuple with a null, a user-defined type.
        assert_eq!(
            to_json(Some(&CqlValue::List(vec![
                CqlValue::Int(1),
                CqlValue::Int(2)
            ]))),
            json!([1, 2])
        );
        assert_eq!(
            to_json(Some(&CqlValue::Set(vec![CqlValue::Text("blue".into())]))),
            json!(["blue"])
        );
        assert_eq!(
            to_json(Some(&CqlValue::Map(vec![(
                CqlValue::Int(7),
                CqlValue::Double(1.5)
            )]))),
            json!({"7": 1.5})
        );
        assert_eq!(
            to_json(Some(&CqlValue::Tuple(vec![
                None,
                Some(CqlValue::Text("no number".into())),
                Some(CqlValue::Boolean(false))
            ]))),
            json!([null, "no number", false])
        );
        assert_eq!(
            to_json(Some(&CqlValue::UserDefinedType {
                keyspace: "shop".into(),
                name: "dimensions".into(),
                fields: vec![
                    ("length_cm".into(), Some(CqlValue::Double(0.0))),
                    ("width_cm".into(), None)
                ],
            })),
            json!({"length_cm": 0.0, "width_cm": null})
        );
        assert_eq!(to_json(Some(&CqlValue::Empty)), Value::Null);
    }
}
