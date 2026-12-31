//! Tree-sitter highlighting (editor.md §4.4, ADR-043): the tree of the whole
//! text, parsed again from the last one after an edit, and asked for the
//! colours of the lines in sight only.

use std::ops::{ControlFlow, Range};
use std::sync::OnceLock;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use egui::Color32;
use ropey::Rope;
use syntect::highlighting::{FontStyle, Highlighter, Style};
use syntect::parsing::Scope;
use tree_sitter::{
    InputEdit, Language as TsLanguage, Node, ParseOptions, Parser, Point, Query, QueryCursor,
    StreamingIterator, Tree,
};
use tree_sitter_language::LanguageFn;

use crate::buffer::Buffer;
use crate::fold;
use crate::highlight::{self, Colours, LineHighlighter, MAX_HIGHLIGHT_LINE, Span};
use crate::languages::Language;

/// What a parse may take of a frame; a longer one goes on in a thread.
const FRAME_BUDGET: Duration = Duration::from_millis(4);
/// A larger file keeps `syntect`: its tree would take many times its size.
const MAX_TREE_BYTES: usize = 16 * 1024 * 1024;
/// How many lines are coloured at once: asking per line starts at the root
/// each time.
const LINES_AT_ONCE: usize = 64;

/// A grammar as its crate gives it.
struct Source {
    token: &'static str,
    language: LanguageFn,
    /// The queries, the later one winning where two name the same text.
    queries: &'static [&'static str],
    /// The kinds of node whose text is another language, by its token.
    inside: &'static [(&'static str, &'static str)],
}

/// A grammar ready to use.
struct Grammar {
    language: TsLanguage,
    query: Query,
    /// Per capture of the query, the theme's scope; `None` has no colour.
    scopes: Vec<Option<Scope>>,
    inside: &'static [(&'static str, &'static str)],
}

// Added after a grammar's own query, whose more general rule comes last and
// would win, or which has no name for a key.
const RUST_CONSTANTS: &str = r#"((identifier) @constant (#match? @constant "^[A-Z][A-Z\\d_]+$"))"#;
const PYTHON_METHODS: &str =
    "(call function: (attribute attribute: (identifier) @function.method))";
const GO_METHODS: &str = "(method_declaration name: (field_identifier) @function.method)
    (call_expression function: (selector_expression field: (field_identifier) @function.method))";
const JSON_KEYS: &str = "(pair key: (string) @string.special.key)";
const YAML_KEYS: &str = "(block_mapping_pair key: (_) @string.special.key)
    (flow_mapping (_ key: (_) @string.special.key))";
const HTML_QUOTES: &str = "(quoted_attribute_value) @string";
const TOML_KEYS: &str = "(pair [(bare_key) (quoted_key)] @string.special.key)
    (pair (dotted_key [(bare_key) (quoted_key)] @string.special.key))";

static SOURCES: [Source; 14] = [
    source(
        "rs",
        tree_sitter_rust::LANGUAGE,
        &[tree_sitter_rust::HIGHLIGHTS_QUERY, RUST_CONSTANTS],
    ),
    source(
        "java",
        tree_sitter_java::LANGUAGE,
        &[tree_sitter_java::HIGHLIGHTS_QUERY],
    ),
    source(
        "js",
        tree_sitter_javascript::LANGUAGE,
        &[
            tree_sitter_javascript::HIGHLIGHT_QUERY,
            tree_sitter_javascript::JSX_HIGHLIGHT_QUERY,
        ],
    ),
    source(
        "ts",
        tree_sitter_typescript::LANGUAGE_TYPESCRIPT,
        &[
            tree_sitter_javascript::HIGHLIGHT_QUERY,
            tree_sitter_typescript::HIGHLIGHTS_QUERY,
        ],
    ),
    source(
        "tsx",
        tree_sitter_typescript::LANGUAGE_TSX,
        &[
            tree_sitter_javascript::HIGHLIGHT_QUERY,
            tree_sitter_javascript::JSX_HIGHLIGHT_QUERY,
            tree_sitter_typescript::HIGHLIGHTS_QUERY,
        ],
    ),
    source(
        "py",
        tree_sitter_python::LANGUAGE,
        &[tree_sitter_python::HIGHLIGHTS_QUERY, PYTHON_METHODS],
    ),
    source(
        "go",
        tree_sitter_go::LANGUAGE,
        &[tree_sitter_go::HIGHLIGHTS_QUERY, GO_METHODS],
    ),
    source(
        "sql",
        tree_sitter_sequel::LANGUAGE,
        &[tree_sitter_sequel::HIGHLIGHTS_QUERY],
    ),
    source(
        "json",
        tree_sitter_json::LANGUAGE,
        &[tree_sitter_json::HIGHLIGHTS_QUERY, JSON_KEYS],
    ),
    source(
        "yaml",
        tree_sitter_yaml::LANGUAGE,
        &[tree_sitter_yaml::HIGHLIGHTS_QUERY, YAML_KEYS],
    ),
    source(
        "toml",
        tree_sitter_toml_ng::LANGUAGE,
        &[tree_sitter_toml_ng::HIGHLIGHTS_QUERY, TOML_KEYS],
    ),
    Source {
        token: "html",
        language: tree_sitter_html::LANGUAGE,
        queries: &[tree_sitter_html::HIGHLIGHTS_QUERY, HTML_QUOTES],
        inside: &[("script_element", "js"), ("style_element", "css")],
    },
    source(
        "css",
        tree_sitter_css::LANGUAGE,
        &[tree_sitter_css::HIGHLIGHTS_QUERY],
    ),
    source(
        "sh",
        tree_sitter_bash::LANGUAGE,
        &[tree_sitter_bash::HIGHLIGHT_QUERY],
    ),
];

static GRAMMARS: [OnceLock<Option<Grammar>>; SOURCES.len()] =
    [const { OnceLock::new() }; SOURCES.len()];

const fn source(
    token: &'static str,
    language: LanguageFn,
    queries: &'static [&'static str],
) -> Source {
    Source {
        token,
        language,
        queries,
        inside: &[],
    }
}

fn index_of(token: &str) -> Option<usize> {
    SOURCES.iter().position(|s| s.token == token)
}

/// The grammar, made on first use: compiling a query takes longer than a
/// frame, so the UI thread asks [`GRAMMARS`] whether it is there instead.
fn grammar(index: usize) -> Option<&'static Grammar> {
    GRAMMARS[index]
        .get_or_init(|| {
            let source = &SOURCES[index];
            let language = TsLanguage::new(source.language);
            // The tests open every grammar, so this is a build that passed.
            let query = Query::new(&language, &source.queries.join("\n")).ok()?;
            let scopes = query.capture_names().iter().map(|n| scope_of(n)).collect();
            Some(Grammar {
                language,
                query,
                scopes,
                inside: source.inside,
            })
        })
        .as_ref()
}

/// The scope of the bundled themes that a capture is drawn as. The longest
/// beginning counts: `string.special.key`, else `string`.
fn scope_of(capture: &str) -> Option<Scope> {
    const SCOPES: [(&str, &str); 38] = [
        ("attribute", "entity.other.attribute-name"),
        ("boolean", "constant.language"),
        ("charset", "keyword.control"),
        ("comment", "comment"),
        ("conditional", "keyword.control"),
        ("constant", "constant"),
        ("constant.builtin", "constant.language"),
        ("constructor", "support.class"),
        ("escape", "constant.character.escape"),
        ("field", "variable.other.member"),
        ("float", "constant.numeric"),
        ("function", "entity.name.function"),
        ("function.builtin", "support.function"),
        ("function.macro", "support.function"),
        ("import", "keyword.control"),
        ("keyframes", "keyword.control"),
        ("keyword", "keyword.control"),
        // Words such as SQL's AND.
        ("keyword.operator", "keyword.control"),
        ("label", "entity.name.label"),
        ("media", "keyword.control"),
        ("namespace", "entity.name.namespace"),
        ("number", "constant.numeric"),
        ("operator", "keyword.operator"),
        ("parameter", "variable.parameter"),
        ("property", "variable.other.member"),
        ("punctuation", "punctuation"),
        ("storageclass", "storage.modifier"),
        ("string", "string"),
        ("string.escape", "constant.character.escape"),
        ("string.special", "string.regexp"),
        ("string.special.key", "entity.name.tag"),
        ("supports", "keyword.control"),
        ("tag", "entity.name.tag"),
        ("type", "support.class"),
        ("type.builtin", "storage.type"),
        ("type.qualifier", "storage.modifier"),
        ("variable.builtin", "variable.language"),
        ("variable.parameter", "variable.parameter"),
    ];
    let mut name = capture;
    loop {
        if let Some((_, scope)) = SCOPES.iter().find(|(n, _)| *n == name) {
            return Scope::new(scope).ok();
        }
        name = name.rsplit_once('.')?.0;
    }
}

/// One language's tree over the text, or over parts of it.
struct Layer {
    grammar: &'static Grammar,
    tree: Tree,
}

struct Parsed {
    text: Rope,
    layers: Vec<Layer>,
}

pub(crate) struct TreeHighlighter {
    index: usize,
    dark: bool,
    /// The text the trees stand for: they were made from it, or moved to it
    /// by the edits since (`stale`).
    text: Rope,
    layers: Vec<Layer>,
    stale: bool,
    version: Option<u64>,
    /// A parse that did not end within a frame.
    job: Option<Receiver<Option<Parsed>>>,
    cache: Vec<Option<Vec<Span>>>,
    /// Counts the parses that ended.
    parses: u64,
    /// What to draw again when that parse is done.
    window: Option<(egui::Context, egui::ViewportId)>,
    /// For a text too large for a tree.
    large: LineHighlighter,
}

impl TreeHighlighter {
    /// `None` for a language without a grammar.
    pub(crate) fn new(lang: &Language, dark: bool) -> Option<Self> {
        Some(Self {
            index: index_of(lang.syntax_token)?,
            dark,
            text: Rope::new(),
            layers: Vec::new(),
            stale: true,
            version: None,
            job: None,
            cache: Vec::new(),
            parses: 0,
            window: None,
            large: LineHighlighter::new(lang, dark),
        })
    }

    /// Bring the trees to the buffer's text, or as near as a frame allows.
    fn sync(&mut self, buf: &Buffer) {
        if self.version != Some(buf.version()) {
            self.version = Some(buf.version());
            if let Some(edit) = edit_between(&self.text, buf.rope()) {
                for layer in &mut self.layers {
                    layer.tree.edit(&edit);
                }
                self.move_cache(&edit, buf.rope());
                self.text = buf.rope().clone();
                self.stale = true;
            }
        }
        if let Some(job) = &self.job {
            match job.try_recv() {
                Err(TryRecvError::Empty) => return,
                Ok(Some(done)) => {
                    self.job = None;
                    self.parses += 1;
                    self.layers = done.layers;
                    self.cache.clear();
                    self.stale = false;
                    if let Some(edit) = edit_between(&done.text, &self.text) {
                        for layer in &mut self.layers {
                            layer.tree.edit(&edit);
                        }
                        self.stale = true;
                    }
                }
                // No grammar, or the thread is gone: nothing more to try.
                Ok(None) | Err(TryRecvError::Disconnected) => {
                    self.job = None;
                    self.stale = false;
                }
            }
        }
        if self.stale {
            self.parse();
        }
    }

    fn parse(&mut self) {
        self.stale = false;
        let old = self.layers.first().map(|l| l.tree.clone());
        if let Some(Some(grammar)) = GRAMMARS[self.index].get()
            && grammar
                .inside
                .iter()
                .all(|(_, t)| index_of(t).is_some_and(|i| GRAMMARS[i].get().is_some()))
        {
            let until = Instant::now() + FRAME_BUDGET;
            if let Some(layers) = parse(grammar, &self.text, old.as_ref(), Some(until)) {
                self.take_over(layers);
                return;
            }
        }
        let (send, receive) = std::sync::mpsc::channel();
        let (index, text) = (self.index, self.text.clone());
        let window = self.window.clone();
        std::thread::spawn(move || {
            let done = grammar(index).and_then(|g| {
                let layers = parse(g, &text, old.as_ref(), None)?;
                Some(Parsed { text, layers })
            });
            // The view may be closed by now.
            let _ = send.send(done);
            if let Some((ctx, id)) = window {
                ctx.request_repaint_of(id);
            }
        });
        self.job = Some(receive);
    }

    /// The new trees of the same text: only the lines they say otherwise
    /// about are coloured again.
    fn take_over(&mut self, layers: Vec<Layer>) {
        match (&self.layers[..], &layers[..]) {
            ([old], [new]) => {
                let changed: Vec<_> = old.tree.changed_ranges(&new.tree).collect();
                for r in changed {
                    let end = r.end_byte.min(self.text.len_bytes());
                    let first = self.text.byte_to_line(r.start_byte.min(end));
                    let last = self.text.byte_to_line(end);
                    for line in first..=last.min(self.cache.len().saturating_sub(1)) {
                        if let Some(c) = self.cache.get_mut(line) {
                            *c = None;
                        }
                    }
                }
            }
            _ => self.cache.clear(),
        }
        self.layers = layers;
        self.parses += 1;
    }

    /// Forget the edited lines' colours and move those after them.
    fn move_cache(&mut self, edit: &InputEdit, new: &Rope) {
        let first = self.text.byte_to_line(edit.start_byte);
        let old_last = self.text.byte_to_line(edit.old_end_byte);
        let new_last = new.byte_to_line(edit.new_end_byte);
        if first < self.cache.len() {
            let end = (old_last + 1).min(self.cache.len());
            self.cache
                .splice(first..end, (first..=new_last).map(|_| None));
        }
    }

    /// Colour the lines from `first` on that have none yet.
    fn colour(&mut self, first: usize) {
        let last = (first + LINES_AT_ONCE).min(self.text.len_lines());
        if self.cache.len() < last {
            self.cache.resize(last, None);
        }
        let theme = highlight::theme(self.dark);
        let themes = Highlighter::new(theme);
        let plain = themes.get_default();
        // Per line, its first byte and a style for each of its bytes.
        let mut lines: Vec<Option<(usize, Vec<Style>)>> = (first..last)
            .map(|l| {
                let line = self.text.line(l);
                (line.len_chars() <= MAX_HIGHLIGHT_LINE)
                    .then(|| (self.text.line_to_byte(l), vec![plain; line.len_bytes()]))
            })
            .collect();
        let range = self.text.line_to_byte(first)..self.text.line_to_byte(last);
        for layer in &self.layers {
            let mut marks = marks(layer, &self.text, range.clone());
            // The outer first, so what is inside it is drawn over it; for
            // the same text the later rule.
            marks.sort_by_key(|(r, pattern, _)| (r.start, std::cmp::Reverse(r.end), *pattern));
            let styles: Vec<Option<Style>> = layer
                .grammar
                .scopes
                .iter()
                .map(|s| s.map(|s| themes.style_for_stack(&[s])))
                .collect();
            for (r, _, capture) in marks {
                let Some(style) = styles[capture] else {
                    continue;
                };
                let from = self.text.byte_to_line(r.start.max(range.start));
                let to = self.text.byte_to_line(r.end.min(range.end));
                for (start, bytes) in lines[from.max(first) - first..]
                    .iter_mut()
                    .take(to + 1 - from.max(first))
                    .flatten()
                {
                    let a = r.start.saturating_sub(*start).min(bytes.len());
                    let b = r.end.saturating_sub(*start).min(bytes.len());
                    bytes[a..b].fill(style);
                }
            }
        }
        for (i, line) in lines.into_iter().enumerate() {
            self.cache[first + i] = Some(line.map_or_else(Vec::new, |(_, styles)| {
                spans(&self.text.line(first + i).to_string(), &styles)
            }));
        }
    }
}

impl Colours for TreeHighlighter {
    fn spans(&mut self, buf: &Buffer, line: usize) -> Vec<Span> {
        if buf.rope().len_bytes() > MAX_TREE_BYTES {
            return self.large.spans(buf, line);
        }
        self.sync(buf);
        if self.layers.is_empty() || line >= self.text.len_lines() {
            return Vec::new();
        }
        if self.cache.get(line).is_none_or(Option::is_none) {
            self.colour(line);
        }
        self.cache[line].clone().unwrap_or_default()
    }

    fn set_dark(&mut self, dark: bool) {
        if self.dark != dark {
            self.dark = dark;
            self.cache.clear();
        }
        self.large.set_dark(dark);
    }

    // The text is compared with the last one, so an edit need not be told.
    fn invalidate_from(&mut self, line: usize) {
        self.large.invalidate_from(line);
    }

    fn invalidate_all(&mut self) {
        self.large.invalidate_all();
    }

    fn folds(&mut self, buf: &Buffer, lines: &Range<usize>) -> Option<Vec<(usize, usize)>> {
        if buf.rope().len_bytes() > MAX_TREE_BYTES {
            return None;
        }
        self.sync(buf);
        if self.layers.is_empty() {
            return None;
        }
        let all = self
            .layers
            .iter()
            .flat_map(|l| fold::tree_ranges(l.tree.root_node(), &self.text, lines))
            .collect();
        Some(fold::longest(all))
    }

    fn tests(&mut self, buf: &Buffer) -> Vec<crate::TestMark> {
        if buf.rope().len_bytes() > MAX_TREE_BYTES {
            return Vec::new();
        }
        self.sync(buf);
        let token = SOURCES[self.index].token;
        self.layers.first().map_or_else(Vec::new, |l| {
            crate::tests_in::find(token, l.tree.root_node(), &self.text)
        })
    }

    #[cfg(test)]
    fn parsing(&self) -> bool {
        self.job.is_some()
    }

    fn stamp(&self) -> u64 {
        self.parses
    }

    fn wake(&mut self, ctx: &egui::Context) {
        self.window = Some((ctx.clone(), ctx.viewport_id()));
    }
}

/// Parse the text, and what is in another language inside it. `None` when it
/// was not done in time.
fn parse(
    grammar: &'static Grammar,
    text: &Rope,
    old: Option<&Tree>,
    until: Option<Instant>,
) -> Option<Vec<Layer>> {
    let tree = parse_one(grammar, text, old, &[], until)?;
    let mut layers = vec![Layer { grammar, tree }];
    for (kind, token) in grammar.inside {
        let mut ranges = Vec::new();
        raw_texts(layers[0].tree.root_node(), kind, &mut ranges, until)?;
        if ranges.is_empty() {
            continue;
        }
        if let Some(inner) = index_of(token).and_then(self::grammar) {
            layers.push(Layer {
                grammar: inner,
                tree: parse_one(inner, text, None, &ranges, until)?,
            });
        }
    }
    Some(layers)
}

fn parse_one(
    grammar: &Grammar,
    text: &Rope,
    old: Option<&Tree>,
    ranges: &[tree_sitter::Range],
    until: Option<Instant>,
) -> Option<Tree> {
    let mut parser = Parser::new();
    parser.set_language(&grammar.language).ok()?;
    parser.set_included_ranges(ranges).ok()?;
    let mut late = |_: &tree_sitter::ParseState| match until {
        Some(t) if Instant::now() > t => ControlFlow::Break(()),
        _ => ControlFlow::Continue(()),
    };
    parser.parse_with_options(
        &mut |byte, _| {
            if byte >= text.len_bytes() {
                return &[][..];
            }
            let (chunk, start, _, _) = text.chunk_at_byte(byte);
            &chunk.as_bytes()[byte - start..]
        },
        old,
        Some(ParseOptions::new().progress_callback(&mut late)),
    )
}

/// The text of every `<script>` or `<style>` under `node`; `None` when it
/// was not done in time.
fn raw_texts(
    node: Node<'_>,
    kind: &str,
    out: &mut Vec<tree_sitter::Range>,
    until: Option<Instant>,
) -> Option<()> {
    let mut cursor = node.walk();
    let mut stack = vec![node];
    while let Some(n) = stack.pop() {
        if until.is_some_and(|t| Instant::now() > t) {
            return None;
        }
        for child in n.children(&mut cursor) {
            if n.kind() == kind && child.kind() == "raw_text" {
                out.push(child.range());
            } else {
                stack.push(child);
            }
        }
    }
    out.sort_by_key(|r| r.start_byte);
    Some(())
}

/// What the query names in `range`: the text, the rule and the capture.
fn marks(layer: &Layer, text: &Rope, range: Range<usize>) -> Vec<(Range<usize>, usize, usize)> {
    let mut out = Vec::new();
    let mut cursor = QueryCursor::new();
    cursor.set_byte_range(range.clone());
    let read = |n: Node<'_>| {
        let end = n.end_byte().min(text.len_bytes());
        text.byte_slice(n.start_byte().min(end)..end)
            .chunks()
            .map(str::as_bytes)
    };
    let mut matches = cursor.matches(&layer.grammar.query, layer.tree.root_node(), read);
    while let Some(m) = matches.next() {
        for c in m.captures() {
            let at = c.node.byte_range();
            // A match in range can name a thing that is not.
            if at.start < range.end && at.end > range.start {
                out.push((at, m.pattern_index, c.index as usize));
            }
        }
    }
    out
}

/// Runs of one style, in chars; the line break is left out.
fn spans(line: &str, styles: &[Style]) -> Vec<Span> {
    let line = line.trim_end_matches(['\n', '\r']);
    let mut out: Vec<Span> = Vec::new();
    let mut last: Option<Style> = None;
    for (col, (byte, _)) in line.char_indices().enumerate() {
        let style = styles[byte];
        match out.last_mut() {
            Some(span) if last == Some(style) => span.end = col + 1,
            _ => out.push(Span {
                start: col,
                end: col + 1,
                fg: Color32::from_rgb(style.foreground.r, style.foreground.g, style.foreground.b),
                bold: style.font_style.contains(FontStyle::BOLD),
                italic: style.font_style.contains(FontStyle::ITALIC),
                underline: style.font_style.contains(FontStyle::UNDERLINE),
            }),
        }
        last = Some(style);
    }
    out
}

/// The one stretch in which two texts differ; `None` when they are the same.
fn edit_between(old: &Rope, new: &Rope) -> Option<InputEdit> {
    let (a, b) = (old.len_bytes(), new.len_bytes());
    let start = same(old.chunks(), new.chunks(), false);
    if start == a && start == b {
        return None;
    }
    let (from_old, from_new) = (old.chunks_at_byte(a).0, new.chunks_at_byte(b).0);
    let tail = same(from_old.reversed(), from_new.reversed(), true).min(a.min(b) - start);
    let point = |text: &Rope, byte: usize| {
        let row = text.byte_to_line(byte);
        Point::new(row, byte - text.line_to_byte(row))
    };
    Some(InputEdit {
        start_byte: start,
        old_end_byte: a - tail,
        new_end_byte: b - tail,
        start_position: point(old, start),
        old_end_position: point(old, a - tail),
        new_end_position: point(new, b - tail),
    })
}

/// How many bytes two texts share, from their beginning or from their end.
fn same<'a>(
    mut a: impl Iterator<Item = &'a str>,
    mut b: impl Iterator<Item = &'a str>,
    backwards: bool,
) -> usize {
    let (mut x, mut y): (&[u8], &[u8]) = (&[], &[]);
    let mut n = 0;
    loop {
        while x.is_empty() {
            match a.next() {
                Some(c) => x = c.as_bytes(),
                None => return n,
            }
        }
        while y.is_empty() {
            match b.next() {
                Some(c) => y = c.as_bytes(),
                None => return n,
            }
        }
        let len = x.len().min(y.len());
        let ((x_here, x_rest), (y_here, y_rest)) = if backwards {
            let ((xr, xh), (yr, yh)) = (x.split_at(x.len() - len), y.split_at(y.len() - len));
            ((xh, xr), (yh, yr))
        } else {
            (x.split_at(len), y.split_at(len))
        };
        if x_here != y_here {
            let mut pairs = x_here.iter().zip(y_here);
            return n + if backwards {
                pairs.rev().take_while(|(p, q)| p == q).count()
            } else {
                pairs.position(|(p, q)| p != q).unwrap_or(len)
            };
        }
        n += len;
        (x, y) = (x_rest, y_rest);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer::{Edit, EditKind};
    use crate::languages;

    fn highlighter(name: &str) -> TreeHighlighter {
        TreeHighlighter::new(&languages::detect(name), true).expect("a grammar")
    }

    /// The line's spans once no parse is under way.
    fn settled(h: &mut TreeHighlighter, buf: &Buffer, line: usize) -> Vec<Span> {
        let until = Instant::now() + Duration::from_secs(60);
        loop {
            let spans = h.spans(buf, line);
            if !h.job.is_some() {
                return spans;
            }
            assert!(Instant::now() < until, "the parse never ended");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn all(h: &mut TreeHighlighter, buf: &Buffer) -> Vec<Vec<Span>> {
        (0..buf.len_lines()).map(|l| settled(h, buf, l)).collect()
    }

    fn replace(buf: &mut Buffer, pos: usize, removed: &str, inserted: &str) {
        let edit = Edit {
            pos,
            removed: removed.into(),
            inserted: inserted.into(),
        };
        buf.apply(vec![edit], EditKind::Other, vec![], vec![]);
    }

    /// The colour of the first place `word` is in the text.
    fn colour_of(h: &mut TreeHighlighter, buf: &Buffer, word: &str) -> Color32 {
        let text = buf.text();
        let at = text[..text.find(word).expect(word)].chars().count();
        let (line, col) = buf.char_to_line_col(at);
        settled(h, buf, line)
            .iter()
            .find(|s| s.start <= col && col < s.end)
            .unwrap_or_else(|| panic!("{word} has no colour"))
            .fg
    }

    fn plain(dark: bool) -> Color32 {
        let c = highlight::theme(dark)
            .settings
            .foreground
            .expect("a colour");
        Color32::from_rgb(c.r, c.g, c.b)
    }

    #[test]
    fn functions_types_and_keys_are_told_apart() {
        for dark in [true, false] {
            let colour = |name: &str, text: &str, word: &str| {
                let mut h = highlighter(name);
                h.set_dark(dark);
                colour_of(&mut h, &Buffer::from_text(text), word)
            };
            let go = "package a\nfunc (o *Order) Print() { fmt.Println(o.ID) }\n";
            let function = colour("a.rs", "fn main() {}\n", "main");
            assert_eq!(colour("a.go", go, "Print("), function, "dark {dark}");
            assert_eq!(colour("a.go", go, "Println"), function, "dark {dark}");
            assert_eq!(colour("a.py", "o.save(1)\n", "save"), function);
            let constant = colour("a.java", "class A { int x = MAX_ID; }\n", "MAX_ID");
            assert_eq!(
                colour("a.rs", "const MAX_ID: u8 = 1;\n", "MAX_ID"),
                constant
            );
            let class = colour("a.rs", "struct Order;\n", "Order");
            assert_eq!(colour("a.go", go, "Order"), class);
            assert!(class != plain(dark) && class != function, "dark {dark}");
            let key = colour("a.json", "{\"key\": 1}\n", "\"key\"");
            assert_eq!(colour("a.yaml", "key: 1\n", "key"), key);
            assert_eq!(colour("a.toml", "[t]\nkey = 1\n", "key"), key);
        }
    }

    /// Of each language a file name, a text, and in it a keyword (a key or a
    /// tag, where the language has none), a string and a comment.
    const SAMPLES: [(&str, &str, [&str; 3]); 14] = [
        (
            "a.rs",
            "// note\nfn main() { let s = \"text\"; }\n",
            ["fn", "\"text\"", "// note"],
        ),
        (
            "A.java",
            "// note\nclass A { String s = \"text\"; }\n",
            ["class", "\"text\"", "// note"],
        ),
        (
            "a.js",
            "// note\nconst s = \"text\";\n",
            ["const", "\"text\"", "// note"],
        ),
        (
            "a.ts",
            "// note\ninterface A { s: \"text\" }\n",
            ["interface", "\"text\"", "// note"],
        ),
        (
            "a.tsx",
            "// note\nconst s = <a href=\"text\">x</a>;\n",
            ["const", "\"text\"", "// note"],
        ),
        (
            "a.py",
            "# note\ndef f():\n    return 'text'\n",
            ["def", "'text'", "# note"],
        ),
        (
            "a.go",
            "// note\npackage a\nvar s = \"text\"\n",
            ["package", "\"text\"", "// note"],
        ),
        (
            "a.sql",
            "-- note\nSELECT a FROM t WHERE b = 'text';\n",
            ["SELECT", "'text'", "-- note"],
        ),
        (
            "a.json",
            "// note\n{\"key\": \"text\"}\n",
            ["\"key\"", "\"text\"", "// note"],
        ),
        (
            "a.yaml",
            "# note\nkey: \"text\"\n",
            ["key", "\"text\"", "# note"],
        ),
        (
            "a.toml",
            "# note\nkey = \"text\"\n",
            ["key", "\"text\"", "# note"],
        ),
        (
            "a.html",
            "<!-- note -->\n<p class=\"text\">x</p>\n",
            ["p ", "\"text\"", "<!-- note"],
        ),
        (
            "a.css",
            "/* note */\n@media print { a { b: \"text\"; } }\n",
            ["@media", "\"text\"", "/* note"],
        ),
        (
            "a.sh",
            "# note\nif true; then echo \"text\"; fi\n",
            ["if", "\"text\"", "# note"],
        ),
    ];

    #[test]
    fn every_grammar_colours_a_keyword_a_string_and_a_comment() {
        assert_eq!(SAMPLES.len(), SOURCES.len());
        for (name, text, words) in SAMPLES {
            for dark in [true, false] {
                let buf = Buffer::from_text(text);
                let mut h = highlighter(name);
                h.set_dark(dark);
                let [k, s, c] = words.map(|w| colour_of(&mut h, &buf, w));
                let plain = plain(dark);
                for (a, b) in [(k, s), (s, c), (k, c), (k, plain), (s, plain), (c, plain)] {
                    assert_ne!(a, b, "{name}, dark {dark}: {k:?} {s:?} {c:?}");
                }
            }
        }
    }

    fn tests_of(name: &str, text: &str) -> Vec<(usize, String, bool)> {
        let buf = Buffer::from_text(text);
        let mut h = highlighter(name);
        settled(&mut h, &buf, 0);
        let found = h.tests(&buf).into_iter();
        found.map(|t| (t.line, t.name, t.group)).collect()
    }

    #[test]
    fn tests_are_found_in_rust() {
        let text = "\
fn helper() {}
#[test]
/// About it.
#[should_panic(expected = \"x\")]
fn top() { #[test] fn inner() {} }
#[testing] fn no() {}
#[test] const X: u8 = 1;
fn after() {}
#[cfg(test)]
mod tests {
    #[tokio::test(flavor = \"multi_thread\")]
    async fn waits() {}
    mod deep { #[test] fn down() {} }
    mod empty { fn x() {} }
}
mod elsewhere;
";
        let on = |line, name: &str, group| (line, name.to_string(), group);
        assert_eq!(
            tests_of("a.rs", text),
            [
                on(4, "top", false),
                on(9, "tests", true),
                on(11, "tests::waits", false),
                on(12, "tests::deep", true),
                on(12, "tests::deep::down", false),
            ]
        );
    }

    #[test]
    fn tests_are_found_in_java() {
        let text = "\
package com.shop;
import org.junit.jupiter.api.*;
class CartTest {
    @Test
    @DisplayName(\"adds\")
    void adds() {}
    @org.junit.jupiter.params.ParameterizedTest void many(int n) {}
    @BeforeEach void setUp() {}
    void helper() {}
    @Nested class WhenEmpty { @RepeatedTest(3) void stays() {} }
}
class Helper { void x() {} }
";
        let on = |line, name: &str, group| (line, name.to_string(), group);
        assert_eq!(
            tests_of("CartTest.java", text),
            [
                on(2, "com.shop.CartTest", true),
                on(5, "com.shop.CartTest#adds", false),
                on(6, "com.shop.CartTest#many", false),
                on(9, "com.shop.CartTest$WhenEmpty", true),
                on(9, "com.shop.CartTest$WhenEmpty#stays", false),
            ]
        );
        assert!(tests_of("a.py", "def test_x(): pass\n").is_empty());
    }

    /// A name no one has mapped would go uncoloured without a word.
    #[test]
    fn every_name_a_grammar_uses_is_known() {
        const UNCOLOURED: [&str; 4] = ["embedded", "spell", "tag.error", "variable"];
        for (i, source) in SOURCES.iter().enumerate() {
            let g = grammar(i).unwrap_or_else(|| panic!("{}: its query", source.token));
            for (name, scope) in g.query.capture_names().iter().zip(&g.scopes) {
                assert!(
                    scope.is_some() || UNCOLOURED.contains(name) || name.starts_with('_'),
                    "{}: {name}",
                    source.token
                );
            }
        }
    }

    #[test]
    fn a_script_and_a_style_in_html_have_their_own_colours() {
        let page = "<style>\n@media print { a { color: red } }\n</style>\n\
                    <script>\n// note\nconst s = 'text';\n</script>\n<p>const</p>\n";
        let buf = Buffer::from_text(page);
        let mut h = highlighter("a.html");
        let keyword = colour_of(&mut h, &buf, "const");
        assert_eq!(colour_of(&mut h, &buf, "@media"), keyword);
        assert_ne!(colour_of(&mut h, &buf, "// note"), keyword);
        assert_ne!(colour_of(&mut h, &buf, "'text'"), keyword);
        assert_ne!(settled(&mut h, &buf, 7)[3].fg, keyword, "outside a script");
    }

    /// What is kept and moved after an edit is what a fresh parse gives.
    #[test]
    fn edits_leave_the_colours_a_new_file_would_have() {
        let edits: [(&str, &str, &str); 9] = [
            ("let x", "", "// "),
            ("fn two", "", "/* "),
            ("/* ", "/* ", ""),
            ("\"é漢\"", "\"", ""),
            ("é漢\"", "", "\""),
            ("fn two", "fn two() {}\n", ""),
            ("let x", "", "a\nb\r\nc\n"),
            ("struct", "struct", "enum"),
            ("fn main", "fn main", "\n\nfn other"),
        ];
        let text = "struct A;\nfn main() {\n    let x = \"é漢\";\n    f(x, 1);\n}\n\
                    fn two() {}\nfn three() { let y = 'c'; }\n";
        let mut buf = Buffer::from_text(text);
        let mut h = highlighter("a.rs");
        all(&mut h, &buf);
        for (at, removed, inserted) in edits {
            let text = buf.text();
            let pos = text[..text.find(at).expect(at)].chars().count();
            replace(&mut buf, pos, removed, inserted);
            assert_eq!(
                all(&mut h, &buf),
                all(&mut highlighter("a.rs"), &buf),
                "after {removed:?} -> {inserted:?} at {at}"
            );
        }
    }

    #[test]
    fn an_edit_colours_only_what_it_changed_again() {
        let mut buf = Buffer::from_text(&"fn f() { let x = 1; }\n".repeat(60));
        let mut h = highlighter("a.rs");
        all(&mut h, &buf);
        let pos = buf.line_start(30) + 9;
        replace(&mut buf, pos, "", "let z = 2; ");
        h.sync(&buf);
        let again: Vec<usize> = (0..60).filter(|l| h.cache[*l].is_none()).collect();
        assert_eq!(again, [30]);
    }

    /// The first parse of a large file does not hold the frame, and a key
    /// pressed in it is coloured in the same frame.
    #[test]
    fn a_large_file_is_parsed_beside_the_frames() {
        let mut buf = Buffer::from_text(&"fn f() { let x = \"text\"; }\n".repeat(50_000));
        let mut h = highlighter("a.rs");
        assert!(h.spans(&buf, 0).is_empty() && h.job.is_some());
        assert!(!settled(&mut h, &buf, 49_999).is_empty());
        let pos = buf.line_start(25_000);
        replace(&mut buf, pos, "", "// ");
        let spans = settled(&mut h, &buf, 25_000);
        assert_eq!(spans.len(), 1, "a comment: {spans:?}");
    }

    /// Drawing can start anywhere, inside a thing that began above.
    #[test]
    fn a_line_asked_for_first_has_the_colours_it_has_in_turn() {
        for (name, text, _) in SAMPLES {
            let json = "{\n  \"a\": {\n    \"b\": [\n      1\n    ]\n  }\n}\n";
            let block = if name == "a.json" { json } else { text };
            let buf = Buffer::from_text(&format!("{}/*\n*/\n", block.repeat(30)));
            let in_turn = all(&mut highlighter(name), &buf);
            for line in (0..buf.len_lines()).rev() {
                let first = settled(&mut highlighter(name), &buf, line);
                assert_eq!(first, in_turn[line], "{name}, line {line}");
            }
        }
    }

    #[test]
    fn a_long_line_has_no_colours_and_the_next_has() {
        let long = format!(
            "let a = \"{}\";\nfn f() {{}}\n",
            "x".repeat(MAX_HIGHLIGHT_LINE)
        );
        let buf = Buffer::from_text(&long);
        let mut h = highlighter("a.rs");
        assert!(settled(&mut h, &buf, 0).is_empty());
        assert!(settled(&mut h, &buf, 1).len() > 1);
    }

    #[test]
    fn a_language_without_a_grammar_keeps_syntect() {
        for name in ["a.rb", "a.scss", "a.md", "a.txt"] {
            assert!(
                TreeHighlighter::new(&languages::detect(name), true).is_none(),
                "{name}"
            );
        }
        let buf = Buffer::from_text("def f\n  'text'\nend\n");
        let mut h = highlight::colours(&languages::detect("a.rb"), true);
        assert!(h.spans(&buf, 0).len() > 1);
    }

    #[test]
    fn what_differs_between_two_texts() {
        let edit = |a: &str, b: &str| {
            edit_between(&Rope::from_str(a), &Rope::from_str(b))
                .map(|e| (e.start_byte, e.old_end_byte, e.new_end_byte))
        };
        assert_eq!(edit("same", "same"), None);
        assert_eq!(edit("", "new"), Some((0, 0, 3)));
        assert_eq!(edit("aaa", "aa"), Some((2, 3, 2)));
        assert_eq!(edit("one two", "one 2 two"), Some((4, 4, 6)));
        let long = "0123456789\n".repeat(2_000);
        let mut other = long.clone();
        other.replace_range(9_000..9_005, "x");
        assert_eq!(edit(&long, &other), Some((9_000, 9_005, 9_001)));
    }
}
