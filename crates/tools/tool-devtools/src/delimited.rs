//! Delimited Text (docs/tools/devtools.md, addendum 2026-12-01): pasted
//! rows in - CSV, tab-separated, any one-character delimiter - and the
//! same rows out another way: a table, another delimiter, a Markdown
//! table or JSON. Quoting follows CSV's rule through the `csv` crate; rows
//! of different lengths are read and counted, not refused.

use std::sync::Arc;

use hs_core::Services;
use hs_ui::form;
use hs_ui::table::{ColumnSpec, DataTable, TableState};
use hs_ui::theme::Theme;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::util;

/// The table shows this many rows; the text outputs are whole.
pub const TABLE_ROWS: usize = 5_000;

/// What separates the fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
pub enum Delimiter {
    /// Work it out from the text (input only).
    #[default]
    Detect,
    Comma,
    Tab,
    Semicolon,
    Pipe,
    Space,
    /// The one character typed beside it.
    Custom,
}

impl Delimiter {
    const INPUT: [Delimiter; 7] = [
        Delimiter::Detect,
        Delimiter::Comma,
        Delimiter::Tab,
        Delimiter::Semicolon,
        Delimiter::Pipe,
        Delimiter::Space,
        Delimiter::Custom,
    ];

    fn label_key(self) -> &'static str {
        match self {
            Delimiter::Detect => "dt-delim-detect",
            Delimiter::Comma => "dt-delim-comma",
            Delimiter::Tab => "dt-delim-tab",
            Delimiter::Semicolon => "dt-delim-semicolon",
            Delimiter::Pipe => "dt-delim-pipe",
            Delimiter::Space => "dt-delim-space",
            Delimiter::Custom => "dt-delim-custom",
        }
    }

    /// The byte this choice stands for; `None` for Detect, and for a
    /// custom delimiter that is not exactly one ASCII character.
    pub fn byte(self, custom: &str) -> Option<u8> {
        match self {
            Delimiter::Detect => None,
            Delimiter::Comma => Some(b','),
            Delimiter::Tab => Some(b'\t'),
            Delimiter::Semicolon => Some(b';'),
            Delimiter::Pipe => Some(b'|'),
            Delimiter::Space => Some(b' '),
            Delimiter::Custom => match custom.as_bytes() {
                [b] if b.is_ascii() && *b != b'"' && *b != b'\n' && *b != b'\r' => Some(*b),
                _ => None,
            },
        }
    }

    /// The choice a byte is, for saying which delimiter was detected.
    fn of(byte: u8) -> Delimiter {
        match byte {
            b',' => Delimiter::Comma,
            b'\t' => Delimiter::Tab,
            b';' => Delimiter::Semicolon,
            b'|' => Delimiter::Pipe,
            b' ' => Delimiter::Space,
            _ => Delimiter::Custom,
        }
    }
}

/// What the rows are turned into.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
pub enum Output {
    #[default]
    Table,
    Delimited,
    Markdown,
    Json,
}

/// The rows as read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Parsed {
    /// The first row, when it is a header.
    pub header: Option<Vec<String>>,
    pub rows: Vec<Vec<String>>,
    pub delimiter: u8,
    /// The widest row's number of fields.
    pub columns: usize,
    /// Rows with another number of fields than the first row.
    pub ragged: usize,
}

fn records(text: &str, delimiter: u8, limit: usize) -> Result<Vec<Vec<String>>, String> {
    let mut reader = csv::ReaderBuilder::new()
        .delimiter(delimiter)
        .has_headers(false)
        .flexible(true)
        .from_reader(text.as_bytes());
    let mut rows = Vec::new();
    for record in reader.records().take(limit) {
        let record = record.map_err(|e| e.to_string())?;
        rows.push(record.iter().map(str::to_string).collect());
    }
    Ok(rows)
}

/// The delimiter the text most likely uses: of comma, tab, semicolon and
/// pipe, the one that splits the first rows into the most fields with the
/// same count on every row; failing an even split, the one that splits
/// every row at all. A comma when nothing splits.
pub fn detect(text: &str) -> u8 {
    let mut best = (b',', 0usize, false);
    for candidate in *b",\t;|" {
        let Ok(rows) = records(text, candidate, 50) else {
            continue;
        };
        let Some(first) = rows.first().map(Vec::len) else {
            continue;
        };
        let least = rows.iter().map(Vec::len).min().unwrap_or(0);
        let even = rows.iter().all(|r| r.len() == first);
        let fields = if even { first } else { least };
        if fields < 2 {
            continue;
        }
        // An even split beats a ragged one; then more fields win.
        if (even, fields) > (best.2, best.1) {
            best = (candidate, fields, even);
        }
    }
    best.0
}

/// Read `text` as rows of fields split on `delimiter`.
pub fn parse(text: &str, delimiter: u8, header: bool) -> Result<Parsed, String> {
    let mut rows = records(text, delimiter, usize::MAX)?;
    let width = rows.first().map_or(0, Vec::len);
    let ragged = rows.iter().filter(|r| r.len() != width).count();
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    let header = (header && !rows.is_empty()).then(|| rows.remove(0));
    Ok(Parsed {
        header,
        rows,
        delimiter,
        columns,
        ragged,
    })
}

/// How a column with no name of its own is called: `Column 3`, in the
/// user's language. The page passes its Fluent string; a test a plain one.
pub type ColumnName<'a> = &'a dyn Fn(usize) -> String;

impl Parsed {
    /// A name for every column: the header's, or `column(n)` where it has
    /// none or the rows have no header.
    pub fn names(&self, column: ColumnName) -> Vec<String> {
        (0..self.columns)
            .map(|i| {
                self.header
                    .as_ref()
                    .and_then(|h| h.get(i))
                    .filter(|name| !name.trim().is_empty())
                    .cloned()
                    .unwrap_or_else(|| column(i + 1))
            })
            .collect()
    }
}

/// The rows with another delimiter, a field quoted only where it must be.
pub fn to_delimited(parsed: &Parsed, delimiter: u8) -> Result<String, String> {
    let mut writer = csv::WriterBuilder::new()
        .delimiter(delimiter)
        .flexible(true)
        .from_writer(Vec::new());
    for row in parsed.header.iter().chain(&parsed.rows) {
        writer.write_record(row).map_err(|e| e.to_string())?;
    }
    let bytes = writer.into_inner().map_err(|e| e.to_string())?;
    String::from_utf8(bytes).map_err(|e| e.to_string())
}

/// A field as a Markdown table cell: a backslash and a pipe escaped (the
/// backslash first, or `a\|b` would end its cell after all), a line break
/// written `<br>`.
fn markdown_cell(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('|', "\\|")
        .replace("\r\n", "<br>")
        .replace(['\n', '\r'], "<br>")
}

/// A Markdown table, a field never breaking it.
pub fn to_markdown(parsed: &Parsed, column: ColumnName) -> String {
    if parsed.columns == 0 {
        return String::new();
    }
    let line = |cells: &mut dyn Iterator<Item = String>| {
        let mut out = String::from("|");
        for c in cells {
            out.push(' ');
            out.push_str(&c);
            out.push_str(" |");
        }
        out.push('\n');
        out
    };
    let mut out = line(&mut parsed.names(column).iter().map(|n| markdown_cell(n)));
    out.push_str(&line(&mut (0..parsed.columns).map(|_| "---".to_string())));
    for row in &parsed.rows {
        out.push_str(&line(
            &mut (0..parsed.columns)
                .map(|i| row.get(i).map_or_else(String::new, |f| markdown_cell(f))),
        ));
    }
    out
}

/// JSON: with a header, an array of objects keyed by it, in the columns'
/// order; without one, an array of arrays. Every value is text - a
/// delimited file does not say what is a number.
pub fn to_json(parsed: &Parsed, column: ColumnName) -> String {
    let text = |s: &str| serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into());
    let mut out = String::from("[");
    // Two columns of one name would be one key: the later ones are numbered.
    let mut keys: Vec<String> = Vec::with_capacity(parsed.columns);
    for name in parsed.names(column) {
        let mut key = name.clone();
        let mut n = 2;
        while keys.contains(&key) {
            key = format!("{name}_{n}");
            n += 1;
        }
        keys.push(key);
    }
    for (r, row) in parsed.rows.iter().enumerate() {
        if r > 0 {
            out.push(',');
        }
        if parsed.header.is_some() {
            out.push('{');
            for (i, key) in keys.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&text(key));
                out.push(':');
                out.push_str(&text(row.get(i).map_or("", String::as_str)));
            }
            out.push('}');
        } else {
            out.push('[');
            for (i, field) in row.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&text(field));
            }
            out.push(']');
        }
    }
    out.push(']');
    hs_core::fmt::pretty_json(&out).unwrap_or(out)
}

// ---- UI --------------------------------------------------------------------------

/// What the screen shows of one input and its options, worked out when
/// they change and not per frame.
#[derive(Default)]
struct View {
    key: u64,
    result: Option<Result<Shown, String>>,
    table: TableState,
}

struct Shown {
    parsed: Parsed,
    /// The table's columns and its rows, each padded to the columns.
    columns: Vec<ColumnSpec>,
    rows: Vec<Vec<String>>,
    /// The text output, for the three that are text.
    text: String,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct State {
    pub input: String,
    pub delimiter: Delimiter,
    pub custom: String,
    pub header: bool,
    pub output: Output,
    pub out_delimiter: Delimiter,
    pub out_custom: String,
    #[serde(skip)]
    view: Arc<Mutex<View>>,
}

impl Default for State {
    fn default() -> Self {
        State {
            input: String::new(),
            delimiter: Delimiter::Detect,
            custom: String::new(),
            header: true,
            output: Output::Table,
            out_delimiter: Delimiter::Tab,
            out_custom: String::new(),
            view: Arc::default(),
        }
    }
}

/// Everything the output depends on, and the output itself. An error
/// that starts `dt-` is the key of one of this page's own messages.
fn compute(
    input: &str,
    delimiter: Delimiter,
    custom: &str,
    header: bool,
    output: Output,
    out_byte: Option<u8>,
    column: ColumnName,
) -> Result<Shown, String> {
    let byte = match delimiter {
        Delimiter::Detect => detect(input),
        other => other.byte(custom).ok_or("dt-delim-custom-bad")?,
    };
    let parsed = parse(input, byte, header)?;
    let text = match output {
        Output::Table => String::new(),
        Output::Delimited => to_delimited(&parsed, out_byte.ok_or("dt-delim-custom-bad")?)?,
        Output::Markdown => to_markdown(&parsed, column),
        Output::Json => to_json(&parsed, column),
    };
    let (columns, rows) = if output == Output::Table {
        (
            parsed
                .names(column)
                .into_iter()
                .map(|name| ColumnSpec::new(name, 160.0))
                .collect(),
            parsed
                .rows
                .iter()
                .take(TABLE_ROWS)
                .map(|row| {
                    (0..parsed.columns)
                        .map(|i| row.get(i).cloned().unwrap_or_default())
                        .collect()
                })
                .collect(),
        )
    } else {
        (Vec::new(), Vec::new())
    };
    Ok(Shown {
        parsed,
        columns,
        rows,
        text,
    })
}

fn delimiter_picker(
    ui: &mut egui::Ui,
    s: &Services,
    id: &str,
    choices: &[Delimiter],
    value: &mut Delimiter,
    custom: &mut String,
) {
    form::centred_row_wrapped(ui, |ui| {
        egui::ComboBox::from_id_salt(id)
            .selected_text(s.t(value.label_key()))
            .show_ui(ui, |ui| {
                for choice in choices {
                    form::selectable_value(ui, value, *choice, s.t(choice.label_key()));
                }
            });
        if *value == Delimiter::Custom {
            ui.add(
                form::line_edit(custom)
                    .hint_text(s.t("dt-delim-custom-hint"))
                    .desired_width(120.0),
            );
        }
    });
}

/// What the rows were split on, for the status line: the delimiter's
/// name, or the character itself when it has none.
fn delimiter_name(s: &Services, byte: u8) -> String {
    match Delimiter::of(byte) {
        Delimiter::Custom => format!("\"{}\"", byte as char),
        named => s.t(named.label_key()),
    }
}

pub fn ui(st: &mut State, ui: &mut egui::Ui, s: &Services, theme: &Theme) {
    util::page_title(ui, s, theme, "dt-delimited", Some("dt-delimited-sub"));
    // The input and the options are a form: as wide as the other pages'
    // cards. Only the table below takes the pane's width.
    ui.scope(|ui| {
        ui.set_width(ui.available_width().min(form::CARD_MAX_WIDTH));
        form::section(ui, theme, &s.t("dt-input"), |ui| {
            util::input(ui, s, theme, &mut st.input, &s.t("dt-delim-input-hint"), 8);
        });
        ui.add_space(8.0);
        form::section(ui, theme, &s.t("dt-gen-options"), |ui| {
            form::field_grid(ui, "dt-delim-grid", |ui| {
                form::label(ui, &s.t("dt-delim-input"));
                delimiter_picker(
                    ui,
                    s,
                    "dt-delim-in",
                    &Delimiter::INPUT,
                    &mut st.delimiter,
                    &mut st.custom,
                );
                ui.end_row();
                form::label(ui, &s.t("dt-delim-rows"));
                ui.checkbox(&mut st.header, s.t("dt-delim-header"));
                ui.end_row();
                form::label(ui, &s.t("dt-delim-output"));
                form::centred_row_wrapped(ui, |ui| {
                    for (output, key) in [
                        (Output::Table, "dt-delim-out-table"),
                        (Output::Delimited, "dt-delim-out-delimited"),
                        (Output::Markdown, "dt-delim-out-markdown"),
                        (Output::Json, "dt-delim-out-json"),
                    ] {
                        form::selectable_value(ui, &mut st.output, output, s.t(key));
                    }
                });
                ui.end_row();
                if st.output == Output::Delimited {
                    form::label(ui, &s.t("dt-delim-out-delimiter"));
                    // Detect is a way to read, not a delimiter to write.
                    delimiter_picker(
                        ui,
                        s,
                        "dt-delim-out",
                        &Delimiter::INPUT[1..],
                        &mut st.out_delimiter,
                        &mut st.out_custom,
                    );
                    ui.end_row();
                }
            });
        });
    });
    ui.add_space(8.0);
    let input = s.expand(&st.input).unwrap_or_else(|_| st.input.clone());
    // A wide table gets the pane; a text output is a card as wide as the
    // two above it.
    let avail = ui.available_width();
    let width = if st.output == Output::Table {
        avail
    } else {
        avail.min(form::CARD_MAX_WIDTH)
    };
    ui.scope(|ui| {
        ui.set_width(width);
        result(st, ui, s, theme, &input);
    });
}

/// The Output card: the status line, then the table or the text.
fn result(st: &mut State, ui: &mut egui::Ui, s: &Services, theme: &Theme, input: &str) {
    form::section_max(ui, theme, &s.t("dt-output"), f32::INFINITY, |ui| {
        if input.trim().is_empty() {
            form::hint(ui, theme, &s.t("dt-delim-empty"));
            return;
        }
        if util::too_large(ui, s, theme, input) {
            return;
        }
        let out_byte = st.out_delimiter.byte(&st.out_custom);
        let key = {
            use std::hash::{Hash, Hasher};
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            (
                input,
                st.delimiter,
                &st.custom,
                st.header,
                st.output,
                out_byte,
            )
                .hash(&mut hasher);
            hasher.finish()
        };
        let view = st.view.clone();
        let mut view = view.lock();
        if view.key != key || view.result.is_none() {
            let column = |n: usize| s.i18n.t_args("dt-delim-column", &[("n", &n.to_string())]);
            view.key = key;
            view.result = Some(compute(
                input,
                st.delimiter,
                &st.custom,
                st.header,
                st.output,
                out_byte,
                &column,
            ));
            view.table = TableState::default();
        }
        let View { result, table, .. } = &mut *view;
        match result {
            Some(Err(e)) => {
                let text = if e.starts_with("dt-") {
                    s.t(e)
                } else {
                    hs_core::fmt::sentence(e)
                };
                util::error(ui, theme, &text);
            }
            Some(Ok(shown)) => {
                let p = &shown.parsed;
                let mut status = s.i18n.t_args(
                    "dt-delim-status",
                    &[
                        ("rows", &p.rows.len().to_string()),
                        ("columns", &p.columns.to_string()),
                        ("delimiter", &delimiter_name(s, p.delimiter)),
                    ],
                );
                if p.ragged > 0 {
                    status.push(' ');
                    status.push_str(
                        &s.i18n
                            .t_args("dt-delim-ragged", &[("n", &p.ragged.to_string())]),
                    );
                }
                if st.output == Output::Table && p.rows.len() > TABLE_ROWS {
                    status.push(' ');
                    status.push_str(
                        &s.i18n
                            .t_args("dt-delim-capped", &[("n", &TABLE_ROWS.to_string())]),
                    );
                }
                form::hint(ui, theme, &status);
                ui.add_space(form::ROW_GAP);
                if st.output == Output::Table {
                    let data = DataTable {
                        theme,
                        columns: &shown.columns,
                        rows: &shown.rows,
                        row_height: hs_ui::table::row_height(),
                        show_filter: false,
                        copy_row_label: &s.t("table-copy-row"),
                        built_in_menu: true,
                        row_icons: None,
                        empty_hint: Some(&s.t("dt-delim-no-rows")),
                    };
                    // As tall as its rows, up to a screenful: three
                    // rows do not sit in an empty well.
                    let height = (hs_ui::table::header_height()
                        + shown.rows.len().max(1) as f32 * hs_ui::table::row_height()
                        + 16.0)
                        .clamp(120.0, 360.0);
                    form::well(ui, theme, Some(height), |ui| {
                        ui.push_id("dt-delim-table", |ui| data.show(ui, table));
                    });
                } else {
                    // JSON and Markdown are their formats' own names; the
                    // third output is named in the user's language.
                    let label = match st.output {
                        Output::Json => "JSON".to_string(),
                        Output::Markdown => "Markdown".to_string(),
                        _ => s.t("dt-delim-out-delimited"),
                    };
                    util::output(ui, s, theme, &label, &shown.text, 14);
                }
            }
            None => {}
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn col(n: usize) -> String {
        format!("Column {n}")
    }

    #[test]
    fn each_candidate_delimiter_is_detected() {
        assert_eq!(detect("a,b,c\n1,2,3\n"), b',');
        assert_eq!(detect("a\tb\tc\n1\t2\t3\n"), b'\t');
        assert_eq!(detect("a;b;c\n1;2;3\n"), b';');
        assert_eq!(detect("a|b|c\n1|2|3\n"), b'|');
        // A semicolon file whose values hold commas: the even split wins.
        assert_eq!(detect("name;price\nTea, green;1,50\nCoffee;2,00\n"), b';');
        // Commas inside quotes are not delimiters.
        assert_eq!(detect("\"a, b\"\t2\n\"c, d\"\t4\n"), b'\t');
        // Nothing splits: a comma, CSV's own.
        assert_eq!(detect("one\ntwo\n"), b',');
        assert_eq!(detect(""), b',');
    }

    #[test]
    fn quoted_fields_keep_their_delimiters_quotes_and_line_breaks() {
        let p = parse(
            "id,note\n1,\"a, b\"\n2,\"say \"\"hi\"\"\"\n3,\"two\nlines\"\n",
            b',',
            true,
        )
        .expect("parses");
        assert_eq!(p.header, Some(vec!["id".to_string(), "note".to_string()]));
        let notes: Vec<&str> = p.rows.iter().map(|r| r[1].as_str()).collect();
        assert_eq!(notes, ["a, b", "say \"hi\"", "two\nlines"]);
        assert_eq!((p.columns, p.ragged), (2, 0));
    }

    #[test]
    fn rows_of_another_length_are_read_and_counted() {
        let p = parse("a,b,c\n1,2\n1,2,3,4\n1,2,3\n", b',', true).expect("parses");
        assert_eq!(p.rows.len(), 3);
        assert_eq!((p.columns, p.ragged), (4, 2));
        assert_eq!(p.names(&col), ["a", "b", "c", "Column 4"]);
        // Without a header every column is numbered.
        let p = parse("1,2\n3,4\n", b',', false).expect("parses");
        assert_eq!(p.header, None);
        assert_eq!(p.names(&col), ["Column 1", "Column 2"]);
        assert_eq!(p.rows.len(), 2);
    }

    #[test]
    fn another_delimiter_quotes_only_what_it_must() {
        let p = parse("name,note\nTea,\"a, b\"\nPipe,a|b\n", b',', true).expect("parses");
        // To tabs: the comma needs no quotes any more.
        assert_eq!(
            to_delimited(&p, b'\t').expect("writes"),
            "name\tnote\nTea\ta, b\nPipe\ta|b\n"
        );
        // To pipes: the field that holds one is quoted.
        assert_eq!(
            to_delimited(&p, b'|').expect("writes"),
            "name|note\nTea|a, b\nPipe|\"a|b\"\n"
        );
    }

    #[test]
    fn a_markdown_table_escapes_what_would_break_it() {
        let p = parse(
            "name,note\nTea,a|b\nMint,\"two\nlines\"\nShort\n",
            b',',
            true,
        )
        .expect("parses");
        assert_eq!(
            to_markdown(&p, &col),
            "| name | note |\n| --- | --- |\n| Tea | a\\|b |\n| Mint | two<br>lines |\n| Short |  |\n"
        );
        // A backslash before a pipe would un-escape it: both are escaped.
        assert_eq!(markdown_cell("a\\|b\rc"), "a\\\\\\|b<br>c");
        assert_eq!(to_markdown(&Parsed::default(), &col), "");
    }

    #[test]
    fn json_is_objects_with_a_header_and_arrays_without() {
        let p = parse(
            "id,name,name\n1,Tea,green\n2,\"Mint \"\"x\"\"\"\n",
            b',',
            true,
        )
        .expect("parses");
        let json: serde_json::Value = serde_json::from_str(&to_json(&p, &col)).expect("valid JSON");
        assert_eq!(
            json,
            serde_json::json!([
                {"id": "1", "name": "Tea", "name_2": "green"},
                {"id": "2", "name": "Mint \"x\"", "name_2": ""},
            ])
        );
        // The keys keep the columns' order in the text.
        let text = to_json(&p, &col);
        assert!(text.find("\"id\"") < text.find("\"name\""), "{text}");
        let p = parse("1,2\n3,4\n", b',', false).expect("parses");
        assert_eq!(
            to_json(&p, &col),
            "[\n  [\n    \"1\",\n    \"2\"\n  ],\n  [\n    \"3\",\n    \"4\"\n  ]\n]"
        );
    }

    #[test]
    fn a_custom_delimiter_is_one_ascii_character() {
        assert_eq!(Delimiter::Custom.byte("~"), Some(b'~'));
        assert_eq!(Delimiter::Custom.byte(""), None);
        assert_eq!(Delimiter::Custom.byte("ab"), None);
        assert_eq!(Delimiter::Custom.byte("é"), None);
        assert_eq!(Delimiter::Custom.byte("\""), None);
        assert_eq!(Delimiter::Detect.byte("x"), None);
        assert_eq!(Delimiter::Tab.byte(""), Some(b'\t'));
    }

    #[test]
    fn the_table_is_padded_and_capped_and_the_text_is_whole() {
        let mut text = String::from("a,b\n");
        for i in 0..TABLE_ROWS + 10 {
            text.push_str(&format!("{i}\n"));
        }
        let shown = compute(
            &text,
            Delimiter::Detect,
            "",
            true,
            Output::Table,
            None,
            &col,
        )
        .expect("ok");
        assert_eq!(shown.rows.len(), TABLE_ROWS);
        assert!(shown.rows.iter().all(|r| r.len() == 2));
        assert_eq!(shown.parsed.rows.len(), TABLE_ROWS + 10);
        let md = compute(
            &text,
            Delimiter::Comma,
            "",
            true,
            Output::Markdown,
            None,
            &col,
        )
        .expect("ok");
        assert_eq!(md.text.lines().count(), TABLE_ROWS + 12);
        // A custom delimiter that is not one character is said.
        let e = compute(
            "a~b",
            Delimiter::Custom,
            "",
            true,
            Output::Table,
            None,
            &col,
        )
        .err()
        .expect("an error");
        assert_eq!(e, "dt-delim-custom-bad");
    }
}
