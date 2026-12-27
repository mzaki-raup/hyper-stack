//! Pretty-printing for the data formats the tools show: JSON and XML
//! (HTML is close enough to be laid out the same way), and SQL. Every
//! JSON and XML function returns `None` when the text is not that format
//! or is already as good as it gets, so a caller can keep what the user
//! typed.

/// Re-indent JSON with two spaces. `None` when it does not parse.
///
/// The text is re-indented, not re-serialised: round-tripping a body
/// through `serde_json::Value` would rewrite the user's numbers. Only
/// whitespace changes here.
pub fn pretty_json(text: &str) -> Option<String> {
    pretty_json_with(text, "  ")
}

/// Re-indent JSON with `indent` for each level - two spaces, four, or a
/// tab, as the devtools Format page offers. `None` when it does not parse.
pub fn pretty_json_with(text: &str, indent: &str) -> Option<String> {
    let t = text.trim();
    serde_json::from_str::<serde_json::Value>(t).ok()?;
    Some(respace_json(t, Some(indent)))
}

/// JSON on one line (a compact body to send), key order kept.
pub fn minify_json(text: &str) -> Option<String> {
    let t = text.trim();
    serde_json::from_str::<serde_json::Value>(t).ok()?;
    Some(respace_json(t, None))
}

/// Re-lay-out valid JSON: with a `step` each level is indented by it,
/// else every space outside a string is dropped.
fn respace_json(text: &str, step: Option<&str>) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len() + text.len() / 4);
    let mut depth = 0usize;
    let mut in_str = false;
    let mut escaped = false;
    let mut i = 0;
    let pretty = step.is_some();
    let indent = |out: &mut String, depth: usize| {
        out.push('\n');
        for _ in 0..depth {
            out.push_str(step.unwrap_or_default());
        }
    };
    while i < chars.len() {
        let c = chars[i];
        if in_str {
            out.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        match c {
            '"' => {
                in_str = true;
                out.push(c);
            }
            '{' | '[' => {
                let close = if c == '{' { '}' } else { ']' };
                let mut j = i + 1;
                while j < chars.len() && chars[j].is_whitespace() {
                    j += 1;
                }
                out.push(c);
                // An empty object or array stays on one line.
                if chars.get(j) == Some(&close) {
                    out.push(close);
                    i = j + 1;
                    continue;
                }
                depth += 1;
                if pretty {
                    indent(&mut out, depth);
                }
            }
            '}' | ']' => {
                depth = depth.saturating_sub(1);
                if pretty {
                    indent(&mut out, depth);
                }
                out.push(c);
            }
            ',' => {
                out.push(c);
                if pretty {
                    indent(&mut out, depth);
                }
            }
            ':' => out.push_str(if pretty { ": " } else { ":" }),
            w if w.is_whitespace() => {}
            _ => out.push(c),
        }
        i += 1;
    }
    out
}

#[derive(Debug, PartialEq)]
enum Tok {
    /// `<name …>`
    Open(String),
    /// `</name>`
    Close(String),
    /// `<name …/>`, `<?xml …?>`, `<!-- … -->`, `<![CDATA[…]]>`, `<!DOCTYPE …>`
    Standalone(String),
    Text(String),
}

/// Split XML into tags and the text between them. `None` on anything
/// malformed (an unterminated tag, text before the first tag).
fn tokenize_xml(text: &str) -> Option<Vec<Tok>> {
    let b: Vec<char> = text.trim().chars().collect();
    if b.first() != Some(&'<') {
        return None;
    }
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] != '<' {
            let start = i;
            while i < b.len() && b[i] != '<' {
                i += 1;
            }
            let t: String = b[start..i].iter().collect();
            if !t.trim().is_empty() {
                out.push(Tok::Text(t.trim().to_string()));
            }
            continue;
        }
        // A tag; CDATA and comments may contain '>' and run to their own end.
        let rest: String = b[i..].iter().take(9).collect();
        let end = if rest.starts_with("<![CDATA[") {
            find_from(&b, i, "]]>")? + 3
        } else if rest.starts_with("<!--") {
            find_from(&b, i, "-->")? + 3
        } else {
            find_from(&b, i, ">")? + 1
        };
        let raw: String = b[i..end].iter().collect();
        i = end;
        let inner = raw.trim_start_matches('<').trim_end_matches('>');
        let name = inner
            .trim_start_matches('/')
            .split([' ', '\t', '\n', '\r', '/', '>'])
            .next()
            .unwrap_or("")
            .to_string();
        if raw.starts_with("</") {
            out.push(Tok::Close(name));
        } else if raw.starts_with("<?") || raw.starts_with("<!") || raw.ends_with("/>") {
            out.push(Tok::Standalone(raw));
        } else {
            out.push(Tok::Open(raw));
        }
    }
    (!out.is_empty()).then_some(out)
}

/// Index of `needle` in `b` at or after `from`, in chars.
fn find_from(b: &[char], from: usize, needle: &str) -> Option<usize> {
    let n: Vec<char> = needle.chars().collect();
    (from..b.len().saturating_sub(n.len() - 1)).find(|&j| b[j..j + n.len()] == n[..])
}

/// Re-indent XML (and HTML-shaped markup) with two spaces, keeping a
/// short text node on the line of its element. `None` when the text is
/// not markup or the tags do not nest.
pub fn pretty_xml(text: &str) -> Option<String> {
    pretty_xml_with(text, "  ")
}

/// Re-indent XML with `indent` for each level — two spaces, four, or a
/// tab, as the devtools XML page offers.
pub fn pretty_xml_with(text: &str, indent: &str) -> Option<String> {
    let toks = tokenize_xml(text)?;
    let mut out = String::new();
    let mut depth: usize = 0;
    let mut open_stack: Vec<String> = Vec::new();
    let mut i = 0;
    while i < toks.len() {
        match &toks[i] {
            Tok::Open(raw) => {
                let name = element_name(raw);
                // `<a>text</a>` stays on one line.
                if let (Some(Tok::Text(t)), Some(Tok::Close(c))) =
                    (toks.get(i + 1), toks.get(i + 2))
                    && *c == name
                    && t.len() <= 120
                    && !t.contains('\n')
                {
                    push_line(&mut out, depth, indent, &format!("{raw}{t}</{c}>"));
                    i += 3;
                    continue;
                }
                // `<a></a>` likewise.
                if let Some(Tok::Close(c)) = toks.get(i + 1)
                    && *c == name
                {
                    push_line(&mut out, depth, indent, &format!("{raw}</{c}>"));
                    i += 2;
                    continue;
                }
                push_line(&mut out, depth, indent, raw);
                open_stack.push(name);
                depth += 1;
            }
            Tok::Close(name) => {
                // Tags that do not nest (a stray close) mean this is not
                // something to re-indent.
                if open_stack.pop().as_deref() != Some(name.as_str()) {
                    return None;
                }
                depth = depth.saturating_sub(1);
                push_line(&mut out, depth, indent, &format!("</{name}>"));
            }
            Tok::Standalone(raw) => push_line(&mut out, depth, indent, raw),
            Tok::Text(t) => {
                for line in t.lines() {
                    let line = line.trim();
                    if !line.is_empty() {
                        push_line(&mut out, depth, indent, line);
                    }
                }
            }
        }
        i += 1;
    }
    if !open_stack.is_empty() {
        return None;
    }
    Some(out.trim_end().to_string())
}

/// XML on as few characters as it takes without changing what it says:
/// the indentation between tags is dropped - a text node that is only
/// white space and holds a line break - and nothing else. A tag, a
/// comment, a CDATA section, a processing instruction and every other
/// text node (the inline spaces of mixed content among them) stay exactly
/// as written, and nothing at all is dropped inside an element that says
/// `xml:space="preserve"`. `None` when the text is not markup, a tag is
/// left open or the tags do not nest.
pub fn minify_xml(text: &str) -> Option<String> {
    let text = text.trim_start_matches('\u{feff}').trim();
    if !text.starts_with('<') {
        return None;
    }
    let mut out = String::with_capacity(text.len());
    // The open elements: each one's name, and whether white space inside
    // it is kept.
    let mut open: Vec<(&str, bool)> = Vec::new();
    let mut i = 0;
    while i < text.len() {
        let rest = &text[i..];
        if !rest.starts_with('<') {
            let end = rest.find('<').unwrap_or(rest.len());
            let node = &rest[..end];
            let kept = open.last().is_some_and(|(_, keep)| *keep);
            let indentation = node.trim().is_empty() && node.contains('\n');
            if kept || !indentation {
                out.push_str(node);
            }
            i += end;
            continue;
        }
        let end = if rest.starts_with("<!--") {
            rest.find("-->")? + 3
        } else if rest.starts_with("<![CDATA[") {
            rest.find("]]>")? + 3
        } else if rest.starts_with("<?") {
            rest.find("?>")? + 2
        } else {
            tag_end(rest)?
        };
        let tag = &rest[..end];
        out.push_str(tag);
        i += end;
        if let Some(name) = tag.strip_prefix("</") {
            let name = name.trim_end_matches('>').trim();
            if open.pop().map(|(n, _)| n) != Some(name) {
                return None;
            }
        } else if !(tag.starts_with("<!") || tag.starts_with("<?") || tag.ends_with("/>")) {
            let name = tag[1..tag.len() - 1]
                .split(char::is_whitespace)
                .next()
                .unwrap_or_default();
            // An element says for itself and its children; one that says
            // nothing takes its parent's.
            let keep = if tag.contains("xml:space") {
                tag.contains("xml:space=\"preserve\"") || tag.contains("xml:space='preserve'")
            } else {
                open.last().is_some_and(|(_, keep)| *keep)
            };
            open.push((name, keep));
        }
    }
    open.is_empty().then_some(out)
}

/// Where the tag that starts `rest` ends, past its `>`. A `>` inside a
/// quoted attribute value does not end it.
fn tag_end(rest: &str) -> Option<usize> {
    let mut quote = None;
    for (i, c) in rest.char_indices() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c == '>' => return Some(i + 1),
            None => {}
        }
    }
    None
}

/// Lay SQL out again: one clause to a line, indented by `indent` (spaces,
/// or a tab). `uppercase` is the keywords' case - `None` leaves them as
/// typed. `sqlformat` is dialect-agnostic, which suits tools that speak
/// several. The Database activity and the devtools Format page share this.
pub fn pretty_sql(sql: &str, indent: &str, uppercase: Option<bool>) -> String {
    let options = sqlformat::FormatOptions {
        indent: if indent.starts_with('\t') {
            sqlformat::Indent::Tabs
        } else {
            sqlformat::Indent::Spaces(indent.len().clamp(1, 16) as u8)
        },
        lines_between_queries: 1,
        uppercase,
        ..Default::default()
    };
    sqlformat::format(sql, &sqlformat::QueryParams::None, &options)
}

/// What `minify_sql` owes before the next thing it writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Gap {
    Nothing,
    Space,
    /// A line break kept, where joining two lines could change the meaning.
    Line,
}

struct Minified {
    out: String,
    gap: Gap,
}

impl Minified {
    fn owe(&mut self, gap: Gap) {
        self.gap = self.gap.max(gap);
    }

    fn put(&mut self, text: &str) {
        if !self.out.is_empty() {
            match self.gap {
                Gap::Nothing => {}
                Gap::Space => self.out.push(' '),
                Gap::Line => self.out.push('\n'),
            }
        }
        self.gap = Gap::Nothing;
        self.out.push_str(text);
    }
}

/// SQL on as few lines as it can be put on **without changing what it
/// means in any dialect**: every run of white space outside a string, a
/// quoted name and a comment becomes one space. It never removes a space
/// between two words, and wherever the dialects disagree about what a
/// piece of text is, that text and its line breaks are left as written:
///
/// - a `--` comment becomes a `/* */` one (on one line it would comment
///   out what follows) - unless it holds `/*` or `*/`, or has no space
///   after the dashes (arithmetic in MySQL): then it keeps its own line;
/// - a block comment is kept as written, nested ones whole (it may be an
///   optimiser hint);
/// - `'…'`, `"…"`, `` `…` ``, `[…]` and PostgreSQL's `$tag$…$tag$` are
///   kept as written;
/// - a backslash before a quote ends a string in some dialects and not in
///   others: from that string on, the rest is left exactly as it is;
/// - a line with a `#` on it (a comment in MySQL, an operator or a
///   temporary table elsewhere) keeps its line break;
/// - `GO`, a `\` meta-command and `DELIMITER` keep a line of their own.
pub fn minify_sql(sql: &str) -> String {
    let chars: Vec<char> = sql.chars().collect();
    let n = chars.len();
    let text = |from: usize, to: usize| chars[from..to.min(n)].iter().collect::<String>();
    let line_end = |from: usize| (from..n).find(|&j| chars[j] == '\n').unwrap_or(n);
    let mut m = Minified {
        out: String::with_capacity(sql.len()),
        gap: Gap::Nothing,
    };
    let mut i = 0;
    // Nothing but white space since the line began.
    let mut line_start = true;
    // This line has a `#` on it: its line break is kept.
    let mut hash_line = false;
    while i < n {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        if c.is_whitespace() {
            if c == '\n' {
                m.owe(if hash_line { Gap::Line } else { Gap::Space });
                hash_line = false;
                line_start = true;
            } else {
                m.owe(Gap::Space);
            }
            i += 1;
            continue;
        }
        if line_start {
            line_start = false;
            let end = line_end(i);
            let line = text(i, end);
            let line = line.trim_end();
            let word = line.split_whitespace().next().unwrap_or_default();
            if line.eq_ignore_ascii_case("GO")
                || line.starts_with('\\')
                || word.eq_ignore_ascii_case("DELIMITER")
            {
                m.owe(Gap::Line);
                m.put(line);
                m.owe(Gap::Line);
                i = end;
                continue;
            }
        }
        if c == '-' && next == Some('-') {
            let end = line_end(i);
            let body = text(i + 2, end);
            let spaced = chars.get(i + 2).is_none_or(|c| c.is_whitespace());
            if spaced && !body.contains("/*") && !body.contains("*/") {
                if !body.trim().is_empty() {
                    m.owe(Gap::Space);
                    m.put(&format!("/* {} */", body.trim()));
                }
                m.owe(Gap::Space);
            } else {
                // Left exactly as written, with no space added before it.
                m.put(text(i, end).trim_end());
                m.owe(Gap::Line);
            }
            i = end;
        } else if c == '/' && next == Some('*') {
            // To the `*/` that closes it, counting the ones opened inside.
            let mut depth = 0usize;
            let mut end = i;
            while end < n {
                if chars[end] == '/' && chars.get(end + 1) == Some(&'*') {
                    depth += 1;
                    end += 2;
                } else if chars[end] == '*' && chars.get(end + 1) == Some(&'/') {
                    depth -= 1;
                    end += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    end += 1;
                }
            }
            m.put(&text(i, end));
            i = end.min(n);
        } else if c == '\'' || c == '"' || c == '`' {
            // To its closing quote; a doubled quote stays inside.
            let mut end = i + 1;
            let mut closed = false;
            let mut unsure = false;
            while end < n {
                if chars[end] == '\\' && chars.get(end + 1) == Some(&c) {
                    unsure = true;
                    break;
                }
                if chars[end] == c {
                    if chars.get(end + 1) == Some(&c) {
                        end += 2;
                        continue;
                    }
                    end += 1;
                    closed = true;
                    break;
                }
                end += 1;
            }
            if unsure || !closed {
                // Where this string ends depends on the dialect (or it
                // never ends): nothing after its start is touched.
                m.put(text(i, n).trim_end());
                return m.out;
            }
            m.put(&text(i, end));
            i = end;
        } else if c == '$' {
            // `$$` or `$tag$`: PostgreSQL's dollar quote, to the same tag.
            let mut j = i + 1;
            while j < n && (chars[j].is_alphanumeric() || chars[j] == '_') {
                j += 1;
            }
            let tagged =
                j < n && chars[j] == '$' && !chars.get(i + 1).is_some_and(|c| c.is_ascii_digit());
            let close = tagged
                .then(|| {
                    let tag = &chars[i..=j];
                    (j + 1..n.saturating_sub(tag.len() - 1))
                        .find(|&k| chars[k..k + tag.len()] == *tag)
                })
                .flatten();
            match close {
                Some(k) => {
                    let end = k + (j - i + 1);
                    m.put(&text(i, end));
                    i = end;
                }
                None => {
                    m.put("$");
                    i += 1;
                }
            }
        } else if c == '[' {
            // A bracketed name (or an array's index): to its `]`, a
            // doubled `]]` staying inside. Left as written either way.
            let mut end = i + 1;
            let mut closed = false;
            while end < n {
                if chars[end] == ']' {
                    if chars.get(end + 1) == Some(&']') {
                        end += 2;
                        continue;
                    }
                    end += 1;
                    closed = true;
                    break;
                }
                end += 1;
            }
            if closed {
                m.put(&text(i, end));
                i = end;
            } else {
                m.put("[");
                i += 1;
            }
        } else {
            let mut end = i;
            while end < n
                && !chars[end].is_whitespace()
                && !matches!(chars[end], '\'' | '"' | '`' | '$' | '[')
                && !(chars[end] == '-' && chars.get(end + 1) == Some(&'-'))
                && !(chars[end] == '/' && chars.get(end + 1) == Some(&'*'))
            {
                hash_line |= chars[end] == '#';
                end += 1;
            }
            // A lone `-` or `/` that starts no comment.
            let end = end.max(i + 1);
            m.put(&text(i, end));
            i = end;
        }
    }
    m.out
}

fn element_name(raw: &str) -> String {
    raw.trim_start_matches('<')
        .trim_end_matches('>')
        .split([' ', '\t', '\n', '\r', '/'])
        .next()
        .unwrap_or("")
        .to_string()
}

fn push_line(out: &mut String, depth: usize, indent: &str, text: &str) {
    for _ in 0..depth {
        out.push_str(indent);
    }
    out.push_str(text);
    out.push('\n');
}

/// Pretty-print whatever the text looks like (JSON first, then markup).
/// `None` when nothing applies or the result equals the input.
pub fn pretty_auto(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let out = match trimmed.chars().next()? {
        '{' | '[' => pretty_json(trimmed),
        '<' => pretty_xml(trimmed),
        _ => pretty_json(trimmed),
    }?;
    (out != trimmed).then_some(out)
}

/// Pretty-print for a known format name (`json`, `xml`, `html`, …).
pub fn pretty_as(text: &str, format: &str) -> Option<String> {
    let trimmed = text.trim();
    let out = match format.to_ascii_lowercase().as_str() {
        "json" | "jsonc" => pretty_json(trimmed),
        "xml" | "html" | "xhtml" | "svg" | "xsd" | "xsl" => pretty_xml(trimmed),
        _ => pretty_auto(trimmed),
    }?;
    (out != trimmed).then_some(out)
}

/// A message as a toast or a hint shows it: sentence case, so a driver's
/// "purged “orders”" reads "Purged “orders”". Only the first letter moves.
pub fn sentence(text: &str) -> String {
    let mut c = text.chars();
    match c.next() {
        Some(first) => first.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

/// Names a message may start with that keep their capital inside a
/// sentence: the products whose servers the messages are about.
const NAMES: [&str; 6] = [
    "Kibana",
    "Kibana's",
    "Elasticsearch",
    "OpenSearch",
    "Grafana",
    "Git",
];

/// A message as it reads inside another sentence - in a parenthetical,
/// after a colon: its first letter lower case, unless its first word is
/// an acronym written in capitals (`TLS`, `HTTP`) or a product's name
/// (`Kibana`), and no full stop at its end - the reverse of [`sentence`].
pub fn in_sentence(text: &str) -> String {
    let text = text.trim().trim_end_matches('.');
    let first_word = text.split_whitespace().next().unwrap_or("");
    let letters = || first_word.chars().filter(|c| c.is_alphabetic());
    let keep =
        (letters().count() > 1 && letters().all(char::is_uppercase)) || NAMES.contains(&first_word);
    let mut c = text.chars();
    match c.next() {
        Some(first) if !keep => first.to_lowercase().chain(c).collect(),
        Some(_) => text.to_string(),
        None => String::new(),
    }
}

/// An object's entries by name. `serde_json` keeps the order an object came
/// in, and a server that lists things as an object's keys may send them in
/// any (BUG-0191).
pub fn by_name(v: Option<&serde_json::Value>) -> Vec<(&String, &serde_json::Value)> {
    let mut out: Vec<_> = v
        .and_then(serde_json::Value::as_object)
        .into_iter()
        .flatten()
        .collect();
    out.sort_by_key(|(k, _)| *k);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_objects_entries_come_by_name() {
        let v = serde_json::json!({"b": 1, "a": 2, "B": 3});
        let names: Vec<_> = by_name(Some(&v)).into_iter().map(|(k, _)| k).collect();
        assert_eq!(names, ["B", "a", "b"]);
        assert!(by_name(None).is_empty());
        assert!(by_name(Some(&serde_json::json!([1]))).is_empty());
    }

    #[test]
    fn a_message_inside_a_sentence_starts_lower_case() {
        assert_eq!(
            in_sentence("Kibana refused this connection's credential (401)"),
            "Kibana refused this connection's credential (401)"
        );
        assert_eq!(
            in_sentence("The server answered 502"),
            "the server answered 502"
        );
        assert_eq!(
            in_sentence("Nothing answered at k:5601."),
            "nothing answered at k:5601"
        );
        assert_eq!(in_sentence("TLS handshake failed"), "TLS handshake failed");
        assert_eq!(in_sentence(""), "");
    }

    #[test]
    fn json_takes_the_indent_it_is_given() {
        assert_eq!(
            pretty_json_with(r#"{"b":{"a":1}}"#, "    ").unwrap(),
            "{\n    \"b\": {\n        \"a\": 1\n    }\n}"
        );
        assert_eq!(
            pretty_json_with(r#"{"b":[1]}"#, "\t").unwrap(),
            "{\n\t\"b\": [\n\t\t1\n\t]\n}"
        );
        // Order and the spelling of a number are the text's own.
        assert_eq!(
            minify_json("{ \"z\": 1.50, \"a\": 1e3 }").unwrap(),
            r#"{"z":1.50,"a":1e3}"#
        );
        assert_eq!(pretty_json_with("{", "  "), None);
    }

    #[test]
    fn xml_is_minified_between_its_tags_only() {
        let xml = "<?xml version=\"1.0\"?>\n<a>\n  <!-- keep  me -->\n  <b x=\"1\">two  words</b>\n  <c><![CDATA[ <raw>  ]]></c>\n  <d/>\n</a>";
        // A byte-order mark before the first tag is not part of the markup.
        assert_eq!(minify_xml("\u{feff}<a>\n</a>").unwrap(), "<a></a>");
        assert_eq!(
            minify_xml(xml).unwrap(),
            "<?xml version=\"1.0\"?><a><!-- keep  me --><b x=\"1\">two  words</b><c><![CDATA[ <raw>  ]]></c><d/></a>"
        );
        // Tags that do not nest are not markup to minify.
        assert_eq!(minify_xml("<a><b></a>"), None);
        assert_eq!(minify_xml("<a><b>"), None);
        assert_eq!(minify_xml("plain"), None);
        // What it gives back prettifies to the same as the original.
        assert_eq!(pretty_xml(&minify_xml(xml).unwrap()), pretty_xml(xml));
    }

    #[test]
    fn minified_xml_says_what_the_original_said() {
        // Mixed content: the spaces around an inline element are text.
        let mixed = "<p>Hello <b>world</b> again</p>";
        assert_eq!(minify_xml(mixed).unwrap(), mixed);
        let inline = "<p><b>a</b> <i>b</i></p>";
        assert_eq!(minify_xml(inline).unwrap(), inline);
        // Indentation goes; the text beside it is not trimmed.
        assert_eq!(
            minify_xml("<p>\n  Hello\n  <b>world</b>\n</p>").unwrap(),
            "<p>\n  Hello\n  <b>world</b></p>"
        );
        // xml:space="preserve" keeps everything, for the element and its
        // children, until one says otherwise.
        let kept = "<r><w:t xml:space=\"preserve\">Hello </w:t><t xml:space='preserve'>\n  <u>x</u>\n</t></r>";
        assert_eq!(minify_xml(kept).unwrap(), kept);
        assert_eq!(
            minify_xml("<t xml:space=\"preserve\">\n<u xml:space=\"default\">\n<v/>\n</u>\n</t>")
                .unwrap(),
            "<t xml:space=\"preserve\">\n<u xml:space=\"default\"><v/></u>\n</t>"
        );
        // A `>` inside an attribute does not end its tag.
        let attr = "<a t=\"x > y\" u='1>0'>z</a>";
        assert_eq!(minify_xml(attr).unwrap(), attr);
        // Entities and a processing instruction pass through.
        let rest = "<a>&lt;&amp;<?pi  keep  ?></a>";
        assert_eq!(minify_xml(rest).unwrap(), rest);
    }

    #[test]
    fn sql_is_laid_out_with_the_case_it_is_asked_for() {
        let sql = "select id, name from users where id = 1";
        let pretty = pretty_sql(sql, "  ", None);
        assert!(
            pretty.starts_with("select\n  id,\n  name\nfrom\n  users"),
            "{pretty}"
        );
        assert!(pretty_sql(sql, "  ", Some(true)).starts_with("SELECT\n  id"));
        assert!(pretty_sql("SELECT 1", "  ", Some(false)).starts_with("select"));
        assert!(pretty_sql(sql, "\t", None).contains("\n\tid,"));
        assert!(pretty_sql(sql, "    ", None).contains("\n    id,"));
    }

    #[test]
    fn sql_is_minified_outside_strings_names_and_comments() {
        assert_eq!(
            minify_sql("SELECT  a,\n       b\nFROM   t\nWHERE  x = 1"),
            "SELECT a, b FROM t WHERE x = 1"
        );
        // A string, a quoted name and a backtick name keep their spacing.
        assert_eq!(
            minify_sql("select 'a   b',  \"my  col\", `x  y`\nfrom t"),
            "select 'a   b', \"my  col\", `x  y` from t"
        );
        // A doubled quote and a line break stay inside the string.
        assert_eq!(
            minify_sql("select 'it''s\n  two'   from t"),
            "select 'it''s\n  two' from t"
        );
        // A line comment would swallow the rest of the line: it is made a
        // block comment. A block comment (a hint) is kept as written.
        assert_eq!(
            minify_sql("select 1 -- the  first\nfrom t"),
            "select 1 /* the  first */ from t"
        );
        assert_eq!(
            minify_sql("select /*+  INDEX(t i) */ a\nfrom t"),
            "select /*+  INDEX(t i) */ a from t"
        );
        assert_eq!(minify_sql("select 1 --\nfrom t"), "select 1 from t");
        assert_eq!(minify_sql("select 1 -- last"), "select 1 /* last */");
        // Arithmetic and JSON operators are not comments.
        assert_eq!(
            minify_sql("select a - b / c,  d->>'k'\nfrom t"),
            "select a - b / c, d->>'k' from t"
        );
        assert_eq!(minify_sql("  \n "), "");
    }

    /// Where the dialects disagree about what a piece of text is, the
    /// minifier leaves it - and its line break - as written.
    #[test]
    fn minified_sql_means_what_the_original_meant_in_every_dialect() {
        // A comment that holds a comment mark cannot be made a block
        // comment: PostgreSQL and T-SQL nest them. It keeps its line.
        assert_eq!(
            minify_sql("select 1 -- see /* x\nfrom t"),
            "select 1 -- see /* x\nfrom t"
        );
        assert_eq!(
            minify_sql("select 1 -- a */ b\nfrom  t"),
            "select 1 -- a */ b\nfrom t"
        );
        // `1--2` is arithmetic in MySQL and a comment elsewhere.
        assert_eq!(minify_sql("select 1--2\nfrom  t"), "select 1--2\nfrom t");
        // A `#` is a comment in MySQL, an operator or a temporary table
        // elsewhere: its line keeps its break.
        assert_eq!(
            minify_sql("select 1 # note\nfrom   t\nwhere  x"),
            "select 1 # note\nfrom t where x"
        );
        assert_eq!(
            minify_sql("select *\nfrom   #tmp\nwhere  x"),
            "select * from #tmp\nwhere x"
        );
        // A backslash before a quote ends the string in MySQL and not in
        // standard SQL: from that string on nothing is touched.
        let path = "SELECT  1,\n 'C:\\temp\\' AS d,  'a  b' AS x";
        assert_eq!(
            minify_sql(path),
            "SELECT 1, 'C:\\temp\\' AS d,  'a  b' AS x"
        );
        let dashes = "SELECT 'C:\\', 'x -- y'\nFROM   t";
        assert_eq!(minify_sql(dashes), dashes);
        // A string that never closes is left alone too.
        assert_eq!(
            minify_sql("select  'open\n  and  on"),
            "select 'open\n  and  on"
        );
        // PostgreSQL's dollar quotes are strings.
        assert_eq!(
            minify_sql("select  $$a  b--c$$,  $fn$it's  x$fn$,  'a  b'\nfrom t"),
            "select $$a  b--c$$, $fn$it's  x$fn$, 'a  b' from t"
        );
        // A parameter and a lone dollar are not.
        assert_eq!(
            minify_sql("select  $1,  $2\nfrom t"),
            "select $1, $2 from t"
        );
        // T-SQL's bracketed names, and an array's index, are kept whole.
        assert_eq!(
            minify_sql("select  [my  col], [a--b], [x]]y]\nfrom   t"),
            "select [my  col], [a--b], [x]]y] from t"
        );
        assert_eq!(minify_sql("select arr[1]\nfrom t"), "select arr[1] from t");
        // A batch separator and a meta-command keep a line of their own.
        assert_eq!(
            minify_sql("select  1\nGO\nselect  2\n  go  \nselect 3"),
            "select 1\nGO\nselect 2\ngo\nselect 3"
        );
        assert_eq!(
            minify_sql("\\c  mydb\nselect  1;\nDELIMITER  //\nselect 2"),
            "\\c  mydb\nselect 1;\nDELIMITER  //\nselect 2"
        );
        // Nested block comments are kept whole, and an open one to the end.
        assert_eq!(
            minify_sql("select /* a /* b */  c */  1"),
            "select /* a /* b */  c */ 1"
        );
        assert_eq!(
            minify_sql("select 1 /* open  \n on"),
            "select 1 /* open  \n on"
        );
    }

    #[test]
    fn a_message_starts_with_a_capital() {
        assert_eq!(sentence("purged “q”"), "Purged “q”");
        assert_eq!(sentence(""), "");
    }

    #[test]
    fn json_is_reindented_and_minified() {
        assert_eq!(
            pretty_json(r#"{"b":1,"a":[1,2]}"#).unwrap(),
            "{\n  \"b\": 1,\n  \"a\": [\n    1,\n    2\n  ]\n}",
            "keys stay in the author's order, not sorted"
        );
        assert_eq!(minify_json("{\n \"a\" : 1 \n}").unwrap(), r#"{"a":1}"#);
        assert!(pretty_json("not json").is_none());
    }

    #[test]
    fn json_layout_keeps_strings_and_empty_containers_intact() {
        let src = r#"{"msg":"a, b: {x} \" end","empty":{},"none":[],"n":1.50}"#;
        let out = pretty_json(src).unwrap();
        assert!(out.contains(r#""msg": "a, b: {x} \" end""#), "{out}");
        assert!(out.contains(r#""empty": {}"#), "{out}");
        assert!(out.contains(r#""none": []"#), "{out}");
        assert!(
            out.contains("\"n\": 1.50"),
            "numbers are not rewritten: {out}"
        );
        // Re-indenting an already pretty document changes nothing.
        assert_eq!(pretty_json(&out).unwrap(), out);
        assert_eq!(minify_json(&out).unwrap(), minify_json(src).unwrap());
    }

    #[test]
    fn xml_nests_and_keeps_short_text_inline() {
        let src = r#"<?xml version="1.0"?><order id="7"><item><name>Widget</name><qty>2</qty></item><note/></order>"#;
        assert_eq!(
            pretty_xml(src).unwrap(),
            "<?xml version=\"1.0\"?>\n<order id=\"7\">\n  <item>\n    <name>Widget</name>\n    <qty>2</qty>\n  </item>\n  <note/>\n</order>"
        );
    }

    #[test]
    fn xml_keeps_comments_and_cdata_whole() {
        let src = "<a><!-- a > b --><b><![CDATA[x > y]]></b></a>";
        assert_eq!(
            pretty_xml(src).unwrap(),
            "<a>\n  <!-- a > b -->\n  <b>\n    <![CDATA[x > y]]>\n  </b>\n</a>"
        );
    }

    #[test]
    fn malformed_markup_is_left_alone() {
        assert!(pretty_xml("<a><b></a></b>").is_none(), "crossed tags");
        assert!(pretty_xml("<a><b></b>").is_none(), "unclosed");
        assert!(pretty_xml("plain text").is_none());
        assert!(pretty_xml("<a").is_none(), "unterminated tag");
    }

    #[test]
    fn auto_picks_the_format_and_skips_no_op() {
        assert!(pretty_auto(r#"{"a":1}"#).is_some());
        assert!(pretty_auto("<a><b>1</b></a>").is_some());
        assert!(pretty_auto("").is_none());
        assert!(pretty_auto("hello").is_none());
        // Already pretty: nothing to do.
        let pretty = pretty_json(r#"{"a":1}"#).unwrap();
        assert!(pretty_auto(&pretty).is_none());
        assert_eq!(pretty_as("<a>1</a>", "xml"), None, "already one line");
        assert!(pretty_as(r#"{"a":[1]}"#, "json").is_some());
    }
}
