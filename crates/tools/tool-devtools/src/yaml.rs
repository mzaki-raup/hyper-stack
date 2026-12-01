//! YAML: check a document for the mistakes that break a deployment,
//! convert between YAML and Java `.properties` both ways (the
//! `application.yml` ↔ `application.properties` round trip), and convert
//! between YAML and JSON both ways.
//!
//! The check and the `.properties` converters use this file's own reader:
//! a configuration file needs only a well-defined subset, and a reader
//! that knows its subset can say what it does not understand instead of
//! guessing. The JSON converters read all of YAML, through `serde_norway`
//! (`yaml_to_json`, `json_to_yaml`). What the reader here understands: comments,
//! `key: value`, nested blocks by indentation, sequences (`- item`,
//! including `- key: value` maps), quoted and plain scalars, block
//! scalars (`|` and `>`), simple flow sequences (`[a, b]`) and the `---`
//! document marker. Anything outside that (anchors, aliases, tags, flow
//! maps, several documents) is reported rather than guessed at, so the
//! converter never invents a value.

use hs_core::Services;
use hs_ui::form;
use hs_ui::theme::Theme;
use serde::{Deserialize, Serialize};

use crate::util;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Mode {
    /// Report what is wrong with the YAML, or that it is sound.
    #[default]
    Check,
    YamlToProperties,
    PropertiesToYaml,
    YamlToJson,
    JsonToYaml,
}

impl Mode {
    /// The modes that use this file's own reader, with its subset.
    fn own_reader(self) -> bool {
        matches!(
            self,
            Mode::Check | Mode::YamlToProperties | Mode::PropertiesToYaml
        )
    }
}

/// How the JSON of YAML to JSON is laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum JsonIndent {
    #[default]
    Two,
    Four,
    Tab,
    Minified,
}

impl JsonIndent {
    fn step(self) -> Option<&'static str> {
        match self {
            JsonIndent::Two => Some("  "),
            JsonIndent::Four => Some("    "),
            JsonIndent::Tab => Some("\t"),
            JsonIndent::Minified => None,
        }
    }
}

#[derive(Default, Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct State {
    pub mode: Mode,
    /// The text being checked. Each tab keeps its own buffer: they are three
    /// different jobs, and one shared buffer meant typing YAML to check it
    /// also replaced whatever was waiting in the two converters.
    pub input: String,
    /// The YAML of the YAML to properties tab.
    pub yaml_input: String,
    /// The properties of the properties to YAML tab.
    pub props_input: String,
    /// The YAML of the YAML to JSON tab, and the JSON of the JSON to YAML one.
    pub yaml_json_input: String,
    pub json_input: String,
    pub json_indent: JsonIndent,
    #[serde(skip)]
    json_cache: std::sync::Arc<parking_lot::Mutex<Converted>>,
}

impl State {
    /// The buffer the tab on screen edits.
    fn buffer(&mut self) -> &mut String {
        match self.mode {
            Mode::Check => &mut self.input,
            Mode::YamlToProperties => &mut self.yaml_input,
            Mode::PropertiesToYaml => &mut self.props_input,
            Mode::YamlToJson => &mut self.yaml_json_input,
            Mode::JsonToYaml => &mut self.json_input,
        }
    }

    /// What the tab on screen holds.
    fn text(&self) -> &str {
        match self.mode {
            Mode::Check => &self.input,
            Mode::YamlToProperties => &self.yaml_input,
            Mode::PropertiesToYaml => &self.props_input,
            Mode::YamlToJson => &self.yaml_json_input,
            Mode::JsonToYaml => &self.json_input,
        }
    }

    /// Put text sent from another tool into the tab on screen.
    pub fn set_text(&mut self, text: String) {
        *self.buffer() = text;
    }
}

/// A parsed document. Maps keep the order they were written in.
#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    Scalar(String),
    Map(Vec<(String, Node)>),
    Seq(Vec<Node>),
}

/// Something wrong (or merely unsupported) at a 1-based line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub line: usize,
    pub message: String,
}

impl Problem {
    fn new(line: usize, message: impl Into<String>) -> Self {
        Self {
            line,
            message: message.into(),
        }
    }
}

struct Src {
    /// (1-based line number, indent, content without the indent)
    lines: Vec<(usize, usize, String)>,
    problems: Vec<Problem>,
}

/// Strip comments and blank lines, measure indentation, flag tabs.
fn scan(text: &str) -> Src {
    let mut lines = Vec::new();
    let mut problems = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        let n = i + 1;
        let indent_str: String = raw
            .chars()
            .take_while(|c| *c == ' ' || *c == '\t')
            .collect();
        if indent_str.contains('\t') {
            problems.push(Problem::new(
                n,
                "tab used to indent: YAML forbids tabs, use spaces",
            ));
        }
        let body = raw[indent_str.len()..].trim_end();
        if body.is_empty() || body.starts_with('#') {
            continue;
        }
        if body == "---" || body == "..." {
            continue;
        }
        lines.push((n, indent_str.chars().count(), body.to_string()));
    }
    Src { lines, problems }
}

/// Split `key: value` outside quotes. `None` when there is no colon that
/// ends a key.
fn split_key(body: &str) -> Option<(String, String)> {
    let chars: Vec<char> = body.chars().collect();
    let mut quote: Option<char> = None;
    for (i, &c) in chars.iter().enumerate() {
        match quote {
            Some(q) => {
                if c == q {
                    quote = None;
                }
            }
            None => {
                if c == '\'' || c == '"' {
                    quote = Some(c);
                } else if c == '#' && i > 0 && chars[i - 1] == ' ' {
                    // A trailing comment ends the line.
                    break;
                } else if c == ':' {
                    let after = chars.get(i + 1);
                    if after.is_none() || after == Some(&' ') {
                        let key: String = chars[..i].iter().collect();
                        let value: String = chars[i + 1..].iter().collect();
                        return Some((key.trim().to_string(), value.trim().to_string()));
                    }
                }
            }
        }
    }
    None
}

/// Strip a trailing ` # comment` from a plain scalar.
fn strip_comment(value: &str) -> &str {
    let bytes: Vec<char> = value.chars().collect();
    let mut quote: Option<char> = None;
    for (i, &c) in bytes.iter().enumerate() {
        match quote {
            Some(q) => {
                if c == q {
                    quote = None;
                }
            }
            None => {
                if c == '\'' || c == '"' {
                    quote = Some(c);
                } else if c == '#' && (i == 0 || bytes[i - 1] == ' ') {
                    return value[..value
                        .char_indices()
                        .nth(i)
                        .map(|(b, _)| b)
                        .unwrap_or(value.len())]
                        .trim_end();
                }
            }
        }
    }
    value
}

/// Unquote a scalar and report an unterminated quote.
fn scalar(value: &str, line: usize, problems: &mut Vec<Problem>) -> String {
    let v = strip_comment(value).trim();
    if v.len() >= 2 {
        let first = v.chars().next().unwrap();
        let last = v.chars().last().unwrap();
        if (first == '"' || first == '\'') && last == first {
            let inner: String = v[first.len_utf8()..v.len() - last.len_utf8()].to_string();
            return if first == '"' {
                inner
                    .replace("\\n", "\n")
                    .replace("\\t", "\t")
                    .replace("\\\"", "\"")
                    .replace("\\\\", "\\")
            } else {
                inner.replace("''", "'")
            };
        }
    }
    if (v.starts_with('"') || v.starts_with('\'')) && v.chars().count() > 1 {
        problems.push(Problem::new(line, "quote is never closed"));
    }
    if v.starts_with('&') || v.starts_with('*') || v.starts_with("!!") {
        problems.push(Problem::new(
            line,
            "anchors, aliases and tags are not supported; the value is kept as text",
        ));
    }
    if v.starts_with('{') {
        problems.push(Problem::new(
            line,
            "a flow map ({…}) is not supported; write it as an indented block",
        ));
    }
    v.to_string()
}

/// `[a, b, c]` to its items; `None` when it is not a flow sequence.
fn flow_seq(value: &str, line: usize, problems: &mut Vec<Problem>) -> Option<Vec<Node>> {
    let v = strip_comment(value).trim();
    let inner = v.strip_prefix('[')?.strip_suffix(']')?;
    if inner.trim().is_empty() {
        return Some(Vec::new());
    }
    Some(
        inner
            .split(',')
            .map(|item| Node::Scalar(scalar(item, line, problems)))
            .collect(),
    )
}

/// Parse the block at `indent` starting at `i`, leaving `i` on the first
/// line that belongs to an outer block.
fn parse_block(src: &mut Src, i: &mut usize, indent: usize) -> Node {
    let is_seq = src
        .lines
        .get(*i)
        .is_some_and(|(_, ind, body)| *ind == indent && (body == "-" || body.starts_with("- ")));
    if is_seq {
        let mut items = Vec::new();
        while let Some((n, ind, body)) = src.lines.get(*i).cloned() {
            if ind < indent {
                break;
            }
            if ind > indent || !(body == "-" || body.starts_with("- ")) {
                src.problems
                    .push(Problem::new(n, "this line is indented past its list item"));
                *i += 1;
                continue;
            }
            let rest = body[1..].trim_start().to_string();
            let rest_col = indent + (body.chars().count() - rest.chars().count());
            *i += 1;
            if rest.is_empty() {
                let child_indent = src.lines.get(*i).map(|(_, ind, _)| *ind).unwrap_or(0);
                if child_indent > indent {
                    items.push(parse_block(src, i, child_indent));
                } else {
                    items.push(Node::Scalar(String::new()));
                }
            } else if let Some((key, value)) = split_key(&rest) {
                // `- key: value` starts a map whose keys line up with `key`.
                let mut entries = Vec::new();
                finish_entry(src, i, rest_col, n, key, value, &mut entries);
                while let Some((_, ind, body)) = src.lines.get(*i).cloned() {
                    if ind != rest_col || body.starts_with("- ") {
                        break;
                    }
                    let (n2, _, body2) = src.lines[*i].clone();
                    let Some((k2, v2)) = split_key(&body2) else {
                        break;
                    };
                    *i += 1;
                    finish_entry(src, i, rest_col, n2, k2, v2, &mut entries);
                }
                items.push(Node::Map(entries));
            } else if let Some(seq) = flow_seq(&rest, n, &mut src.problems) {
                items.push(Node::Seq(seq));
            } else {
                items.push(Node::Scalar(scalar(&rest, n, &mut src.problems)));
            }
        }
        return Node::Seq(items);
    }
    let mut entries: Vec<(String, Node)> = Vec::new();
    while let Some((n, ind, body)) = src.lines.get(*i).cloned() {
        if ind < indent {
            break;
        }
        if ind > indent {
            src.problems.push(Problem::new(
                n,
                "this line is indented more than the one above it opens for",
            ));
            *i += 1;
            continue;
        }
        if body.starts_with("- ") || body == "-" {
            break;
        }
        let Some((key, value)) = split_key(&body) else {
            src.problems.push(Problem::new(
                n,
                format!("expected \"key: value\", found \"{body}\""),
            ));
            *i += 1;
            continue;
        };
        if key.is_empty() {
            src.problems.push(Problem::new(n, "the key is empty"));
        }
        if entries.iter().any(|(k, _)| *k == key) {
            src.problems.push(Problem::new(
                n,
                format!("\"{key}\" is set twice in the same block; the last one wins"),
            ));
        }
        *i += 1;
        finish_entry(src, i, indent, n, key, value, &mut entries);
    }
    Node::Map(entries)
}

/// The value of one `key: value`, which may open a nested block or a
/// block scalar.
fn finish_entry(
    src: &mut Src,
    i: &mut usize,
    indent: usize,
    line: usize,
    key: String,
    value: String,
    entries: &mut Vec<(String, Node)>,
) {
    let trimmed = strip_comment(&value).trim().to_string();
    if trimmed == "|" || trimmed == ">" || trimmed.starts_with("|-") || trimmed.starts_with(">-") {
        let fold = trimmed.starts_with('>');
        let mut text = String::new();
        while let Some((_, ind, body)) = src.lines.get(*i).cloned() {
            if ind <= indent {
                break;
            }
            if !text.is_empty() {
                text.push(if fold { ' ' } else { '\n' });
            }
            text.push_str(&body);
            *i += 1;
        }
        entries.push((key, Node::Scalar(text)));
        return;
    }
    if trimmed.is_empty() {
        let child_indent = src.lines.get(*i).map(|(_, ind, _)| *ind).unwrap_or(0);
        if child_indent > indent {
            let node = parse_block(src, i, child_indent);
            entries.push((key, node));
        } else {
            // `key:` with nothing under it is an empty value.
            entries.push((key, Node::Scalar(String::new())));
        }
        return;
    }
    if let Some(seq) = flow_seq(&trimmed, line, &mut src.problems) {
        entries.push((key, Node::Seq(seq)));
        return;
    }
    entries.push((key, Node::Scalar(scalar(&trimmed, line, &mut src.problems))));
}

/// Parse YAML (the supported subset) and report what is wrong with it.
pub fn parse_yaml(text: &str) -> (Node, Vec<Problem>) {
    let mut src = scan(text);
    if src.lines.is_empty() {
        return (Node::Map(Vec::new()), src.problems);
    }
    let base = src.lines[0].1;
    if base != 0 {
        src.problems.push(Problem::new(
            src.lines[0].0,
            "the document starts indented; the top level must begin at column 1",
        ));
    }
    let mut i = 0;
    let node = parse_block(&mut src, &mut i, base);
    if i < src.lines.len() {
        let (n, _, _) = src.lines[i];
        src.problems
            .push(Problem::new(n, "this line does not belong to any block"));
    }
    (node, src.problems)
}

// ---- properties ----------------------------------------------------------------

fn escape_property_value(v: &str) -> String {
    v.replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace('\t', "\\t")
}

fn escape_property_key(k: &str) -> String {
    k.replace('\\', "\\\\")
        .replace(' ', "\\ ")
        .replace('=', "\\=")
        .replace(':', "\\:")
}

fn flatten(node: &Node, prefix: &str, out: &mut Vec<(String, String)>) {
    match node {
        Node::Scalar(v) => out.push((prefix.to_string(), v.clone())),
        Node::Map(entries) => {
            for (k, v) in entries {
                let key = if prefix.is_empty() {
                    k.clone()
                } else {
                    format!("{prefix}.{k}")
                };
                flatten(v, &key, out);
            }
        }
        Node::Seq(items) => {
            if items.is_empty() {
                out.push((prefix.to_string(), String::new()));
            }
            for (n, item) in items.iter().enumerate() {
                flatten(item, &format!("{prefix}[{n}]"), out);
            }
        }
    }
}

/// YAML to `.properties` text.
pub fn to_properties(node: &Node) -> String {
    let mut rows = Vec::new();
    flatten(node, "", &mut rows);
    rows.into_iter()
        .map(|(k, v)| {
            format!(
                "{}={}\n",
                escape_property_key(&k),
                escape_property_value(&v)
            )
        })
        .collect()
}

/// Split a properties line into key and value, honouring `=`, `:` and
/// escaped separators.
fn split_property(line: &str) -> Option<(String, String)> {
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    let mut key = String::new();
    while i < chars.len() {
        let c = chars[i];
        if c == '\\' && i + 1 < chars.len() {
            key.push(chars[i + 1]);
            i += 2;
            continue;
        }
        if c == '=' || c == ':' {
            let value: String = chars[i + 1..].iter().collect();
            return Some((key.trim().to_string(), value.trim().to_string()));
        }
        if c == ' ' && key.trim_end().len() == key.len() && !key.is_empty() {
            // `key value` is also a pair.
            let rest: String = chars[i + 1..].iter().collect();
            let rest = rest.trim_start();
            if !rest.starts_with('=') && !rest.starts_with(':') {
                return Some((key.trim().to_string(), rest.to_string()));
            }
        }
        key.push(c);
        i += 1;
    }
    None
}

fn unescape_property_value(v: &str) -> String {
    let chars: Vec<char> = v.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '\\' && i + 1 < chars.len() {
            match chars[i + 1] {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                'r' => out.push('\r'),
                'u' if i + 5 < chars.len() => {
                    let hex: String = chars[i + 2..i + 6].iter().collect();
                    if let Ok(v) = u32::from_str_radix(&hex, 16)
                        && let Some(c) = char::from_u32(v)
                    {
                        out.push(c);
                        i += 6;
                        continue;
                    }
                    out.push('u');
                }
                other => out.push(other),
            }
            i += 2;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// One key's path: `a.b[0].c` to `["a", "b", "[0]", "c"]`.
fn key_path(key: &str) -> Vec<String> {
    let mut parts = Vec::new();
    for segment in key.split('.') {
        let mut rest = segment;
        while let Some(open) = rest.find('[') {
            if open > 0 {
                parts.push(rest[..open].to_string());
            }
            match rest[open..].find(']') {
                Some(close) => {
                    parts.push(rest[open..open + close + 1].to_string());
                    rest = &rest[open + close + 1..];
                }
                None => break,
            }
        }
        if !rest.is_empty() {
            parts.push(rest.to_string());
        }
    }
    parts
}

fn insert(node: &mut Node, path: &[String], value: String) {
    let Some((head, tail)) = path.split_first() else {
        *node = Node::Scalar(value);
        return;
    };
    if let Some(index) = head
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .and_then(|s| s.parse::<usize>().ok())
    {
        if !matches!(node, Node::Seq(_)) {
            *node = Node::Seq(Vec::new());
        }
        let Node::Seq(items) = node else { return };
        while items.len() <= index {
            items.push(Node::Scalar(String::new()));
        }
        insert(&mut items[index], tail, value);
        return;
    }
    if !matches!(node, Node::Map(_)) {
        *node = Node::Map(Vec::new());
    }
    let Node::Map(entries) = node else { return };
    if let Some(slot) = entries.iter_mut().find(|(k, _)| k == head) {
        insert(&mut slot.1, tail, value);
    } else {
        let mut child = Node::Scalar(String::new());
        insert(&mut child, tail, value);
        entries.push((head.clone(), child));
    }
}

/// `.properties` text to a tree, with its own problems (a line that is
/// not a pair).
pub fn parse_properties(text: &str) -> (Node, Vec<Problem>) {
    let mut root = Node::Map(Vec::new());
    let mut problems = Vec::new();
    let mut joined: Vec<(usize, String)> = Vec::new();
    let mut pending: Option<(usize, String)> = None;
    for (i, raw) in text.lines().enumerate() {
        let n = i + 1;
        let line = raw.trim_start();
        if let Some((start, mut acc)) = pending.take() {
            acc.push_str(line.trim_end_matches('\\'));
            if line.ends_with('\\') {
                pending = Some((start, acc));
            } else {
                joined.push((start, acc));
            }
            continue;
        }
        if line.is_empty() || line.starts_with('#') || line.starts_with('!') {
            continue;
        }
        if line.ends_with('\\') {
            pending = Some((n, line.trim_end_matches('\\').to_string()));
            continue;
        }
        joined.push((n, line.to_string()));
    }
    if let Some((n, acc)) = pending {
        joined.push((n, acc));
    }
    for (n, line) in joined {
        // Java's Properties.load accepts `key=v`, `key:v`, `key v` and a
        // bare `key` (empty value) alike; only a missing key is wrong.
        let (key, value) = split_property(&line).unwrap_or((line.clone(), String::new()));
        if key.is_empty() {
            problems.push(Problem::new(
                n,
                format!("no key before the separator in \"{line}\""),
            ));
            continue;
        }
        insert(&mut root, &key_path(&key), unescape_property_value(&value));
    }
    (root, problems)
}

// ---- emitting YAML ---------------------------------------------------------------

fn needs_quotes(v: &str) -> bool {
    if v.is_empty() {
        return false;
    }
    let first = v.chars().next().unwrap();
    v.trim() != v
        || v.contains(": ")
        || v.ends_with(':')
        || v.contains('#')
        || v.contains('\n')
        || matches!(
            first,
            '-' | '?'
                | ':'
                | ','
                | '['
                | ']'
                | '{'
                | '}'
                | '&'
                | '*'
                | '!'
                | '|'
                | '>'
                | '%'
                | '@'
                | '`'
                | '"'
                | '\''
        )
}

fn emit(node: &Node, indent: usize, out: &mut String) {
    let pad = "  ".repeat(indent);
    match node {
        Node::Scalar(v) => {
            out.push_str(&format!("{pad}{}\n", quote_if_needed(v)));
        }
        Node::Map(entries) => {
            for (k, v) in entries {
                match v {
                    Node::Scalar(s) => {
                        if s.contains('\n') {
                            out.push_str(&format!("{pad}{k}: |\n"));
                            for line in s.split('\n') {
                                out.push_str(&format!("{pad}  {line}\n"));
                            }
                        } else {
                            out.push_str(&format!("{pad}{k}: {}\n", quote_if_needed(s)));
                        }
                    }
                    Node::Map(inner) if inner.is_empty() => {
                        out.push_str(&format!("{pad}{k}: {{}}\n"));
                    }
                    Node::Seq(items) if items.is_empty() => {
                        out.push_str(&format!("{pad}{k}: []\n"));
                    }
                    _ => {
                        out.push_str(&format!("{pad}{k}:\n"));
                        emit(v, indent + 1, out);
                    }
                }
            }
        }
        Node::Seq(items) => {
            for item in items {
                match item {
                    Node::Scalar(s) => out.push_str(&format!("{pad}- {}\n", quote_if_needed(s))),
                    Node::Map(entries) => {
                        let mut first = true;
                        for (k, v) in entries {
                            let lead = if first { "- " } else { "  " };
                            first = false;
                            match v {
                                Node::Scalar(s) => out
                                    .push_str(&format!("{pad}{lead}{k}: {}\n", quote_if_needed(s))),
                                _ => {
                                    out.push_str(&format!("{pad}{lead}{k}:\n"));
                                    emit(v, indent + 2, out);
                                }
                            }
                        }
                    }
                    Node::Seq(_) => {
                        out.push_str(&format!("{pad}-\n"));
                        emit(item, indent + 1, out);
                    }
                }
            }
        }
    }
}

fn quote_if_needed(v: &str) -> String {
    if needs_quotes(v) {
        format!("\"{}\"", v.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        v.to_string()
    }
}

/// A tree back to YAML text.
pub fn to_yaml(node: &Node) -> String {
    let mut out = String::new();
    emit(node, 0, &mut out);
    out
}

// ---- YAML and JSON ---------------------------------------------------------------

/// Whether a value holds a number JSON cannot write: infinity or not-a-number.
fn has_no_json_number(value: &serde_norway::Value) -> bool {
    use serde_norway::Value;
    match value {
        Value::Number(n) => n.as_f64().is_some_and(|f| !f.is_finite()),
        Value::Sequence(items) => items.iter().any(has_no_json_number),
        Value::Mapping(map) => map
            .iter()
            .any(|(k, v)| has_no_json_number(k) || has_no_json_number(v)),
        Value::Tagged(tagged) => has_no_json_number(&tagged.value),
        _ => false,
    }
}

/// Apply every merge key (`<<: *base`, or a list of them) in `value`: the
/// merged keys take the place the `<<` had, a key of the map's own always
/// wins, and of several sources the first wins. The library's own
/// `apply_merge` does the same but moves the map's last key to where the
/// `<<` was, and the order of the keys is what this converter keeps.
fn merge_keys(value: &mut serde_norway::Value) -> Result<(), String> {
    use serde_norway::Value;
    match value {
        Value::Mapping(map) => {
            // The sources first: a merged map may hold a merge of its own.
            for (_, v) in map.iter_mut() {
                merge_keys(v)?;
            }
            if !map.contains_key("<<") {
                return Ok(());
            }
            let own: Vec<Value> = map
                .keys()
                .filter(|k| k.as_str() != Some("<<"))
                .cloned()
                .collect();
            let mut merged = serde_norway::Mapping::new();
            for (key, v) in std::mem::take(map) {
                if key.as_str() != Some("<<") {
                    merged.insert(key, v);
                    continue;
                }
                let sources = match v {
                    Value::Sequence(sources) => sources,
                    one => vec![one],
                };
                for source in sources {
                    let Value::Mapping(source) = source else {
                        return Err("a merge key (<<) takes a map or a list of maps".into());
                    };
                    for (k, v) in source {
                        if !own.contains(&k) && !merged.contains_key(&k) {
                            merged.insert(k, v);
                        }
                    }
                }
            }
            *map = merged;
        }
        Value::Sequence(items) => {
            for item in items {
                merge_keys(item)?;
            }
        }
        Value::Tagged(tagged) => merge_keys(&mut tagged.value)?,
        _ => {}
    }
    Ok(())
}

/// YAML as JSON, key order kept. A stream of several documents is a JSON
/// array, one element for each. `step` is the indent of a level; `None`
/// is one line. An error carries the line and the column.
///
/// What YAML has and JSON has not is carried over where it can be and
/// refused where it cannot: `<<: *base` is applied (the keys are merged
/// in), a tag becomes an object of one key, and `.inf` and `.nan` - which
/// JSON would silently write as `null` - are an error.
pub fn yaml_to_json(yaml: &str, step: Option<&str>) -> Result<String, String> {
    use serde::Deserialize as _;
    let mut docs = Vec::new();
    for doc in serde_norway::Deserializer::from_str(yaml) {
        let mut value = serde_norway::Value::deserialize(doc).map_err(|e| e.to_string())?;
        merge_keys(&mut value)?;
        if has_no_json_number(&value) {
            return Err("infinity and not-a-number (.inf, .nan) have no JSON form".into());
        }
        docs.push(value);
    }
    let value = match docs.len() {
        0 => serde_norway::Value::Null,
        1 => docs.remove(0),
        _ => serde_norway::Value::Sequence(docs),
    };
    // JSON has only text keys: a number or a boolean is written as its
    // text, and a key that is a sequence, a map or null has no JSON form.
    let json = serde_json::to_string(&value).map_err(|e| {
        if e.to_string().contains("key must be a string") {
            "a key that is a sequence, a map or null cannot be written as JSON".to_string()
        } else {
            e.to_string()
        }
    })?;
    Ok(match step {
        Some(step) => hs_core::fmt::pretty_json_with(&json, step).unwrap_or(json),
        None => json,
    })
}

/// Words that YAML 1.2 - and the writer used here - take for text, and
/// that a YAML 1.1 reader (SnakeYAML under Spring Boot, PyYAML, Ansible)
/// takes for a boolean or a null. Lower-case `true`, `false` and `null`
/// are not here: the writer already quotes those when they are text.
const YAML_1_1_WORDS: [&str; 22] = [
    "y", "Y", "yes", "Yes", "YES", "n", "N", "no", "No", "NO", "on", "On", "ON", "off", "Off",
    "OFF", "True", "TRUE", "False", "FALSE", "Null", "NULL",
];

/// Quote every plain value that is one of `YAML_1_1_WORDS`, so that
/// `"country": "NO"` comes out as `country: 'NO'` and is still text to
/// every reader. Only a value is touched: a key, and the lines of a block
/// scalar, are left as written.
fn quote_yaml_1_1(yaml: &str) -> String {
    let mut out = String::with_capacity(yaml.len() + 32);
    // Inside a block scalar: lines indented deeper than this are its text.
    let mut block: Option<usize> = None;
    for line in yaml.lines() {
        let indent = line.len() - line.trim_start().len();
        if let Some(opened) = block {
            if line.trim().is_empty() || indent > opened {
                out.push_str(line);
                out.push('\n');
                continue;
            }
            block = None;
        }
        // Past the dashes of a sequence item, then past a plain key.
        let mut at = indent;
        while line[at..].starts_with("- ") {
            at += 2;
        }
        let rest = &line[at..];
        // A line that starts with a quote is a quoted key or a quoted
        // value: nothing here is plain.
        let value_at = if rest.starts_with(['\'', '"']) {
            None
        } else {
            match rest.find(": ") {
                Some(colon) => Some((at + colon + 2, true)),
                None => (!rest.ends_with(':')).then_some((at, false)),
            }
        };
        match value_at {
            Some((v, keyed)) => {
                let value = &line[v..];
                if value.starts_with(['|', '>']) {
                    // The block's lines sit deeper than its key, or than
                    // the dash of the item it is.
                    block = Some(if keyed { at } else { at.saturating_sub(1) });
                }
                if YAML_1_1_WORDS.contains(&value) {
                    out.push_str(&line[..v]);
                    out.push('\'');
                    out.push_str(value);
                    out.push('\'');
                } else {
                    out.push_str(line);
                }
            }
            None => out.push_str(line),
        }
        out.push('\n');
    }
    out
}

/// JSON as YAML, key order kept: the text is read straight into YAML's
/// own ordered value, never through a sorted map. A text value that an
/// older YAML reader would take for a boolean is quoted.
pub fn json_to_yaml(json: &str) -> Result<String, String> {
    let value: serde_norway::Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let yaml = serde_norway::to_string(&value).map_err(|e| e.to_string())?;
    Ok(quote_yaml_1_1(&yaml))
}

// ---- UI --------------------------------------------------------------------------

pub fn ui(st: &mut State, ui: &mut egui::Ui, s: &Services, theme: &Theme) {
    crate::util::page_title(ui, s, theme, "dt-yaml", Some("dt-yaml-sub"));
    ui.horizontal_wrapped(|ui| {
        hs_ui::form::selectable_value(ui, &mut st.mode, Mode::Check, s.t("dt-yaml-check"));
        hs_ui::form::selectable_value(
            ui,
            &mut st.mode,
            Mode::YamlToProperties,
            s.t("dt-yaml-to-properties"),
        );
        hs_ui::form::selectable_value(
            ui,
            &mut st.mode,
            Mode::PropertiesToYaml,
            s.t("dt-yaml-to-yaml"),
        );
        hs_ui::form::selectable_value(ui, &mut st.mode, Mode::YamlToJson, s.t("dt-yaml-to-json"));
        hs_ui::form::selectable_value(ui, &mut st.mode, Mode::JsonToYaml, s.t("dt-yaml-from-json"));
    });
    ui.add_space(4.0);
    // The subset is this file's own reader's; the JSON converters read all
    // of YAML.
    form::hint(
        ui,
        theme,
        &s.t(match st.mode {
            Mode::YamlToJson => "dt-yaml-json-hint",
            Mode::JsonToYaml => "dt-yaml-from-json-hint",
            _ => "dt-yaml-subset-hint",
        }),
    );
    ui.add_space(8.0);
    let hint = s.t(match st.mode {
        Mode::PropertiesToYaml => "dt-yaml-properties-hint",
        Mode::JsonToYaml => "dt-yaml-json-input-hint",
        _ => "dt-yaml-input-hint",
    });
    form::section(ui, theme, &s.t("dt-input"), |ui| {
        util::input(ui, s, theme, st.buffer(), &hint, 10);
    });
    let input = s
        .expand(st.text())
        .unwrap_or_else(|_| st.text().to_string());
    if !st.mode.own_reader() {
        json_modes(st, ui, s, theme, &input);
        return;
    }
    let (problems, output, label) = match st.mode {
        Mode::Check => {
            let (_, problems) = parse_yaml(&input);
            (problems, String::new(), "")
        }
        Mode::YamlToProperties => {
            let (node, problems) = parse_yaml(&input);
            (problems, to_properties(&node), "Properties")
        }
        Mode::PropertiesToYaml => {
            let (node, problems) = parse_properties(&input);
            (problems, to_yaml(&node), "YAML")
        }
        // Drawn by `json_modes`, above.
        Mode::YamlToJson | Mode::JsonToYaml => return,
    };
    ui.add_space(8.0);
    form::section(ui, theme, &s.t("dt-yaml-problems"), |ui| {
        if input.trim().is_empty() {
            form::hint(ui, theme, &s.t("dt-yaml-empty"));
        } else if problems.is_empty() {
            util::ok(ui, theme, &s.t("dt-yaml-ok"));
        } else {
            for p in &problems {
                util::error(
                    ui,
                    theme,
                    &s.i18n.t_args(
                        "dt-yaml-problem",
                        &[("line", &p.line.to_string()), ("message", &p.message)],
                    ),
                );
            }
        }
    });
    if st.mode != Mode::Check {
        ui.add_space(8.0);
        form::section(ui, theme, &s.t("dt-output"), |ui| {
            util::output(ui, s, theme, label, &output, 10);
        });
    }
}

/// The converted text of a JSON mode, worked out when the input or the
/// indent changes and not per frame: a manifest of a few thousand lines
/// is parsed once. Kept with the tab, so two tabs never share one.
#[derive(Default)]
struct Converted {
    key: u64,
    result: Option<Result<String, String>>,
}

/// YAML to JSON and JSON to YAML: the options, then the result or why not.
fn json_modes(st: &mut State, ui: &mut egui::Ui, s: &Services, theme: &Theme, input: &str) {
    ui.add_space(8.0);
    if st.mode == Mode::YamlToJson {
        form::section(ui, theme, &s.t("dt-gen-options"), |ui| {
            form::field_grid(ui, "dt-yaml-json-grid", |ui| {
                form::label(ui, &s.t("dt-yaml-json-indent"));
                form::centred_row_wrapped(ui, |ui| {
                    for (indent, key) in [
                        (JsonIndent::Two, "dt-indent-2"),
                        (JsonIndent::Four, "dt-indent-4"),
                        (JsonIndent::Tab, "dt-indent-tab"),
                        (JsonIndent::Minified, "dt-indent-minified"),
                    ] {
                        form::selectable_value(ui, &mut st.json_indent, indent, s.t(key));
                    }
                });
                ui.end_row();
            });
        });
        ui.add_space(8.0);
    }
    form::section(ui, theme, &s.t("dt-output"), |ui| {
        if input.trim().is_empty() {
            form::hint(ui, theme, &s.t("dt-yaml-json-empty"));
            return;
        }
        if util::too_large(ui, s, theme, input) {
            return;
        }
        let key = {
            use std::hash::{Hash, Hasher};
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            (st.mode as u8, st.json_indent as u8, input).hash(&mut hasher);
            hasher.finish()
        };
        let cache = st.json_cache.clone();
        let mut cache = cache.lock();
        if cache.key != key || cache.result.is_none() {
            cache.key = key;
            cache.result = Some(match st.mode {
                Mode::JsonToYaml => json_to_yaml(input),
                _ => yaml_to_json(input, st.json_indent.step()),
            });
        }
        let label = if st.mode == Mode::YamlToJson {
            "JSON"
        } else {
            "YAML"
        };
        match &cache.result {
            Some(Ok(text)) => util::output(ui, s, theme, label, text, 12),
            Some(Err(e)) => util::error(ui, theme, &hs_core::fmt::sentence(e)),
            None => {}
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yaml_becomes_json_with_its_order_and_all_of_yaml_read() {
        let yaml = "\
zeta: 1
alpha:
  - name: a
    on: true
  - {name: b, ratio: 0.5}
base: &base
  image: nginx
copy: *base
text: |
  two
  lines
";
        let json = yaml_to_json(yaml, None).expect("converts");
        assert_eq!(
            json,
            r#"{"zeta":1,"alpha":[{"name":"a","on":true},{"name":"b","ratio":0.5}],"base":{"image":"nginx"},"copy":{"image":"nginx"},"text":"two\nlines\n"}"#
        );
        // The indent is the one asked for.
        let pretty = yaml_to_json("a:\n  b: 1\n", Some("    ")).expect("converts");
        assert_eq!(pretty, "{\n    \"a\": {\n        \"b\": 1\n    }\n}");
    }

    #[test]
    fn what_yaml_has_and_json_has_not_is_carried_over_or_refused() {
        // A merge key means "these keys too": they are merged in where the
        // `<<` stood, a key of the map's own wins, and no key moves.
        let merged = yaml_to_json(
            "base: &b {x: 1, y: 1}\nc:\n  a: 0\n  <<: *b\n  y: 2\n  z: 3\n",
            None,
        )
        .expect("converts");
        assert_eq!(
            merged,
            r#"{"base":{"x":1,"y":1},"c":{"a":0,"x":1,"y":2,"z":3}}"#
        );
        // Of several sources the first wins, and a merge inside a merged
        // map is applied too.
        let several = yaml_to_json(
            "a: &a {k: 1}\nb: &b {k: 2, m: 2}\nc: &c {<<: *a, n: 3}\nd: {<<: [*c, *b]}\n",
            None,
        )
        .expect("converts");
        assert!(
            several.ends_with(r#""d":{"k":1,"n":3,"m":2}}"#),
            "{several}"
        );
        let e = yaml_to_json("a: {<<: 1}\n", None).expect_err("not a map");
        assert!(e.contains("merge key"), "{e}");
        // JSON would write infinity as null, silently: it is refused.
        for bad in ["a: .inf\n", "a: [1, -.inf]\n", "a: {b: .nan}\n"] {
            let e = yaml_to_json(bad, None).expect_err("no JSON form");
            assert!(e.contains("no JSON form"), "{bad}: {e}");
        }
        // A tag becomes an object of one key.
        assert_eq!(
            yaml_to_json("a: !Ref foo\n", None).expect("converts"),
            r#"{"a":{"!Ref":"foo"}}"#
        );
        // Nothing but a comment is nothing.
        assert_eq!(
            yaml_to_json("# only a comment\n", None).expect("converts"),
            "null"
        );
        assert_eq!(yaml_to_json("", None).expect("converts"), "null");
    }

    #[test]
    fn text_an_older_reader_takes_for_a_boolean_is_quoted() {
        let json = r#"{"country":"NO","enabled":"yes","mode":"on","real":true,"none":null,"list":["no","maybe",false],"nested":[{"k":"Off"}],"text":"one\nyes\n","on":"x"}"#;
        let yaml = json_to_yaml(json).expect("converts");
        for line in [
            "country: 'NO'",
            "enabled: 'yes'",
            "mode: 'on'",
            "real: true",
            "none: null",
            "- 'no'",
            "- maybe",
            "- false",
            "- k: 'Off'",
        ] {
            assert!(
                yaml.lines().any(|l| l.trim() == line),
                "{line:?} in:\n{yaml}"
            );
        }
        // The line of a block scalar that says yes is text, and stays as it is.
        assert!(yaml.lines().any(|l| l.trim() == "yes"), "{yaml}");
        // A key is not touched.
        assert!(yaml.lines().any(|l| l == "on: x"), "{yaml}");
        // And it all comes back as it went in.
        assert_eq!(yaml_to_json(&yaml, None).expect("back"), json);
    }

    #[test]
    fn several_documents_are_a_json_array_and_one_is_itself() {
        assert_eq!(
            yaml_to_json("a: 1\n---\nb: 2\n", None).expect("converts"),
            r#"[{"a":1},{"b":2}]"#
        );
        assert_eq!(yaml_to_json("- 1\n- 2\n", None).expect("converts"), "[1,2]");
        assert_eq!(
            yaml_to_json("just text", None).expect("converts"),
            r#""just text""#
        );
    }

    #[test]
    fn a_key_that_is_not_text_is_written_as_text_or_refused() {
        assert_eq!(
            yaml_to_json("1: one\ntrue: yes\n", None).expect("converts"),
            r#"{"1":"one","true":"yes"}"#
        );
        let e = yaml_to_json("? [a, b]\n: pair\n", None).expect_err("no JSON form");
        assert!(e.contains("cannot be written as JSON"), "{e}");
    }

    #[test]
    fn broken_yaml_and_broken_json_say_where() {
        let e = yaml_to_json("a: [1, 2\nb: 3\n", None).expect_err("broken");
        assert!(e.contains("line"), "{e}");
        let e = json_to_yaml("{\"a\": }").expect_err("broken");
        assert!(e.contains("line 1 column"), "{e}");
    }

    #[test]
    fn json_becomes_yaml_with_its_order_and_comes_back_the_same() {
        let json = r#"{"zeta":1,"alpha":[{"name":"a","on":true}],"text":"x: y","empty":null}"#;
        let yaml = json_to_yaml(json).expect("converts");
        assert!(yaml.starts_with("zeta: 1\nalpha:\n"), "{yaml}");
        // A value that would read as a map is quoted.
        assert!(
            yaml.contains("text: 'x: y'") || yaml.contains("text: \"x: y\""),
            "{yaml}"
        );
        assert_eq!(yaml_to_json(&yaml, None).expect("back"), json);
    }

    #[test]
    fn the_json_modes_have_their_own_buffers_too() {
        let mut st = State {
            mode: Mode::YamlToJson,
            ..Default::default()
        };
        st.buffer().push_str("a: 1");
        st.mode = Mode::JsonToYaml;
        assert!(st.buffer().is_empty());
        st.set_text("{}".into());
        st.mode = Mode::Check;
        assert!(st.text().is_empty());
        st.mode = Mode::YamlToJson;
        assert_eq!(st.text(), "a: 1");
        assert!(!Mode::YamlToJson.own_reader() && Mode::Check.own_reader());
    }

    #[test]
    fn each_tab_keeps_its_own_text() {
        let mut st = State::default();
        st.buffer().push_str("a: 1");
        st.mode = Mode::YamlToProperties;
        assert!(
            st.buffer().is_empty(),
            "the converter saw the checker's text"
        );
        st.buffer().push_str("b: 2");
        st.mode = Mode::PropertiesToYaml;
        assert!(st.buffer().is_empty());
        st.set_text("c=3".into());
        st.mode = Mode::Check;
        assert_eq!(st.text(), "a: 1");
        st.mode = Mode::YamlToProperties;
        assert_eq!(st.text(), "b: 2");
        st.mode = Mode::PropertiesToYaml;
        assert_eq!(st.text(), "c=3");
    }

    fn map(pairs: &[(&str, Node)]) -> Node {
        Node::Map(
            pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.clone()))
                .collect(),
        )
    }
    fn sc(v: &str) -> Node {
        Node::Scalar(v.to_string())
    }

    #[test]
    fn a_spring_style_document_parses_into_an_ordered_tree() {
        let src = "\
# the app
server:
  port: 8080
  servlet:
    context-path: /api
spring:
  datasource:
    url: jdbc:postgresql://db/shop
    password: \"p@ss: word\"
  profiles:
    active:
      - dev
      - local
features: [a, b]
empty:
";
        let (node, problems) = parse_yaml(src);
        assert!(problems.is_empty(), "{problems:?}");
        let Node::Map(top) = &node else {
            panic!("{node:?}")
        };
        assert_eq!(
            top.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(),
            ["server", "spring", "features", "empty"],
            "keys keep their order"
        );
        let props = to_properties(&node);
        assert!(props.contains("server.port=8080\n"), "{props}");
        assert!(
            props.contains("server.servlet.context-path=/api\n"),
            "{props}"
        );
        assert!(
            props.contains("spring.datasource.password=p@ss: word\n"),
            "a quoted value keeps its colon: {props}"
        );
        assert!(props.contains("spring.profiles.active[0]=dev\n"), "{props}");
        assert!(
            props.contains("spring.profiles.active[1]=local\n"),
            "{props}"
        );
        assert!(
            props.contains("features[0]=a\n") && props.contains("features[1]=b\n"),
            "{props}"
        );
        assert!(props.contains("empty=\n"), "{props}");
    }

    #[test]
    fn properties_become_yaml_and_back_again() {
        let props = "\
# a comment
server.port=8080
server.servlet.context-path=/api
spring.profiles.active[0]=dev
spring.profiles.active[1]=local
message=hello\\nworld
";
        let (node, problems) = parse_properties(props);
        assert!(problems.is_empty(), "{problems:?}");
        let yaml = to_yaml(&node);
        assert!(yaml.contains("server:\n  port: 8080\n"), "{yaml}");
        assert!(yaml.contains("    - dev\n"), "{yaml}");
        assert!(yaml.contains("message: |\n  hello\n  world\n"), "{yaml}");
        // Round trip: YAML → properties gives the same pairs back.
        let (back, problems) = parse_yaml(&yaml);
        assert!(problems.is_empty(), "{problems:?}");
        let again = to_properties(&back);
        for line in [
            "server.port=8080",
            "server.servlet.context-path=/api",
            "spring.profiles.active[0]=dev",
            "spring.profiles.active[1]=local",
            "message=hello\\nworld",
        ] {
            assert!(again.contains(line), "{line} missing from {again}");
        }
    }

    #[test]
    fn the_checker_names_the_line_and_the_mistake() {
        let (_, problems) = parse_yaml("a: 1\n\tb: 2\n");
        assert_eq!(problems[0].line, 2);
        assert!(problems[0].message.contains("tab"), "{problems:?}");

        let (_, problems) = parse_yaml("a: 1\nb\nc: 3\n");
        assert_eq!(problems[0].line, 2);
        assert!(problems[0].message.contains("key: value"), "{problems:?}");

        let (_, problems) = parse_yaml("a: 1\na: 2\n");
        assert!(problems[0].message.contains("twice"), "{problems:?}");

        let (_, problems) = parse_yaml("a: 1\n   b: 2\n");
        assert_eq!(problems[0].line, 2);
        assert!(problems[0].message.contains("indented"), "{problems:?}");

        let (_, problems) = parse_yaml("a: \"unclosed\n");
        assert!(problems[0].message.contains("quote"), "{problems:?}");

        let (_, problems) = parse_yaml("a: 1\nb:\n  c: 2\n");
        assert!(problems.is_empty(), "sound document: {problems:?}");
    }

    #[test]
    fn block_scalars_and_list_maps_survive_the_conversion() {
        let src = "\
script: |
  line one
  line two
servers:
  - name: a
    port: 1
  - name: b
    port: 2
";
        let (node, problems) = parse_yaml(src);
        assert!(problems.is_empty(), "{problems:?}");
        let props = to_properties(&node);
        assert!(props.contains("script=line one\\nline two\n"), "{props}");
        assert!(props.contains("servers[0].name=a\n"), "{props}");
        assert!(props.contains("servers[1].port=2\n"), "{props}");
        let (back, _) = parse_properties(&props);
        let yaml = to_yaml(&back);
        assert!(yaml.contains("- name: a\n"), "{yaml}");
        assert!(yaml.contains("  port: 2\n"), "{yaml}");
    }

    #[test]
    fn unsupported_yaml_is_reported_not_guessed() {
        let (_, problems) = parse_yaml("a: &anchor value\n");
        assert!(problems[0].message.contains("anchors"), "{problems:?}");
        let (_, problems) = parse_yaml("a: {b: 1}\n");
        assert!(problems[0].message.contains("flow map"), "{problems:?}");
    }

    #[test]
    fn property_lines_follow_javas_rules() {
        // `=`, `:`, a space and a bare key are all legal separators in
        // Java's Properties.load, so none of these is a mistake.
        let (node, problems) = parse_properties("a=1\nb:2\nc 3\nd\n");
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(
            node,
            map(&[
                ("a", sc("1")),
                ("b", sc("2")),
                ("c", sc("3")),
                ("d", sc(""))
            ])
        );
        // A line with no key before the separator is.
        let (_, problems) = parse_properties("=orphan\n");
        assert_eq!(problems.len(), 1);
        assert_eq!(problems[0].line, 1);
        // A continuation line joins the one before it.
        let (node, problems) = parse_properties("a=one \\\n  two\n");
        assert!(problems.is_empty());
        assert_eq!(node, map(&[("a", sc("one two"))]));
    }
}
