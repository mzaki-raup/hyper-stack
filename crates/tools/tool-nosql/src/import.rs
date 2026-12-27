//! Documents read from a file (docs/tools/nosql.md §10): a JSON array, JSON
//! lines or CSV, one document at a time. A row that is no document is an
//! error of its own, so the import can skip it and go on.

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

use serde_json::{Map, Value, json};

/// Rows looked at to guess a CSV column's type.
const GUESS_ROWS: usize = 200;

/// What a CSV column's text becomes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColumnType {
    Text,
    Number,
    Boolean,
    /// An array or a document written as JSON.
    Json,
    /// MongoDB only: the store has a type for it.
    Date,
    ObjectId,
    /// The column is not imported.
    Skip,
}

/// A CSV column and what is done with it. A dotted name is a nested field.
#[derive(Debug, Clone, PartialEq)]
pub struct Column {
    pub name: String,
    pub kind: ColumnType,
}

/// A row that is no document: where it is, and why.
#[derive(Debug, Clone, PartialEq)]
pub struct BadRow {
    /// Counted from 1, over the documents (a CSV's header is not one).
    pub row: u64,
    pub why: String,
}

pub type Row = Result<Value, BadRow>;

/// Whether the file is read as CSV: by its name, else by not being JSON.
pub fn is_csv(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("csv") || e.eq_ignore_ascii_case("tsv"))
}

/// The columns of a CSV file with the type each one's first rows suggest.
pub fn csv_columns(path: &Path, typed: bool) -> Result<Vec<Column>, String> {
    let mut r = csv_reader(path)?;
    let names: Vec<String> = r
        .headers()
        .map_err(|e| e.to_string())?
        .iter()
        .map(str::to_string)
        .collect();
    let rows: Vec<csv::StringRecord> = r.records().take(GUESS_ROWS).flatten().collect();
    Ok(names
        .into_iter()
        .enumerate()
        .map(|(i, name)| Column {
            kind: guess(rows.iter().filter_map(|r| r.get(i)), typed),
            name,
        })
        .collect())
}

fn csv_reader(path: &Path) -> Result<csv::Reader<File>, String> {
    let tabs = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("tsv"));
    csv::ReaderBuilder::new()
        .delimiter(if tabs { b'\t' } else { b',' })
        .flexible(true)
        .from_path(path)
        .map_err(|e| e.to_string())
}

/// The narrowest type every value of a column fits; text when none does.
fn guess<'a>(cells: impl Iterator<Item = &'a str>, typed: bool) -> ColumnType {
    let cells: Vec<&str> = cells.filter(|c| !c.is_empty()).collect();
    if cells.is_empty() {
        return ColumnType::Text;
    }
    let mut kinds = vec![ColumnType::Boolean, ColumnType::Number, ColumnType::Json];
    if typed {
        kinds.extend([ColumnType::ObjectId, ColumnType::Date]);
    }
    kinds
        .into_iter()
        .find(|k| cells.iter().all(|c| cell(c, *k).is_ok()))
        .unwrap_or(ColumnType::Text)
}

/// One cell as its column's type.
fn cell(text: &str, kind: ColumnType) -> Result<Value, String> {
    let no = |what: &str| Err(format!("{text:?} is not {what}"));
    match kind {
        ColumnType::Text | ColumnType::Skip => Ok(Value::String(text.to_string())),
        ColumnType::Boolean => match text {
            "true" | "TRUE" | "True" => Ok(true.into()),
            "false" | "FALSE" | "False" => Ok(false.into()),
            _ => no("true or false"),
        },
        // JSON's own idea of a number, so a phone number or a code with a
        // leading zero stays text and no digit is lost.
        ColumnType::Number => match serde_json::from_str::<Value>(text) {
            Ok(v @ Value::Number(_)) if exact(text, &v) => Ok(v),
            _ => no("a number"),
        },
        ColumnType::Json => match serde_json::from_str::<Value>(text) {
            Ok(v @ (Value::Array(_) | Value::Object(_))) => Ok(v),
            _ => no("a JSON array or document"),
        },
        ColumnType::ObjectId => {
            if text.len() == 24 && text.bytes().all(|b| b.is_ascii_hexdigit()) {
                Ok(json!({ "$oid": text }))
            } else {
                no("an ObjectId")
            }
        }
        ColumnType::Date => match date(text) {
            Some(d) => Ok(json!({ "$date": d })),
            None => no("a date"),
        },
    }
}

/// A whole number too long for 64 bits would come back as a float with its
/// last digits gone.
fn exact(text: &str, v: &Value) -> bool {
    v.is_i64() || v.is_u64() || text.contains(['.', 'e', 'E'])
}

/// ISO text as the driver wants it: a day alone is midnight UTC.
fn date(text: &str) -> Option<String> {
    let b = text.as_bytes();
    let digits =
        |r: std::ops::Range<usize>| b.get(r).is_some_and(|s| s.iter().all(u8::is_ascii_digit));
    if !(digits(0..4) && digits(5..7) && digits(8..10) && b[4] == b'-' && b[7] == b'-') {
        return None;
    }
    let full = match b.len() {
        10 => format!("{text}T00:00:00Z"),
        _ if matches!(b[10], b'T' | b' ') => {
            let mut t = text.replacen(' ', "T", 1);
            let zoned = t.ends_with('Z') || t[11..].contains(['+', '-']);
            if !zoned {
                t.push('Z');
            }
            t
        }
        _ => return None,
    };
    bson::DateTime::parse_rfc3339_str(&full)
        .is_ok()
        .then_some(full)
}

/// Documents shown before anything is written.
const PREVIEW_ROWS: usize = 5;

/// What a file's first documents look like.
pub struct Preview {
    /// A CSV's columns; none for JSON.
    pub columns: Vec<Column>,
    /// The documents as JSON, or why a row is none.
    pub rows: Vec<Result<String, String>>,
    /// The names at their top, for a key to be picked from.
    pub fields: Vec<String>,
}

/// Read the first documents, a CSV's with `columns` or with guessed ones.
pub fn preview(path: &Path, columns: Option<Vec<Column>>, typed: bool) -> Result<Preview, String> {
    let columns = match columns {
        Some(c) => c,
        None if is_csv(path) => csv_columns(path, typed)?,
        None => Vec::new(),
    };
    let mut fields: Vec<String> = Vec::new();
    let rows = open(path, &columns)?
        .take(PREVIEW_ROWS)
        .map(|r| match r {
            Ok(v) => {
                for k in v.as_object().into_iter().flat_map(|o| o.keys()) {
                    if !fields.contains(k) {
                        fields.push(k.clone());
                    }
                }
                Ok(v.to_string().chars().take(400).collect())
            }
            Err(bad) => Err(format!("{}: {}", bad.row, bad.why)),
        })
        .collect();
    Ok(Preview {
        columns,
        rows,
        fields,
    })
}

/// Read `path` document by document.
pub fn open(
    path: &Path,
    columns: &[Column],
) -> Result<Box<dyn Iterator<Item = Row> + Send>, String> {
    if is_csv(path) {
        let columns = columns.to_vec();
        let rows = csv_reader(path)?.into_records();
        return Ok(Box::new(rows.enumerate().map(move |(i, r)| {
            let row = i as u64 + 1;
            let bad = |why: String| BadRow { row, why };
            let r = r.map_err(|e| bad(e.to_string()))?;
            document(&r, &columns).map_err(bad)
        })));
    }
    let mut file = File::open(path).map_err(|e| e.to_string())?;
    // A byte order mark is no part of the JSON.
    let mut head = [0_u8; 3];
    let n = file.read(&mut head).map_err(|e| e.to_string())?;
    let start = if n == 3 && head == [0xEF, 0xBB, 0xBF] {
        3
    } else {
        0
    };
    file.seek(SeekFrom::Start(start))
        .map_err(|e| e.to_string())?;
    Ok(Box::new(Values {
        bytes: BufReader::new(file).bytes(),
        row: 0,
        lines: None,
        done: false,
    }))
}

fn document(r: &csv::StringRecord, columns: &[Column]) -> Result<Value, String> {
    let mut doc = Map::new();
    for (i, c) in columns.iter().enumerate() {
        // An empty cell is a field the document does not have.
        let text = match r.get(i) {
            Some(t) if !t.is_empty() && c.kind != ColumnType::Skip => t,
            _ => continue,
        };
        let v = cell(text, c.kind).map_err(|e| format!("{}: {e}", c.name))?;
        put(&mut doc, &c.name, v)?;
    }
    Ok(Value::Object(doc))
}

/// Set `a.b.c` to `v`, making the documents on the way.
fn put(doc: &mut Map<String, Value>, path: &str, v: Value) -> Result<(), String> {
    match path.split_once('.') {
        Some((first, rest)) if !first.is_empty() && !rest.is_empty() => {
            match doc
                .entry(first.to_string())
                .or_insert_with(|| Value::Object(Map::new()))
            {
                Value::Object(inner) => put(inner, rest, v),
                _ => Err(format!("{first} is a value and a document at once")),
            }
        }
        _ => {
            if doc.contains_key(path) {
                return Err(format!("{path} is there twice"));
            }
            doc.insert(path.to_string(), v);
            Ok(())
        }
    }
}

/// The documents of a JSON file. An array's, or any run of values: the file
/// is cut where one value ends, so a bad one is skipped alone. When the
/// first line is a whole document the file is JSON lines, and is cut at its
/// lines, so an unclosed bracket spoils its own line and no other.
struct Values<R: Iterator<Item = std::io::Result<u8>>> {
    bytes: R,
    row: u64,
    lines: Option<bool>,
    done: bool,
}

impl<R: Iterator<Item = std::io::Result<u8>>> Values<R> {
    /// The next value's text; `None` at the end of the file.
    fn next_text(&mut self) -> std::io::Result<Option<Vec<u8>>> {
        let mut text = Vec::new();
        let (mut depth, mut quoted, mut escaped) = (0_u32, false, false);
        for b in self.bytes.by_ref() {
            let b = b?;
            if self.lines == Some(true) {
                if b == b'\n' {
                    if text.iter().any(|b: &u8| !b.is_ascii_whitespace()) {
                        return Ok(Some(text));
                    }
                    text.clear();
                } else {
                    text.push(b);
                }
                continue;
            }
            if text.is_empty() {
                match b {
                    b if b.is_ascii_whitespace() => continue,
                    // The array around the documents, and what parts them.
                    b'[' if self.lines.is_none() => {
                        self.lines = Some(false);
                        continue;
                    }
                    b',' | b']' => continue,
                    _ => {}
                }
            }
            text.push(b);
            if quoted {
                match b {
                    _ if escaped => escaped = false,
                    b'\\' => escaped = true,
                    b'"' => quoted = false,
                    _ => {}
                }
                continue;
            }
            match b {
                b'"' => quoted = true,
                b'{' | b'[' => depth += 1,
                b'}' | b']' if depth > 1 => depth -= 1,
                b'}' | b']' if depth == 1 => {
                    // The first value decides: whole on one line, it is
                    // JSON lines.
                    if self.lines.is_none() {
                        self.lines = Some(!text.contains(&b'\n'));
                    }
                    return Ok(Some(text));
                }
                // A bare word or number between the documents.
                b',' | b']' | b'\n' if depth == 0 => {
                    text.pop();
                    return Ok(Some(text));
                }
                _ => {}
            }
        }
        self.done = true;
        Ok((!text.iter().all(u8::is_ascii_whitespace)).then_some(text))
    }
}

impl<R: Iterator<Item = std::io::Result<u8>>> Iterator for Values<R> {
    type Item = Row;

    fn next(&mut self) -> Option<Row> {
        if self.done {
            return None;
        }
        let text = self.next_text();
        self.row += 1;
        let bad = |why: String| BadRow { row: self.row, why };
        match text {
            Ok(None) => None,
            Ok(Some(text)) => Some(match serde_json::from_slice(&text) {
                Ok(v @ Value::Object(_)) => Ok(v),
                Ok(_) => Err(bad("not a document".into())),
                Err(e) => Err(bad(e.to_string())),
            }),
            // The file cannot be read any further.
            Err(e) => {
                self.done = true;
                Some(Err(bad(e.to_string())))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(name: &str, text: &str, columns: &[Column]) -> Vec<Row> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(name);
        std::fs::write(&path, text).unwrap();
        open(&path, columns).unwrap().collect()
    }

    fn good(rows: Vec<Row>) -> Vec<Value> {
        rows.into_iter().map(|r| r.unwrap()).collect()
    }

    #[test]
    fn arrays_lines_and_laid_out_documents_are_all_read() {
        let want = vec![json!({"a": [1, {"b": "}],\"{"}]}), json!({"c": null})];
        let compact = r#"{"a": [1, {"b": "}],\"{"}]}"#;
        for (name, text) in [
            ("a.json", format!("[{compact}, {{\"c\": null}}]")),
            (
                "a.json",
                format!("\u{feff}[\n{compact}\n,\n{{\"c\":\nnull}}\n]\n"),
            ),
            ("a.jsonl", format!("{compact}\n\n{{\"c\": null}}")),
            ("a.jsonl", format!("{compact}\r\n{{\"c\": null}}\r\n")),
            (
                "a.json",
                "{\n \"a\": [1, {\"b\": \"}],\\\"{\"}]\n}\n{\n \"c\": null\n}".into(),
            ),
        ] {
            assert_eq!(good(read(name, &text, &[])), want, "{text}");
        }
        assert!(read("a.json", "[]", &[]).is_empty());
        assert!(read("a.json", " \n", &[]).is_empty());
    }

    #[test]
    fn a_bad_row_is_told_apart_from_the_rest() {
        let rows = read(
            "a.jsonl",
            "{\"a\":1}\n{\"a\":[\n{\"a\":3}\n7\n{\"a\":5}\n",
            &[],
        );
        let bad: Vec<u64> = rows
            .iter()
            .filter_map(|r| r.as_ref().err().map(|b| b.row))
            .collect();
        assert_eq!((rows.len(), bad), (5, vec![2, 4]), "{rows:?}");
        let rows = read("a.json", "[{\"a\":1}, {\"a\":oops}, 7, {\"a\":4}]", &[]);
        let bad: Vec<u64> = rows
            .iter()
            .filter_map(|r| r.as_ref().err().map(|b| b.row))
            .collect();
        assert_eq!((rows.len(), bad), (4, vec![2, 3]), "{rows:?}");
        // Cut off in the middle: the last one is bad, and it ends.
        let rows = read("a.json", "[{\"a\":1}, {\"a\":", &[]);
        assert!(rows.len() == 2 && rows[1].is_err(), "{rows:?}");
    }

    const CSV: &str = "_id,total,paid,when,code,customer.name,lines,empty\r\n\
        68e8a1b2c3d4e5f601020304,12.5,true,2026-12-27,007,\"Ada, L\",\"[{\"\"sku\"\":\"\"A\"\"}]\",\r\n\
        68e8a1b2c3d4e5f601020305,3,false,2026-12-27T01:02:03,010,,[],\r\n";

    #[test]
    fn csv_columns_get_the_type_their_values_have() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.csv");
        std::fs::write(&path, CSV).unwrap();
        let kinds = |typed| -> Vec<ColumnType> {
            csv_columns(&path, typed)
                .unwrap()
                .into_iter()
                .map(|c| c.kind)
                .collect()
        };
        use ColumnType::*;
        assert_eq!(
            kinds(true),
            [ObjectId, Number, Boolean, Date, Text, Text, Json, Text]
        );
        // A store without those types keeps them as text.
        assert_eq!(
            kinds(false),
            [Text, Number, Boolean, Text, Text, Text, Json, Text]
        );
        let columns = csv_columns(&path, true).unwrap();
        let docs = good(open(&path, &columns).unwrap().collect());
        assert_eq!(
            docs[0],
            json!({
                "_id": {"$oid": "68e8a1b2c3d4e5f601020304"}, "total": 12.5, "paid": true,
                "when": {"$date": "2026-12-27T00:00:00Z"}, "code": "007",
                "customer": {"name": "Ada, L"}, "lines": [{"sku": "A"}]
            })
        );
        assert_eq!(docs[1]["when"], json!({"$date": "2026-12-27T01:02:03Z"}));
        assert_eq!(docs[1].get("customer"), None, "an empty cell is no field");
    }

    #[test]
    fn a_cell_of_the_wrong_type_is_a_bad_row_that_names_its_column() {
        let columns = [Column {
            name: "n".into(),
            kind: ColumnType::Number,
        }];
        let rows = read("a.csv", "n\n1\ntwo\n12345678901234567890123\n", &columns);
        assert_eq!(rows[0], Ok(json!({"n": 1})));
        let bad = rows[1].as_ref().unwrap_err();
        assert_eq!(
            (bad.row, bad.why.as_str()),
            (2, "n: \"two\" is not a number")
        );
        assert!(rows[2].is_err(), "its last digits would be lost");
        let skip = [Column {
            name: "n".into(),
            kind: ColumnType::Skip,
        }];
        assert_eq!(good(read("a.csv", "n\n1\n", &skip)), [json!({})]);
    }

    #[test]
    fn columns_that_clash_are_said() {
        let c = |n: &str| Column {
            name: n.into(),
            kind: ColumnType::Text,
        };
        let rows = read("a.csv", "a,a.b\nx,y\n", &[c("a"), c("a.b")]);
        assert!(rows[0].as_ref().unwrap_err().why.contains("at once"));
    }
}
