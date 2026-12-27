//! Documents written to a file (docs/tools/nosql.md §10): a JSON array,
//! JSON lines, MongoDB Extended JSON or CSV, one document at a time, so a
//! collection of any size is never held in memory.

use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};

use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// One array, plain values.
    Json,
    /// One document a line, plain values.
    JsonLines,
    /// One document a line, MongoDB's typed values kept (`{"$oid": …}`).
    Extended,
    /// A header and a row per document, nested fields as dotted columns.
    Csv,
}

impl Format {
    pub fn extension(self) -> &'static str {
        match self {
            Format::Json => "json",
            Format::JsonLines | Format::Extended => "jsonl",
            Format::Csv => "csv",
        }
    }
}

/// A document without MongoDB's type wrappers: an ObjectId, a date, a
/// decimal and bytes as their text, a long as its number.
pub fn plain(v: &Value) -> Value {
    match v {
        Value::Array(a) => Value::Array(a.iter().map(plain).collect()),
        Value::Object(map) => {
            if let Some((k, x)) = map.iter().next()
                && let Some(unwrapped) = unwrapped(k, x)
                && map.len() == 1
            {
                return unwrapped;
            }
            Value::Object(map.iter().map(|(k, x)| (k.clone(), plain(x))).collect())
        }
        other => other.clone(),
    }
}

fn unwrapped(key: &str, v: &Value) -> Option<Value> {
    Some(match (key, v) {
        ("$oid" | "$numberDecimal" | "$uuid" | "$symbol" | "$code", v) => v.clone(),
        // A date outside the years ISO text covers is its milliseconds.
        ("$date", Value::Object(ms)) => plain(&Value::Object(ms.clone())),
        ("$date", v) => v.clone(),
        ("$numberLong" | "$numberInt", Value::String(s)) => {
            s.parse::<i64>().map_or_else(|_| v.clone(), Value::from)
        }
        // Infinity and NaN have no JSON number: they stay text.
        ("$numberDouble", Value::String(s)) => s
            .parse::<f64>()
            .ok()
            .and_then(serde_json::Number::from_f64)
            .map_or_else(|| v.clone(), Value::Number),
        ("$binary", Value::Object(b)) => b.get("base64").cloned().unwrap_or(Value::Null),
        _ => return None,
    })
}

/// The document's CSV cells: nested documents as dotted columns, and an
/// array whole, as JSON, since a cell that says "3 items" loses them.
fn cells(doc: &Value) -> Vec<(String, String)> {
    fn walk(prefix: &str, v: &Value, out: &mut Vec<(String, String)>) {
        match v {
            Value::Object(map) if !map.is_empty() => {
                for (k, x) in map {
                    let path = if prefix.is_empty() {
                        k.clone()
                    } else {
                        format!("{prefix}.{k}")
                    };
                    walk(&path, x, out);
                }
            }
            Value::Null => out.push((prefix.into(), String::new())),
            Value::String(s) => out.push((prefix.into(), s.clone())),
            other => out.push((prefix.into(), other.to_string())),
        }
    }
    let mut out = Vec::new();
    walk("", doc, &mut out);
    out
}

/// A file being written. It is `<name>.part` until [`Writer::finish`], so
/// an export that fails never replaces the file that was there.
pub struct Writer {
    format: Format,
    path: PathBuf,
    part: PathBuf,
    out: BufWriter<File>,
    written: u64,
    /// CSV: every column seen, `_id` first. The header needs them all, so
    /// the rows wait as JSON lines in the part file.
    columns: Vec<String>,
    known: std::collections::HashSet<String>,
}

impl Writer {
    pub fn create(path: &Path, format: Format) -> std::io::Result<Self> {
        let part = beside(path, "part");
        Ok(Self {
            format,
            path: path.to_path_buf(),
            out: BufWriter::new(File::create(&part)?),
            part,
            written: 0,
            columns: Vec::new(),
            known: Default::default(),
        })
    }

    pub fn written(&self) -> u64 {
        self.written
    }

    pub fn add(&mut self, doc: &Value) -> std::io::Result<()> {
        let doc = match self.format {
            Format::Extended => doc.clone(),
            _ => plain(doc),
        };
        match self.format {
            Format::Json => self
                .out
                .write_all(if self.written == 0 { b"[\n" } else { b",\n" })?,
            Format::Csv => {
                for (path, _) in cells(&doc) {
                    if self.known.insert(path.clone()) {
                        self.columns.push(path);
                    }
                }
            }
            _ => {}
        }
        serde_json::to_writer(&mut self.out, &doc)?;
        if self.format != Format::Json {
            self.out.write_all(b"\n")?;
        }
        self.written += 1;
        Ok(())
    }

    /// Close the file and put it in place: a whole one, whether every
    /// document was written or the export was stopped part-way.
    pub fn finish(mut self) -> std::io::Result<u64> {
        if self.format == Format::Json {
            let end: &[u8] = if self.written == 0 { b"[]\n" } else { b"\n]\n" };
            self.out.write_all(end)?;
        }
        self.out.flush()?;
        drop(self.out);
        if self.format == Format::Csv {
            if let Some(i) = self.columns.iter().position(|c| c == "_id") {
                self.columns[..=i].rotate_right(1);
            }
            let table = beside(&self.path, "csv.part");
            let made = csv_from(&self.part, &table, &self.columns);
            std::fs::remove_file(&self.part)?;
            if let Err(e) = made {
                let _ = std::fs::remove_file(&table);
                return Err(e);
            }
            self.part = table;
        }
        std::fs::rename(&self.part, &self.path)?;
        Ok(self.written)
    }

    /// Leave nothing behind: the export failed.
    pub fn discard(self) {
        drop(self.out);
        let _ = std::fs::remove_file(&self.part);
    }
}

pub(crate) fn beside(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".");
    name.push(suffix);
    path.with_file_name(name)
}

fn csv_from(lines: &Path, to: &Path, columns: &[String]) -> std::io::Result<()> {
    let mut out = csv::WriterBuilder::new()
        .terminator(csv::Terminator::CRLF)
        .from_path(to)?;
    if columns.is_empty() {
        return out.flush();
    }
    out.write_record(columns)?;
    for line in BufReader::new(File::open(lines)?).lines() {
        let doc: Value = serde_json::from_str(&line?)?;
        let cells: std::collections::HashMap<String, String> = cells(&doc).into_iter().collect();
        out.write_record(
            columns
                .iter()
                .map(|c| cells.get(c).map(String::as_str).unwrap_or_default()),
        )?;
    }
    out.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn doc() -> Value {
        json!({
            "_id": {"$oid": "68e8a1b2c3d4e5f601020304"},
            "at": {"$date": "2026-12-27T01:02:03Z"},
            "customer": {"name": "Ada, \"the first\"", "vip": true},
            "big": {"$numberLong": "9007199254740993"},
            "lines": [{"sku": "A"}, {"sku": "B"}],
            "note": null
        })
    }

    fn write(format: Format, docs: &[Value]) -> String {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("orders.out");
        let mut w = Writer::create(&path, format).unwrap();
        for d in docs {
            w.add(d).unwrap();
        }
        assert_eq!(w.written(), docs.len() as u64);
        assert_eq!(w.finish().unwrap(), docs.len() as u64);
        let left: Vec<_> = std::fs::read_dir(dir.path()).unwrap().collect();
        assert_eq!(left.len(), 1, "only the finished file is left: {left:?}");
        std::fs::read_to_string(&path).unwrap()
    }

    #[test]
    fn json_is_an_array_of_plain_values() {
        let v: Value = serde_json::from_str(&write(Format::Json, &[doc(), json!({})])).unwrap();
        assert_eq!(v.as_array().unwrap().len(), 2);
        assert_eq!(v[0]["_id"], "68e8a1b2c3d4e5f601020304");
        assert_eq!(v[0]["at"], "2026-12-27T01:02:03Z");
        assert_eq!(v[0]["big"], json!(9_007_199_254_740_993_i64));
        assert_eq!(v[0]["lines"][1]["sku"], "B");
        // Nothing to write is still a JSON file.
        let none: Value = serde_json::from_str(&write(Format::Json, &[])).unwrap();
        assert_eq!(none, json!([]));
    }

    #[test]
    fn json_lines_are_plain_and_extended_ones_keep_their_types() {
        let lines = write(Format::JsonLines, &[doc(), doc()]);
        assert_eq!(lines.lines().count(), 2);
        let first: Value = serde_json::from_str(lines.lines().next().unwrap()).unwrap();
        assert_eq!(first["customer"]["vip"], true);
        assert_eq!(first["at"], "2026-12-27T01:02:03Z");
        let extended = write(Format::Extended, &[doc()]);
        assert_eq!(serde_json::from_str::<Value>(&extended).unwrap(), doc());
    }

    #[test]
    fn csv_has_a_column_for_every_field_any_document_has() {
        let text = write(
            Format::Csv,
            &[
                json!({"a": 1, "_id": "x"}),
                doc(),
                json!({"late": "multi\nline"}),
            ],
        );
        let header = text.split("\r\n").next().unwrap();
        assert_eq!(
            header,
            "_id,a,at,big,customer.name,customer.vip,lines,note,late"
        );
        let rows: Vec<&str> = text.trim_end().split("\r\n").skip(1).collect();
        assert_eq!(rows[0], "x,1,,,,,,,");
        assert_eq!(
            rows[1],
            "68e8a1b2c3d4e5f601020304,,2026-12-27T01:02:03Z,9007199254740993,\
             \"Ada, \"\"the first\"\"\",true,\"[{\"\"sku\"\":\"\"A\"\"},{\"\"sku\"\":\"\"B\"\"}]\",,"
        );
        assert_eq!(rows[2], ",,,,,,,,\"multi\nline\"");
    }

    #[test]
    fn a_failed_export_leaves_the_old_file_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("orders.json");
        std::fs::write(&path, "the old one").unwrap();
        let mut w = Writer::create(&path, Format::Json).unwrap();
        w.add(&doc()).unwrap();
        w.discard();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "the old one");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_wrapper_beside_other_fields_is_a_document() {
        let odd = json!({"$oid": "x", "y": 1});
        assert_eq!(plain(&odd), odd);
        assert_eq!(
            plain(&json!({"$date": {"$numberLong": "-99999999999999"}})),
            json!(-99_999_999_999_999_i64)
        );
        assert_eq!(plain(&json!({"$numberDouble": "NaN"})), json!("NaN"));
    }
}
