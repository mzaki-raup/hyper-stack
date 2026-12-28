//! Language features through a language server (docs/tools/editor.md §11):
//! completion as you type, hover, diagnostics with a Problems panel, go to
//! definition, references, rename and formatting. One `Lsp` per editor tab
//! owns the servers its project needs (one process per server id and root)
//! and the state of the popups. Nothing here blocks: replies arrive on
//! channels drained once per frame.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use hs_core::Services;
use hs_core::tool::ToastLevel;
use hs_editor::Buffer;
use hs_editor::cursor::Cursors;
use hs_editor::view::{EditorResponse, EditorView, Squiggle, SquiggleLevel};
use hs_lsp::client::{Client, Event, RpcError, State};
use hs_lsp::registry::{Override, Resolved};
use hs_lsp::text::{self, Encoding, Lines};
use hs_lsp::types::{
    CompletionItem, CompletionResponse, Diagnostic, Hover, Position, Range, Severity, TextEdit,
};
use hs_ui::icons::ph;
use hs_ui::theme::Theme;
use hs_ui::tip::TipExt;
use serde_json::Value;

/// Edits are sent to the server this long after the last keystroke.
const SYNC_DEBOUNCE: Duration = Duration::from_millis(150);
/// The mouse must rest this long on a symbol before hover is asked.
const HOVER_DWELL: Duration = Duration::from_millis(550);
/// Rows shown in the completion list at once.
const COMPLETION_ROWS: usize = 10;
const MAX_ITEMS: usize = 300;
/// The most declarations of one file asked for their implementations.
const IMPL_MARKS_MAX: usize = 64;
/// The usages popup: rows in sight, rows at most, and a row's code text.
const USAGES_ROWS: usize = 10;
const USAGES_MAX: usize = 200;
const USAGE_TEXT_MAX: usize = 160;

/// A buffer as the protocol conversions see it.
pub struct BufLines<'a>(pub &'a Buffer);

impl Lines for BufLines<'_> {
    fn line_count(&self) -> usize {
        self.0.len_lines()
    }
    fn line(&self, n: usize) -> String {
        self.0
            .line_text(n)
            .trim_end_matches(['\r', '\n'])
            .to_string()
    }
    fn line_start_char(&self, n: usize) -> usize {
        self.0.line_start(n)
    }
}

/// What the tool must do after a frame of LSP work.
#[derive(Debug, Clone, PartialEq)]
pub enum LspAction {
    /// Open a file at a 0-based line and server column.
    GoTo {
        path: PathBuf,
        line: u32,
        col: u32,
        enc: Encoding,
    },
    /// Apply server edits to a file (open or on disk).
    ApplyEdits {
        path: PathBuf,
        edits: Vec<TextEdit>,
        enc: Encoding,
    },
    /// The server's answer to Format Document.
    Formatted {
        path: PathBuf,
        enc: Encoding,
        result: Result<Vec<TextEdit>, String>,
    },
    Toast(ToastLevel, String),
    /// Something was asked of this server before it was ready
    /// (BUG-0182): the user is told to wait.
    Starting(String),
    /// The Java server answered a request for a debug session
    /// (FEAT-0193): where its debug server listens and what to launch,
    /// or why not, as a sentence for the user.
    JavaDebug(Result<JavaLaunch, String>),
}

/// What a Java debug session is started with: the port the language
/// server's debug plugin listens on, and the `launch` arguments it
/// needs - the main class, its project and the class path, which only
/// the language server knows.
#[derive(Debug, Clone, PartialEq)]
pub struct JavaLaunch {
    pub port: u16,
    pub arguments: serde_json::Map<String, Value>,
}

/// Why a Java debug session could not be asked for at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JavaDebugError {
    /// No Java language server is running for the project yet.
    NoServer,
    /// The server runs without Microsoft's debug plugin.
    NoPlugin,
}

/// Why the Java server could not give a debug session.
#[derive(Debug)]
enum JavaDebugFail {
    NoMainClass,
    Server(String),
}

/// The main class to debug, with its project, from the server's answer
/// to `vscode.java.resolveMainClass`: the one named `want`, else the
/// first whose file is under `dir` (a module's folder).
fn pick_main_class(found: &Value, want: Option<&str>, dir: &Path) -> Option<(String, String)> {
    let norm = |p: &str| p.replace('\\', "/").to_lowercase();
    let dir = format!("{}/", norm(&dir.to_string_lossy()).trim_end_matches('/'));
    let entries: Vec<(&str, &str, &str)> = found
        .as_array()?
        .iter()
        .filter_map(|e| {
            Some((
                e.get("mainClass")?.as_str()?,
                e.get("projectName").and_then(Value::as_str).unwrap_or(""),
                e.get("filePath").and_then(Value::as_str).unwrap_or(""),
            ))
        })
        .collect();
    let hit = match want {
        Some(w) => entries.iter().find(|(class, _, _)| *class == w),
        None => entries
            .iter()
            .find(|(_, _, file)| norm(file).starts_with(&dir)),
    }?;
    Some((hit.0.to_string(), hit.1.to_string()))
}

/// The `launch` arguments of a Java debug session: `paths` is the
/// server's answer to `vscode.java.resolveClasspath`, the module path
/// and the class path.
fn java_launch_arguments(
    class: &str,
    project: &str,
    paths: &Value,
    dir: &Path,
) -> serde_json::Map<String, Value> {
    let list = |i: usize| {
        paths
            .get(i)
            .cloned()
            .unwrap_or_else(|| serde_json::json!([]))
    };
    let mut a = serde_json::Map::new();
    a.insert("type".into(), "java".into());
    a.insert("request".into(), "launch".into());
    a.insert("mainClass".into(), class.into());
    a.insert("projectName".into(), project.into());
    a.insert("modulePaths".into(), list(0));
    a.insert("classPaths".into(), list(1));
    a.insert("cwd".into(), dir.to_string_lossy().into());
    a.insert("console".into(), "internalConsole".into());
    a
}

/// What the status bar says about the active file's language server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspStatus {
    pub text: String,
    pub tip: String,
    /// Starting, indexing: the status bar keeps repainting.
    pub busy: bool,
    /// The language has a known server that is not installed: how to get
    /// it. `None` when a server is running or none is known.
    pub install: Option<Install>,
}

/// How to install a server that is missing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Install {
    pub server: String,
    /// A command to run in a terminal; empty when there is none that
    /// works on every platform.
    pub command: String,
    /// The download or documentation page; empty when there is none.
    pub url: String,
}

/// What Go to Implementation and Go to Type Declaration ask for: one
/// request shape, two questions (FEAT-0183).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Implementation,
    TypeDefinition,
}

/// Whether the declaration a server answered with is the very name that
/// was clicked: the same file, and the click inside the answer's range.
fn on_declaration(
    answer: &hs_lsp::types::Location,
    path: &Path,
    pos: hs_lsp::types::Position,
) -> bool {
    let (from, to) = (answer.range.start, answer.range.end);
    hs_lsp::uri::to_path(&answer.uri)
        .is_some_and(|p| crate::normalize_path(p) == crate::normalize_path(path.to_path_buf()))
        && (from.line, from.character) <= (pos.line, pos.character)
        && (pos.line, pos.character) <= (to.line, to.character)
}

/// One row of a document's outline: a symbol and how deep it is nested.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutlineRow {
    pub depth: usize,
    pub name: String,
    pub detail: String,
    /// The symbol's kind, as [`hs_lsp::types::symbol_kind_name`] names it.
    pub kind: &'static str,
    /// Where the name is, as the server said it (0-based).
    pub line: u32,
    pub col: u32,
}

/// The outline of one document, for the Structure view and the File
/// Structure list.
struct Outline {
    path: PathBuf,
    /// The buffer version the rows were asked for.
    asked: u64,
    /// The server has answered for this file at least once.
    loaded: bool,
    rows: Arc<Vec<OutlineRow>>,
    enc: Encoding,
}

/// A symbol tree as rows, parents before their children.
fn outline_rows(symbols: &[hs_lsp::types::Symbol], depth: usize, out: &mut Vec<OutlineRow>) {
    for sym in symbols {
        out.push(OutlineRow {
            depth,
            name: sym.name.clone(),
            detail: sym.detail.clone(),
            kind: hs_lsp::types::symbol_kind_name(sym.kind),
            line: sym.at.line,
            col: sym.at.character,
        });
        outline_rows(&sym.children, depth + 1, out);
    }
}

/// A declaration the gutter may mark with an implementations arrow.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ImplCandidate {
    name: String,
    line: u32,
    col: u32,
}

/// The declarations of an outline that can have implementations elsewhere:
/// a class or an interface (a Rust trait is one), and a method declared
/// directly in one. The first [`IMPL_MARKS_MAX`] of them, so a huge file
/// asks its server a bounded number of questions.
fn impl_candidates(rows: &[OutlineRow]) -> Vec<ImplCandidate> {
    let is_type = |kind: &str| matches!(kind, "class" | "interface");
    // The kind of the row each depth is inside of.
    let mut parents: Vec<&str> = Vec::new();
    let mut out = Vec::new();
    for row in rows {
        parents.truncate(row.depth);
        let in_type = parents.last().is_some_and(|k| is_type(k));
        if is_type(row.kind) || (in_type && matches!(row.kind, "method" | "function")) {
            out.push(ImplCandidate {
                name: row.name.clone(),
                line: row.line,
                col: row.col,
            });
        }
        parents.push(row.kind);
        if out.len() == IMPL_MARKS_MAX {
            break;
        }
    }
    out
}

/// Whether an answer to "the implementations of the declaration on `line`
/// of `path`" names any place but that declaration (a server may give a
/// method that nothing overrides back as its own implementation).
fn implemented_elsewhere(answer: &[hs_lsp::types::Location], path: &Path, line: u32) -> bool {
    let own = crate::normalize_path(path.to_path_buf());
    answer.iter().any(|l| {
        l.range.start.line != line
            || hs_lsp::uri::to_path(&l.uri).is_none_or(|p| crate::normalize_path(p) != own)
    })
}

/// Which declarations of the file in front have implementations, for the
/// gutter's arrows (FEAT-0191).
struct ImplMarks {
    path: PathBuf,
    /// The outline the candidates were read from.
    rows: Arc<Vec<OutlineRow>>,
    candidates: Vec<ImplCandidate>,
    /// The server's answer for each candidate; false until it arrives.
    has: Vec<bool>,
    /// The round of questions `has` is being filled by.
    seq: u64,
    /// Ask again at the next chance (a file was saved), keeping the
    /// answers there are until the new ones arrive.
    stale: bool,
}

/// One row of the usages popup: a place and the line of code there.
#[derive(Debug, Clone, PartialEq, Eq)]
struct UsageRow {
    loc: Loc,
    text: String,
}

/// The usages of a name, listed beside the cursor (FEAT-0192).
struct UsagesPopup {
    /// The file it was asked from: it closes when another is in front.
    path: PathBuf,
    rows: Vec<UsageRow>,
    selected: usize,
    /// First visible row.
    scroll: usize,
}

/// The usages a server listed, each with its line of code. Reads the
/// files, so it runs off the UI thread. At most [`USAGES_MAX`] rows.
fn usage_rows(locations: &[hs_lsp::types::Location], enc: Encoding) -> Vec<UsageRow> {
    let mut files: HashMap<PathBuf, Vec<String>> = HashMap::new();
    let mut rows = Vec::with_capacity(locations.len().min(USAGES_MAX));
    for l in locations.iter().take(USAGES_MAX) {
        let Some(path) = hs_lsp::uri::to_path(&l.uri).map(crate::normalize_path) else {
            continue;
        };
        let lines = files.entry(path.clone()).or_insert_with(|| {
            std::fs::read_to_string(&path)
                .map(|t| t.lines().map(str::to_string).collect())
                .unwrap_or_default()
        });
        let text: String = lines
            .get(l.range.start.line as usize)
            .map(|t| t.trim().chars().take(USAGE_TEXT_MAX).collect())
            .unwrap_or_default();
        rows.push(UsageRow {
            loc: Loc {
                path,
                line: l.range.start.line,
                col: l.range.start.character,
                enc,
            },
            text,
        });
    }
    rows
}

/// A location for the References list.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Loc {
    path: PathBuf,
    line: u32,
    col: u32,
    enc: Encoding,
}

struct Server {
    client: Client,
    spec: Resolved,
    rx: mpsc::Receiver<Event>,
    ready: bool,
    error: Option<String>,
    /// Running `$/progress` tokens and their last message.
    progress: BTreeMap<String, String>,
    /// The Java server was started with Microsoft's debug plugin.
    debug_plugin: bool,
    /// The user was told this server cannot read the JDK (BUG-0178).
    jdk_warned: bool,
}

struct DocSync {
    server: String,
    /// The `textDocument` version sent to the server.
    version: i64,
    /// The buffer version the server has.
    sent_version: u64,
    dirty_since: Option<Instant>,
    /// Cached squiggles: (diagnostics generation, buffer version, list).
    squiggles: (u64, u64, Vec<Squiggle>),
}

struct Completion {
    path: PathBuf,
    /// Where the word being completed starts.
    anchor: usize,
    seq: u64,
    loading: bool,
    is_incomplete: bool,
    items: Vec<CompletionItem>,
    /// Indices into `items` after filtering, in display order.
    filtered: Vec<usize>,
    selected: usize,
    /// First visible row of the list.
    scroll: usize,
    enc: Encoding,
    /// The file's own words, offered when the server has nothing
    /// (FEAT-0195).
    words: Vec<CompletionItem>,
    /// The user's own for the file's language, offered beside the others
    /// (FEAT-0219).
    snippets: Vec<CompletionItem>,
}

struct HoverPopup {
    path: PathBuf,
    /// Char range the hover is about: leaving it closes the popup.
    range: (usize, usize),
    pos: egui::Pos2,
    text: String,
    /// Opened from the keyboard: stays until a key or click.
    sticky: bool,
}

struct HoverPending {
    char: usize,
    since: Instant,
    requested: bool,
}

enum Reply {
    JavaDebug(Result<JavaLaunch, JavaDebugFail>),
    Completion {
        seq: u64,
        result: Result<Value, RpcError>,
    },
    Hover {
        seq: u64,
        path: PathBuf,
        char: usize,
        pos: egui::Pos2,
        sticky: bool,
        result: Result<Value, RpcError>,
    },
    Definition {
        enc: Encoding,
        result: Result<Value, RpcError>,
        /// Set for a Ctrl+click: where it was. A click on the
        /// declaration itself lists its usages (CR-0117).
        click: Option<(PathBuf, hs_lsp::types::Position)>,
    },
    References {
        enc: Encoding,
        result: Result<Value, RpcError>,
        /// Set when the usages go to the popup beside the cursor rather
        /// than the panel: the file they were asked from.
        popup: Option<PathBuf>,
    },
    /// The usages popup's rows, read off the UI thread.
    Usages {
        path: PathBuf,
        rows: Vec<UsageRow>,
    },
    /// Whether one gutter candidate has implementations.
    ImplMark {
        seq: u64,
        index: usize,
        line: u32,
        result: Result<Value, RpcError>,
    },
    Targets {
        what: Target,
        enc: Encoding,
        result: Result<Value, RpcError>,
    },
    Symbols {
        path: PathBuf,
        version: u64,
        enc: Encoding,
        result: Result<Value, RpcError>,
    },
    Formatting {
        path: PathBuf,
        enc: Encoding,
        result: Result<Value, RpcError>,
    },
    Rename {
        enc: Encoding,
        result: Result<Value, RpcError>,
    },
}

/// The bottom panel: diagnostics, or a list of locations.
enum PanelMode {
    Problems,
    Locations { title: String, items: Vec<Loc> },
}

struct RenamePrompt {
    path: PathBuf,
    pos: usize,
    text: String,
    focus: bool,
}

pub struct Lsp {
    enabled: bool,
    complete_on_type: bool,
    snippets: Vec<hs_core::settings::Snippet>,
    overrides: Vec<Override>,
    servers: HashMap<String, Server>,
    docs: HashMap<PathBuf, DocSync>,
    /// Files `open_doc` was asked about, server or not, so the tool asks
    /// once per file instead of once per frame.
    attempted: std::collections::HashSet<PathBuf>,
    /// Where a server we start ourselves keeps what it writes: the data
    /// folder's `cache/lsp`.
    state: PathBuf,
    diagnostics: HashMap<PathBuf, (Encoding, Vec<Diagnostic>)>,
    /// What a formatter command said against a file, until it is formatted
    /// (FEAT-0220). Kept apart: a server's list replaces the one before.
    unformatted: HashMap<PathBuf, (Encoding, Vec<Diagnostic>)>,
    diag_gen: u64,
    replies: mpsc::Receiver<Reply>,
    reply_tx: mpsc::Sender<Reply>,
    seq: u64,
    completion: Option<Completion>,
    /// A row clicked in the list, accepted on the next frame.
    pending_accept: Option<usize>,
    hover: Option<HoverPopup>,
    /// The server's hover range, resolved against the buffer when drawn.
    hover_range_pending: Option<Range>,
    hover_pending: Option<HoverPending>,
    rename: Option<RenamePrompt>,
    outline: Option<Outline>,
    impl_marks: Option<ImplMarks>,
    usages: Option<UsagesPopup>,
    pub panel_open: bool,
    panel: PanelMode,
    actions: Vec<LspAction>,
    wake: Arc<dyn Fn() + Send + Sync>,
    id: egui::Id,
    /// What `registry::resolve` said for a language, and when. The status
    /// segment asks on every frame, and resolving looks for the server's
    /// command in every `PATH` folder under every `PATHEXT` name - several
    /// hundred file checks a frame for a language whose server is not
    /// installed (BUG-0081).
    resolved: ResolveCache,
}

/// A language's resolved server, with the moment it was resolved.
#[derive(Default)]
struct ResolveCache(std::cell::RefCell<HashMap<String, (std::time::Instant, Option<Resolved>)>>);

impl ResolveCache {
    /// The answer for `language`: the kept one while it is younger than
    /// [`RESOLVED_TTL`] at `now`, else whatever `resolve` says, kept.
    fn get(
        &self,
        language: &str,
        now: std::time::Instant,
        resolve: impl FnOnce() -> Option<Resolved>,
    ) -> Option<Resolved> {
        if let Some((at, resolved)) = self.0.borrow().get(language)
            && now.saturating_duration_since(*at) < RESOLVED_TTL
        {
            return resolved.clone();
        }
        let resolved = resolve();
        self.0
            .borrow_mut()
            .insert(language.to_string(), (now, resolved.clone()));
        resolved
    }

    fn clear(&self) {
        self.0.borrow_mut().clear();
    }
}

/// How long a language's resolved server is believed before `PATH` is
/// searched again: long enough to cost nothing, short enough that a server
/// installed a moment ago is found without a restart.
const RESOLVED_TTL: std::time::Duration = std::time::Duration::from_secs(5);

impl Lsp {
    pub fn new(s: &Services, id: egui::Id) -> Self {
        let (reply_tx, replies) = mpsc::channel();
        let waker = s.runtime.waker();
        let mut me = Self {
            enabled: true,
            complete_on_type: true,
            snippets: Vec::new(),
            overrides: Vec::new(),
            servers: HashMap::new(),
            docs: HashMap::new(),
            attempted: std::collections::HashSet::new(),
            state: s.paths.cache_dir().join("lsp"),
            diagnostics: HashMap::new(),
            unformatted: HashMap::new(),
            diag_gen: 0,
            replies,
            reply_tx,
            seq: 0,
            completion: None,
            pending_accept: None,
            hover: None,
            hover_range_pending: None,
            hover_pending: None,
            rename: None,
            outline: None,
            impl_marks: None,
            usages: None,
            panel_open: false,
            panel: PanelMode::Problems,
            actions: Vec::new(),
            wake: Arc::new(move || waker.request_repaint()),
            id: id.with("lsp"),
            resolved: ResolveCache::default(),
        };
        me.read_settings(s);
        me
    }

    fn read_settings(&mut self, s: &Services) -> bool {
        let st = s.settings.read();
        let overrides: Vec<Override> = st
            .editor
            .language_servers
            .iter()
            .map(|l| Override {
                language: l.language.clone(),
                command: l.command.clone(),
                args: l.args.split_whitespace().map(str::to_string).collect(),
                enabled: l.enabled,
            })
            .collect();
        let changed = overrides != self.overrides || st.editor.lsp_enabled != self.enabled;
        self.enabled = st.editor.lsp_enabled;
        self.complete_on_type = st.editor.completion_on_type;
        self.snippets.clone_from(&st.editor.snippets);
        self.overrides = overrides;
        changed
    }

    /// Settings changed: stop every server when the table changed, so the
    /// tool reopens its documents against the new commands. Returns true
    /// when that reopen is needed.
    pub fn reconfigure(&mut self, s: &Services) -> bool {
        if !self.read_settings(s) {
            return false;
        }
        // The overrides changed: what was resolved under the old ones is
        // not an answer any more.
        self.resolved.clear();
        self.shutdown_all();
        true
    }

    pub fn shutdown_all(&mut self) {
        for (_, srv) in self.servers.drain() {
            srv.client.shutdown();
        }
        self.docs.clear();
        self.attempted.clear();
        self.diagnostics.clear();
        self.completion = None;
        self.hover = None;
    }

    /// Whether `open_doc` has seen this file (even without a server).
    pub fn knows(&self, path: &Path) -> bool {
        self.attempted.contains(path)
    }

    /// Close every file that is no longer open in the tool.
    pub fn retain_open(&mut self, open: &[PathBuf]) {
        let gone: Vec<PathBuf> = self
            .attempted
            .iter()
            .filter(|p| !open.iter().any(|o| o == *p))
            .cloned()
            .collect();
        for p in gone {
            self.close_doc(&p);
        }
    }

    // ---- documents -------------------------------------------------------

    /// A file was opened: start its server when needed and tell it.
    pub fn open_doc(&mut self, path: &Path, language: &str, text: &str, root: Option<&Path>) {
        if !self.enabled || self.docs.contains_key(path) {
            return;
        }
        self.attempted.insert(path.to_path_buf());
        let Some(spec) = hs_lsp::registry::resolve(language, &self.overrides) else {
            return;
        };
        let Some(exe) = spec.path.clone() else {
            // Known but not installed: the status line says how to get it.
            return;
        };
        let root = root
            .map(Path::to_path_buf)
            .or_else(|| path.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| PathBuf::from("."));
        let key = format!("{}@{}", spec.id, root.display());
        if !self.servers.contains_key(&key) {
            let (tx, rx) = mpsc::channel();
            // The Java server starts debug sessions once Microsoft's
            // plugin is loaded into it as a bundle (FEAT-0193).
            let plugin = (spec.id == "jdtls")
                .then(|| hs_lsp::registry::java_debug_plugin(&exe))
                .flatten();
            let options = plugin
                .as_ref()
                .map(|jar| serde_json::json!({"bundles": [jar.to_string_lossy()]}));
            let debug_plugin = plugin.is_some();
            let (exe, args) = hs_lsp::registry::launch(&exe, &spec.args, &root, &self.state);
            match Client::spawn(&spec.id, &exe, &args, &root, options, tx, self.wake.clone()) {
                Ok(client) => {
                    tracing::info!("started {} for {}", spec.id, root.display());
                    self.servers.insert(
                        key.clone(),
                        Server {
                            client,
                            spec: spec.clone(),
                            rx,
                            ready: false,
                            error: None,
                            progress: BTreeMap::new(),
                            debug_plugin,
                            jdk_warned: false,
                        },
                    );
                }
                Err(e) => {
                    tracing::warn!("could not start {}: {e}", spec.id);
                    self.actions.push(LspAction::Toast(
                        ToastLevel::Warning,
                        format!("{}: {e}", spec.id),
                    ));
                    return;
                }
            }
        }
        self.servers[&key].client.did_open(
            &hs_lsp::uri::from_path(path),
            &spec.language_id,
            1,
            text,
        );
        self.docs.insert(
            path.to_path_buf(),
            DocSync {
                server: key,
                version: 1,
                sent_version: u64::MAX,
                dirty_since: None,
                squiggles: (u64::MAX, u64::MAX, Vec::new()),
            },
        );
    }

    /// What a formatter command said against a file, for Problems; `None`
    /// once it has formatted it.
    pub fn set_unformatted(&mut self, path: &Path, said: Option<(&str, String)>) {
        let had = self.unformatted.remove(path).is_some();
        if let Some((formatter, message)) = said {
            let (line, col) = crate::formatter::place(&message).unwrap_or_default();
            let at = Position::new(line, col);
            let problem = Diagnostic {
                range: Range { start: at, end: at },
                severity: Some(1),
                code: None,
                source: Some(formatter.to_string()),
                message,
            };
            // It counts characters, not UTF-16 units.
            self.unformatted
                .insert(path.to_path_buf(), (Encoding::Utf32, vec![problem]));
        } else if !had {
            return;
        }
        self.diag_gen += 1;
    }

    pub fn close_doc(&mut self, path: &Path) {
        self.attempted.remove(path);
        if let Some(d) = self.docs.remove(path)
            && let Some(srv) = self.servers.get(&d.server)
        {
            srv.client.did_close(&hs_lsp::uri::from_path(path));
        }
        self.diagnostics.remove(path);
        self.unformatted.remove(path);
        if self.completion.as_ref().is_some_and(|c| c.path == path) {
            self.completion = None;
        }
    }

    /// Keep the server's copy of a document current (debounced).
    pub fn sync(&mut self, path: &Path, buf: &Buffer) {
        let Some(d) = self.docs.get_mut(path) else {
            return;
        };
        if d.sent_version == u64::MAX {
            // Just opened: the server has this text.
            d.sent_version = buf.version();
            return;
        }
        if buf.version() == d.sent_version {
            d.dirty_since = None;
            return;
        }
        let since = *d.dirty_since.get_or_insert_with(Instant::now);
        if since.elapsed() < SYNC_DEBOUNCE {
            return;
        }
        self.flush(path, buf);
    }

    /// Send the text now (before a request that depends on it).
    fn flush(&mut self, path: &Path, buf: &Buffer) {
        let Some(d) = self.docs.get_mut(path) else {
            return;
        };
        if d.sent_version == u64::MAX {
            d.sent_version = buf.version();
            return;
        }
        if buf.version() == d.sent_version {
            return;
        }
        d.version += 1;
        d.sent_version = buf.version();
        d.dirty_since = None;
        if let Some(srv) = self.servers.get(&d.server) {
            srv.client
                .did_change_full(&hs_lsp::uri::from_path(path), d.version, &buf.text());
        }
    }

    pub fn saved(&mut self, path: &Path, buf: &Buffer) {
        self.flush(path, buf);
        if let Some(d) = self.docs.get(path)
            && let Some(srv) = self.servers.get(&d.server)
        {
            srv.client
                .did_save(&hs_lsp::uri::from_path(path), Some(&buf.text()));
        }
        // A saved file may have gained or lost an implementation.
        if let Some(m) = self.impl_marks.as_mut() {
            m.stale = true;
        }
    }

    /// Whether any server will answer for this file.
    pub fn has_server(&self, path: &Path) -> bool {
        self.docs.contains_key(path)
    }

    /// The ready client for a file.
    fn client_for(&self, path: &Path) -> Option<Client> {
        self.docs
            .get(path)
            .and_then(|d| self.servers.get(&d.server))
            .filter(|s| s.ready && s.client.state() == State::Ready)
            .map(|s| s.client.clone())
    }

    /// Tell the user that the server of `path` is still starting, when
    /// it is: a go-to asked before then did nothing and said nothing
    /// (BUG-0182). True when told.
    fn tell_starting(&mut self, path: &Path) -> bool {
        let Some(server) = self
            .docs
            .get(path)
            .and_then(|d| self.servers.get(&d.server))
            .filter(|srv| is_starting(srv))
            .map(|srv| srv.spec.id.clone())
        else {
            return false;
        };
        self.actions.push(LspAction::Starting(server));
        true
    }

    fn position(buf: &Buffer, at: usize, enc: Encoding) -> Position {
        let (l, c) = buf.char_to_line_col(at);
        text::position_from_line_col(&BufLines(buf).line(l), l, c, enc)
    }

    // ---- per-frame work --------------------------------------------------

    /// Drain server events and request replies. Call once per frame
    /// before drawing.
    pub fn poll(&mut self, s: &Services) {
        let mut events: Vec<(String, Event)> = Vec::new();
        for (key, srv) in &self.servers {
            while let Ok(ev) = srv.rx.try_recv() {
                events.push((key.clone(), ev));
            }
        }
        for (key, ev) in events {
            self.handle_event(s, &key, ev);
        }
        while let Ok(r) = self.replies.try_recv() {
            self.handle_reply(s, r);
        }
    }

    fn handle_event(&mut self, s: &Services, key: &str, ev: Event) {
        let Some(srv) = self.servers.get_mut(key) else {
            return;
        };
        match ev {
            Event::Ready { name, version } => {
                srv.ready = true;
                tracing::info!("{} ready ({name} {version})", srv.spec.id);
            }
            Event::Diagnostics {
                uri, diagnostics, ..
            } => {
                // A Java server older than the JDK knows none of its
                // classes: nothing completes after a dot and every type
                // is an error. Say so once, with what to do (BUG-0178).
                if !srv.jdk_warned && diagnostics.iter().any(|d| jdk_unreadable(&d.message)) {
                    srv.jdk_warned = true;
                    self.actions.push(LspAction::Toast(
                        ToastLevel::Warning,
                        s.t("editor-java-jdk-unreadable"),
                    ));
                }
                if let Some(path) = hs_lsp::uri::to_path(&uri) {
                    let path = crate::normalize_path(path);
                    let enc = srv.client.encoding();
                    if diagnostics.is_empty() {
                        self.diagnostics.remove(&path);
                    } else {
                        self.diagnostics.insert(path, (enc, diagnostics));
                    }
                    self.diag_gen += 1;
                }
            }
            Event::Progress {
                token,
                title,
                message,
                percentage,
                done,
            } => {
                if done {
                    srv.progress.remove(&token);
                } else {
                    let mut text = title;
                    if let Some(m) = message {
                        if !text.is_empty() {
                            text.push_str(": ");
                        }
                        text.push_str(&m);
                    }
                    if let Some(p) = percentage {
                        text.push_str(&format!(" {p}%"));
                    }
                    if text.is_empty() {
                        text = s.t("editor-lsp-working");
                    }
                    srv.progress.insert(token, text);
                }
            }
            Event::Log { .. } => {}
            Event::ShowMessage { kind, text } => {
                let level = match kind {
                    1 => ToastLevel::Error,
                    2 => ToastLevel::Warning,
                    _ => ToastLevel::Info,
                };
                if kind <= 2 {
                    self.actions
                        .push(LspAction::Toast(level, format!("{}: {text}", srv.spec.id)));
                }
            }
            Event::ApplyEdit { edits, .. } => {
                let enc = srv.client.encoding();
                for (uri, edits) in edits {
                    if let Some(path) = hs_lsp::uri::to_path(&uri) {
                        self.actions.push(LspAction::ApplyEdits {
                            path: crate::normalize_path(path),
                            edits,
                            enc,
                        });
                    }
                }
            }
            Event::Exited { error } => {
                srv.ready = false;
                srv.progress.clear();
                if let Some(e) = &error {
                    tracing::warn!("{} exited: {e}", srv.spec.id);
                    srv.error = Some(e.clone());
                    self.actions.push(LspAction::Toast(
                        ToastLevel::Warning,
                        s.i18n.t_args(
                            "editor-lsp-failed",
                            &[("server", &srv.spec.id), ("error", e)],
                        ),
                    ));
                }
                let key = key.to_string();
                self.docs.retain(|_, d| d.server != key);
            }
        }
    }

    fn handle_reply(&mut self, s: &Services, r: Reply) {
        match r {
            Reply::Completion { seq, result } => {
                if !self.completion.as_ref().is_some_and(|c| c.seq == seq) {
                    return;
                }
                match result {
                    Ok(v) => {
                        let (mut items, incomplete) =
                            serde_json::from_value::<CompletionResponse>(v)
                                .map(CompletionResponse::into_items)
                                .unwrap_or_default();
                        items.truncate(MAX_ITEMS * 4);
                        let c = self.completion.as_mut().expect("checked above");
                        c.loading = false;
                        if items.is_empty() {
                            items = std::mem::take(&mut c.words);
                        }
                        items.append(&mut c.snippets);
                        c.items = items;
                        c.is_incomplete = incomplete;
                        c.selected = 0;
                        c.scroll = 0;
                    }
                    Err(e) => {
                        tracing::debug!("completion: {e}");
                        let c = self.completion.as_mut().expect("checked above");
                        c.loading = false;
                        c.items = std::mem::take(&mut c.words);
                        c.items.append(&mut c.snippets);
                    }
                }
            }
            Reply::Hover {
                seq,
                path,
                char,
                pos,
                sticky,
                result,
            } => {
                if seq != self.seq {
                    return;
                }
                if let Ok(v) = result
                    && !v.is_null()
                    && let Ok(h) = serde_json::from_value::<Hover>(v)
                {
                    let text = h.text();
                    if text.trim().is_empty() {
                        return;
                    }
                    self.hover = Some(HoverPopup {
                        path,
                        range: (char, char + 1),
                        pos,
                        text,
                        sticky,
                    });
                    self.hover_range_pending = h.range;
                }
            }
            Reply::Definition { enc, result, click } => match result {
                Ok(v) => {
                    let locs = hs_lsp::types::locations(&v);
                    match locs.first() {
                        Some(l)
                            if click
                                .as_ref()
                                .is_some_and(|(path, pos)| on_declaration(l, path, *pos))
                                && self.references_at(click.as_ref()) => {}
                        Some(l) => {
                            if let Some(path) = hs_lsp::uri::to_path(&l.uri) {
                                self.actions.push(LspAction::GoTo {
                                    path: crate::normalize_path(path),
                                    line: l.range.start.line,
                                    col: l.range.start.character,
                                    enc,
                                });
                            }
                        }
                        None => self.actions.push(LspAction::Toast(
                            ToastLevel::Info,
                            s.t("editor-definition-none"),
                        )),
                    }
                }
                Err(e) => self
                    .actions
                    .push(LspAction::Toast(ToastLevel::Warning, e.message)),
            },
            Reply::JavaDebug(result) => {
                self.actions
                    .push(LspAction::JavaDebug(result.map_err(|e| match e {
                        JavaDebugFail::NoMainClass => s.t("debug-java-no-main"),
                        JavaDebugFail::Server(text) => text,
                    })));
            }
            Reply::Usages { path, rows } => {
                if rows.is_empty() {
                    self.actions.push(LspAction::Toast(
                        ToastLevel::Info,
                        s.t("editor-references-none"),
                    ));
                } else {
                    self.completion = None;
                    self.hover = None;
                    self.usages = Some(UsagesPopup {
                        path,
                        rows,
                        selected: 0,
                        scroll: 0,
                    });
                }
            }
            Reply::ImplMark {
                seq,
                index,
                line,
                result,
            } => {
                if let Some(m) = self.impl_marks.as_mut()
                    && m.seq == seq
                    && let Some(has) = m.has.get_mut(index)
                {
                    *has = result.is_ok_and(|v| {
                        implemented_elsewhere(&hs_lsp::types::locations(&v), &m.path, line)
                    });
                }
            }
            Reply::References {
                enc,
                result: Ok(v),
                popup: Some(path),
            } => {
                // The lines of code are read from the files: off this thread.
                let locations = hs_lsp::types::locations(&v);
                let tx = self.reply_tx.clone();
                let wake = self.wake.clone();
                s.runtime.spawn_blocking(move || {
                    let rows = usage_rows(&locations, enc);
                    let _ = tx.send(Reply::Usages { path, rows });
                    wake();
                });
            }
            Reply::References { enc, result, .. } => match result {
                Ok(v) => {
                    let items: Vec<Loc> = hs_lsp::types::locations(&v)
                        .into_iter()
                        .filter_map(|l| {
                            Some(Loc {
                                path: crate::normalize_path(hs_lsp::uri::to_path(&l.uri)?),
                                line: l.range.start.line,
                                col: l.range.start.character,
                                enc,
                            })
                        })
                        .collect();
                    if items.is_empty() {
                        self.actions.push(LspAction::Toast(
                            ToastLevel::Info,
                            s.t("editor-references-none"),
                        ));
                    } else {
                        self.panel = PanelMode::Locations {
                            title: s.i18n.t_args(
                                "editor-references-title",
                                &[("n", &items.len().to_string())],
                            ),
                            items,
                        };
                        self.panel_open = true;
                    }
                }
                Err(e) => self
                    .actions
                    .push(LspAction::Toast(ToastLevel::Warning, e.message)),
            },
            Reply::Targets { what, enc, result } => match result {
                Ok(v) => {
                    let items: Vec<Loc> = hs_lsp::types::locations(&v)
                        .into_iter()
                        .filter_map(|l| {
                            Some(Loc {
                                path: crate::normalize_path(hs_lsp::uri::to_path(&l.uri)?),
                                line: l.range.start.line,
                                col: l.range.start.character,
                                enc,
                            })
                        })
                        .collect();
                    let (none, title) = match what {
                        Target::Implementation => {
                            ("editor-implementation-none", "editor-implementations-title")
                        }
                        Target::TypeDefinition => (
                            "editor-type-definition-none",
                            "editor-type-definitions-title",
                        ),
                    };
                    match items.as_slice() {
                        [] => self
                            .actions
                            .push(LspAction::Toast(ToastLevel::Info, s.t(none))),
                        // One answer is a jump; several are a list to
                        // choose from.
                        [one] => self.actions.push(LspAction::GoTo {
                            path: one.path.clone(),
                            line: one.line,
                            col: one.col,
                            enc,
                        }),
                        _ => {
                            self.panel = PanelMode::Locations {
                                title: s.i18n.t_args(title, &[("n", &items.len().to_string())]),
                                items,
                            };
                            self.panel_open = true;
                        }
                    }
                }
                Err(e) => self
                    .actions
                    .push(LspAction::Toast(ToastLevel::Warning, e.message)),
            },
            Reply::Symbols {
                path,
                version,
                enc,
                result,
            } => {
                if let Some(o) = self.outline.as_mut()
                    && o.path == path
                    && o.asked == version
                {
                    let mut rows = Vec::new();
                    match result {
                        Ok(v) => {
                            outline_rows(&hs_lsp::types::document_symbols(&v), 0, &mut rows);
                        }
                        Err(e) => tracing::debug!("documentSymbol: {e}"),
                    }
                    o.rows = Arc::new(rows);
                    o.enc = enc;
                    o.loaded = true;
                }
            }
            Reply::Formatting { path, enc, result } => {
                let result = result
                    .map(|v| serde_json::from_value(v).unwrap_or_default())
                    .map_err(|e| e.message);
                self.actions
                    .push(LspAction::Formatted { path, enc, result });
            }
            Reply::Rename { enc, result } => match result {
                Ok(v) => {
                    let per_file = hs_lsp::types::workspace_edits(&v);
                    let n = per_file.len();
                    for (uri, edits) in per_file {
                        if let Some(path) = hs_lsp::uri::to_path(&uri) {
                            self.actions.push(LspAction::ApplyEdits {
                                path: crate::normalize_path(path),
                                edits,
                                enc,
                            });
                        }
                    }
                    self.actions.push(LspAction::Toast(
                        ToastLevel::Success,
                        s.i18n
                            .t_args("editor-rename-done", &[("count", &n.to_string())]),
                    ));
                }
                Err(e) => self.actions.push(LspAction::Toast(
                    ToastLevel::Error,
                    s.i18n
                        .t_args("editor-rename-failed", &[("error", &e.message)]),
                )),
            },
        }
    }

    /// Jump to a place the server named (an outline row).
    pub fn go_to(&mut self, path: PathBuf, line: u32, col: u32, enc: Encoding) {
        self.actions.push(LspAction::GoTo {
            path,
            line,
            col,
            enc,
        });
    }

    /// What the tool has to do (opened files, edits, toasts).
    /// Ask the Java server of the project at `root` for a debug session
    /// of `main_class`, or of the first main class under `dir` when none
    /// is named. The answer comes as [`LspAction::JavaDebug`]: the server
    /// names the class's project, resolves its class path and starts its
    /// debug server on a port.
    pub fn start_java_debug(
        &mut self,
        root: &Path,
        main_class: Option<String>,
        dir: PathBuf,
    ) -> Result<(), JavaDebugError> {
        let srv = self
            .servers
            .get(&format!("jdtls@{}", root.display()))
            .ok_or(JavaDebugError::NoServer)?;
        if !srv.debug_plugin {
            return Err(JavaDebugError::NoPlugin);
        }
        let client = srv.client.clone();
        let tx = self.reply_tx.clone();
        let wake = self.wake.clone();
        let done: Arc<dyn Fn(Result<JavaLaunch, JavaDebugFail>) + Send + Sync> =
            Arc::new(move |r| {
                let _ = tx.send(Reply::JavaDebug(r));
                wake();
            });
        let server = |e: RpcError| JavaDebugFail::Server(e.to_string());
        let c = client.clone();
        client.execute_command(
            "vscode.java.resolveMainClass",
            serde_json::json!([]),
            Box::new(move |r| {
                let found = match r {
                    Ok(v) => v,
                    Err(e) => return done(Err(server(e))),
                };
                let Some((class, project)) = pick_main_class(&found, main_class.as_deref(), &dir)
                else {
                    return done(Err(JavaDebugFail::NoMainClass));
                };
                let c2 = c.clone();
                c.execute_command(
                    "vscode.java.resolveClasspath",
                    serde_json::json!([class, project]),
                    Box::new(move |r| {
                        let paths = match r {
                            Ok(v) => v,
                            Err(e) => return done(Err(server(e))),
                        };
                        let arguments = java_launch_arguments(&class, &project, &paths, &dir);
                        c2.execute_command(
                            "vscode.java.startDebugSession",
                            serde_json::json!([]),
                            Box::new(move |r| {
                                done(match r {
                                    Ok(v) => match v.as_u64().and_then(|p| u16::try_from(p).ok()) {
                                        Some(port) => Ok(JavaLaunch { port, arguments }),
                                        None => Err(JavaDebugFail::Server(v.to_string())),
                                    },
                                    Err(e) => Err(server(e)),
                                });
                            }),
                        );
                    }),
                );
            }),
        );
        Ok(())
    }

    pub fn take_actions(&mut self) -> Vec<LspAction> {
        std::mem::take(&mut self.actions)
    }

    /// Diagnostics of a file as underlines, cached per buffer version.
    pub fn squiggles(&mut self, path: &Path, buf: &Buffer) -> Vec<Squiggle> {
        let Some(d) = self.docs.get_mut(path) else {
            return Vec::new();
        };
        if d.squiggles.0 == self.diag_gen && d.squiggles.1 == buf.version() {
            return d.squiggles.2.clone();
        }
        let lines = BufLines(buf);
        let out: Vec<Squiggle> = self
            .diagnostics
            .get(path)
            .into_iter()
            .chain(self.unformatted.get(path))
            .flat_map(|(enc, list)| {
                let lines = &lines;
                list.iter().map(move |diag| {
                    let (start, end) = text::range_to_chars(lines, diag.range, *enc);
                    Squiggle {
                        start,
                        end: end.max(start + 1),
                        level: match diag.severity() {
                            Severity::Error => SquiggleLevel::Error,
                            Severity::Warning => SquiggleLevel::Warning,
                            Severity::Information => SquiggleLevel::Info,
                            Severity::Hint => SquiggleLevel::Hint,
                        },
                    }
                })
            })
            .collect();
        d.squiggles = (self.diag_gen, buf.version(), out.clone());
        out
    }

    /// Error and warning counts over every file with diagnostics.
    pub fn counts(&self) -> (usize, usize) {
        let mut e = 0;
        let mut w = 0;
        for (_, list) in self.diagnostics.values().chain(self.unformatted.values()) {
            for d in list {
                match d.severity() {
                    Severity::Error => e += 1,
                    Severity::Warning => w += 1,
                    _ => {}
                }
            }
        }
        (e, w)
    }

    /// The diagnostic messages under a char of a file (for the tooltip).
    fn messages_at(&self, path: &Path, buf: &Buffer, at: usize) -> Vec<String> {
        let lines = BufLines(buf);
        self.diagnostics
            .get(path)
            .into_iter()
            .chain(self.unformatted.get(path))
            .flat_map(|(enc, list)| list.iter().map(move |d| (*enc, d)))
            .filter(|(enc, d)| {
                let (s, e) = text::range_to_chars(&lines, d.range, *enc);
                at >= s && at < e.max(s + 1)
            })
            .map(|(_, d)| d)
            .map(|d| match (&d.source, d.code_text()) {
                (Some(src), Some(code)) => format!("{} [{src} {code}]", d.message),
                (Some(src), None) => format!("{} [{src}]", d.message),
                (None, Some(code)) => format!("{} [{code}]", d.message),
                (None, None) => d.message.clone(),
            })
            .collect()
    }

    // ---- requests ---------------------------------------------------------

    /// Open the completion list at the cursor (Ctrl+Space, or typing).
    pub fn request_completion(
        &mut self,
        path: &Path,
        buf: &Buffer,
        cursors: &Cursors,
        trigger: Option<&str>,
    ) {
        if cursors.list.len() != 1 || cursors.primary().has_selection() {
            return;
        }
        self.flush(path, buf);
        let head = cursors.primary().head;
        let anchor = match trigger {
            Some(_) => head,
            None => word_start(buf, head),
        };
        // The file's own words: all there is without a server, and what
        // is offered when the server answers with nothing. Not after a
        // trigger character - a word of the file is not a member.
        let (mut words, mut snippets) = match trigger {
            Some(_) => (Vec::new(), Vec::new()),
            None => (
                word_items(buf, anchor, head),
                snippet_items(&self.snippets, path),
            ),
        };
        self.seq += 1;
        let seq = self.seq;
        let Some(client) = self
            .client_for(path)
            .filter(|c| c.capabilities().completion)
        else {
            words.append(&mut snippets);
            self.completion = (!words.is_empty()).then(|| Completion {
                path: path.to_path_buf(),
                anchor,
                seq,
                loading: false,
                is_incomplete: false,
                items: words,
                filtered: Vec::new(),
                selected: 0,
                scroll: 0,
                enc: Encoding::Utf16,
                words: Vec::new(),
                snippets,
            });
            return;
        };
        let enc = client.encoding();
        let tx = self.reply_tx.clone();
        let wake = self.wake.clone();
        client.completion(
            &hs_lsp::uri::from_path(path),
            Self::position(buf, head, enc),
            trigger,
            Box::new(move |result| {
                let _ = tx.send(Reply::Completion { seq, result });
                wake();
            }),
        );
        let keep_items = self
            .completion
            .take()
            .filter(|c| c.path == path && c.anchor == anchor)
            .map(|c| c.items)
            .unwrap_or_default();
        self.completion = Some(Completion {
            path: path.to_path_buf(),
            anchor,
            seq,
            loading: true,
            is_incomplete: false,
            items: keep_items,
            filtered: Vec::new(),
            selected: 0,
            scroll: 0,
            enc,
            words,
            snippets,
        });
    }

    /// Hover for the symbol at the cursor (keyboard): stays until a key
    /// or a click.
    pub fn request_hover_at_cursor(
        &mut self,
        path: &Path,
        buf: &Buffer,
        cursors: &Cursors,
        view: &EditorView,
    ) {
        let at = cursors.primary().head;
        let pos = view
            .cursor_rect
            .map(|r| r.left_bottom() + egui::vec2(0.0, 2.0))
            .unwrap_or(egui::Pos2::ZERO);
        self.request_hover(path, buf, at, pos, true);
    }

    fn request_hover(
        &mut self,
        path: &Path,
        buf: &Buffer,
        at: usize,
        pos: egui::Pos2,
        sticky: bool,
    ) {
        self.flush(path, buf);
        let Some(client) = self.client_for(path) else {
            return;
        };
        if !client.capabilities().hover {
            return;
        }
        let enc = client.encoding();
        self.seq += 1;
        let seq = self.seq;
        let tx = self.reply_tx.clone();
        let wake = self.wake.clone();
        let p = path.to_path_buf();
        client.hover(
            &hs_lsp::uri::from_path(path),
            Self::position(buf, at, enc),
            Box::new(move |result| {
                let _ = tx.send(Reply::Hover {
                    seq,
                    path: p,
                    char: at,
                    pos,
                    sticky,
                    result,
                });
                wake();
            }),
        );
    }

    pub fn request_definition(&mut self, path: &Path, buf: &Buffer, at: usize) {
        self.ask_definition(path, buf, at, false);
    }

    /// A Ctrl+click on a name: its declaration, and on the declaration
    /// itself the list of its usages, as IntelliJ does (CR-0117).
    pub fn request_click(&mut self, path: &Path, buf: &Buffer, at: usize) {
        self.ask_definition(path, buf, at, true);
    }

    /// Whether a Ctrl+click on a name in this file goes anywhere.
    pub fn can_follow(&self, path: &Path) -> bool {
        self.client_for(path)
            .is_some_and(|c| c.capabilities().definition)
    }

    /// List the usages of the name a Ctrl+click on its declaration was
    /// on. False when the file's server cannot list them.
    fn references_at(&mut self, click: Option<&(PathBuf, hs_lsp::types::Position)>) -> bool {
        let Some((path, pos)) = click else {
            return false;
        };
        let Some(client) = self.client_for(path) else {
            return false;
        };
        if !client.capabilities().references {
            return false;
        }
        let enc = client.encoding();
        let tx = self.reply_tx.clone();
        let wake = self.wake.clone();
        client.references(
            &hs_lsp::uri::from_path(path),
            *pos,
            Box::new(move |result| {
                let _ = tx.send(Reply::References {
                    enc,
                    result,
                    popup: None,
                });
                wake();
            }),
        );
        true
    }

    fn ask_definition(&mut self, path: &Path, buf: &Buffer, at: usize, click: bool) {
        self.flush(path, buf);
        let Some(client) = self.client_for(path) else {
            self.tell_starting(path);
            return;
        };
        if !client.capabilities().definition {
            return;
        }
        let enc = client.encoding();
        let tx = self.reply_tx.clone();
        let wake = self.wake.clone();
        let pos = Self::position(buf, at, enc);
        let click = click.then(|| (path.to_path_buf(), pos));
        client.definition(
            &hs_lsp::uri::from_path(path),
            pos,
            Box::new(move |result| {
                let _ = tx.send(Reply::Definition { enc, result, click });
                wake();
            }),
        );
    }

    pub fn request_references(&mut self, path: &Path, buf: &Buffer, at: usize) {
        self.ask_references(path, buf, at, false);
    }

    /// The usages of the symbol at `at`, listed in a popup beside the
    /// cursor (FEAT-0192). False when the file's server cannot list them.
    pub fn request_usages_popup(&mut self, path: &Path, buf: &Buffer, at: usize) -> bool {
        self.ask_references(path, buf, at, true)
    }

    fn ask_references(&mut self, path: &Path, buf: &Buffer, at: usize, popup: bool) -> bool {
        self.flush(path, buf);
        let Some(client) = self.client_for(path) else {
            return self.tell_starting(path);
        };
        if !client.capabilities().references {
            return false;
        }
        let enc = client.encoding();
        let tx = self.reply_tx.clone();
        let wake = self.wake.clone();
        let popup = popup.then(|| path.to_path_buf());
        client.references(
            &hs_lsp::uri::from_path(path),
            Self::position(buf, at, enc),
            Box::new(move |result| {
                let _ = tx.send(Reply::References { enc, result, popup });
                wake();
            }),
        );
        true
    }

    /// Go to the implementations, or to the declaration of the type, of
    /// the symbol at `at`. False when the file's server cannot say.
    pub fn request_target(&mut self, what: Target, path: &Path, buf: &Buffer, at: usize) -> bool {
        self.flush(path, buf);
        let Some(client) = self.client_for(path) else {
            return self.tell_starting(path);
        };
        let caps = client.capabilities();
        let able = match what {
            Target::Implementation => caps.implementation,
            Target::TypeDefinition => caps.type_definition,
        };
        if !able {
            return false;
        }
        let enc = client.encoding();
        self.ask_target(&client, what, path, Self::position(buf, at, enc));
        true
    }

    fn ask_target(&self, client: &Client, what: Target, path: &Path, pos: Position) {
        let enc = client.encoding();
        let tx = self.reply_tx.clone();
        let wake = self.wake.clone();
        let uri = hs_lsp::uri::from_path(path);
        let cb: hs_lsp::client::Callback = Box::new(move |result| {
            let _ = tx.send(Reply::Targets { what, enc, result });
            wake();
        });
        match what {
            Target::Implementation => client.implementation(&uri, pos, cb),
            Target::TypeDefinition => client.type_definition(&uri, pos, cb),
        }
    }

    /// Whether the gutter of `path` keeps a slot for implementations
    /// arrows: its server can list a file's symbols and their
    /// implementations.
    pub fn can_mark_implementations(&self, path: &Path) -> bool {
        self.client_for(path).is_some_and(|c| {
            let caps = c.capabilities();
            caps.implementation && caps.document_symbol
        })
    }

    /// The 0-based lines of `path` whose declaration has implementations
    /// elsewhere (FEAT-0191). The server is asked once per set of
    /// declarations - not per edit - and again after a save; lines follow
    /// the outline as the text moves.
    pub fn impl_marks(&mut self, path: &Path, buf: &Buffer) -> Vec<usize> {
        if !self.can_mark_implementations(path) {
            return Vec::new();
        }
        let Some((rows, _, true)) = self.outline(path, buf) else {
            return Vec::new();
        };
        let known = self.impl_marks.as_ref().filter(|m| m.path == path);
        if known.is_none_or(|m| !Arc::ptr_eq(&m.rows, &rows)) {
            let candidates = impl_candidates(&rows);
            let same_names = known.is_some_and(|m| {
                m.candidates.len() == candidates.len()
                    && m.candidates
                        .iter()
                        .zip(&candidates)
                        .all(|(a, b)| a.name == b.name)
            });
            let before = self.impl_marks.take().filter(|_| same_names);
            self.impl_marks = Some(ImplMarks {
                path: path.to_path_buf(),
                rows,
                has: before
                    .as_ref()
                    .map(|m| m.has.clone())
                    .unwrap_or_else(|| vec![false; candidates.len()]),
                seq: before.as_ref().map_or(0, |m| m.seq),
                // New declarations are new questions.
                stale: before.as_ref().is_none_or(|m| m.stale),
                candidates,
            });
        }
        // Ask once the server has nothing in progress: an index still
        // being built answers "none".
        let idle = self
            .docs
            .get(path)
            .and_then(|d| self.servers.get(&d.server))
            .is_some_and(|srv| srv.progress.is_empty());
        if !idle && let Some(m) = self.impl_marks.as_mut() {
            // What it answered before or while it worked may be "none"
            // for want of an index: ask again when the work is done.
            m.stale = true;
        }
        if idle
            && self.impl_marks.as_ref().is_some_and(|m| m.stale)
            && let Some(client) = self.client_for(path)
        {
            self.seq += 1;
            let seq = self.seq;
            let uri = hs_lsp::uri::from_path(path);
            if let Some(m) = self.impl_marks.as_mut() {
                m.stale = false;
                m.seq = seq;
                for (index, c) in m.candidates.iter().enumerate() {
                    let tx = self.reply_tx.clone();
                    let wake = self.wake.clone();
                    let line = c.line;
                    client.implementation(
                        &uri,
                        Position::new(c.line, c.col),
                        Box::new(move |result| {
                            let _ = tx.send(Reply::ImplMark {
                                seq,
                                index,
                                line,
                                result,
                            });
                            wake();
                        }),
                    );
                }
            }
        }
        self.impl_marks
            .as_ref()
            .map(|m| {
                m.candidates
                    .iter()
                    .zip(&m.has)
                    .filter(|(_, has)| **has)
                    .map(|(c, _)| c.line as usize)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// A click on the implementations arrow of `line`: go to the
    /// implementation, or list them when there are several.
    pub fn implementations_of_line(&mut self, path: &Path, line: usize) {
        let Some(client) = self.client_for(path) else {
            return;
        };
        let at = self
            .impl_marks
            .as_ref()
            .filter(|m| m.path == path)
            .and_then(|m| m.candidates.iter().find(|c| c.line as usize == line))
            .map(|c| Position::new(c.line, c.col));
        if let Some(pos) = at {
            self.ask_target(&client, Target::Implementation, path, pos);
        }
    }

    /// Whether the file's server can list its symbols.
    pub fn can_outline(&self, path: &Path) -> bool {
        self.client_for(path)
            .is_some_and(|c| c.capabilities().document_symbol)
    }

    /// The outline of `path`: its rows and whether the server has answered
    /// yet. Asked for again once changed text has reached the server; the
    /// rows of the answer before are shown until the next one arrives.
    pub fn outline(
        &mut self,
        path: &Path,
        buf: &Buffer,
    ) -> Option<(Arc<Vec<OutlineRow>>, Encoding, bool)> {
        let client = self.client_for(path)?;
        if !client.capabilities().document_symbol {
            return None;
        }
        let version = buf.version();
        let synced = self
            .docs
            .get(path)
            .is_some_and(|d| d.sent_version == version || d.sent_version == u64::MAX);
        let asked = self
            .outline
            .as_ref()
            .is_some_and(|o| o.path == path && o.asked == version);
        if synced && !asked {
            let enc = client.encoding();
            let tx = self.reply_tx.clone();
            let wake = self.wake.clone();
            let owned = path.to_path_buf();
            client.document_symbols(
                &hs_lsp::uri::from_path(path),
                Box::new(move |result| {
                    let _ = tx.send(Reply::Symbols {
                        path: owned,
                        version,
                        enc,
                        result,
                    });
                    wake();
                }),
            );
            let before = self.outline.take().filter(|o| o.path == path);
            self.outline = Some(Outline {
                path: path.to_path_buf(),
                asked: version,
                loaded: before.as_ref().is_some_and(|o| o.loaded),
                rows: before.map(|o| o.rows).unwrap_or_default(),
                enc,
            });
        }
        self.outline
            .as_ref()
            .filter(|o| o.path == path)
            .map(|o| (o.rows.clone(), o.enc, o.loaded))
    }

    /// The Structure view: the active file's outline, a click away from
    /// each symbol.
    pub fn structure_ui(
        &mut self,
        ui: &mut egui::Ui,
        s: &Services,
        theme: &Theme,
        path: Option<&Path>,
        buf: &Buffer,
    ) {
        let outline = path.and_then(|p| self.outline(p, buf));
        let Some((rows, enc, loaded)) = outline else {
            hs_ui::form::note(ui, theme, ph::LIGHTBULB, &s.t("editor-structure-none"));
            return;
        };
        if !loaded {
            hs_ui::form::centred_row(ui, |ui| {
                ui.spinner();
                ui.label(s.t("editor-structure-loading"));
            });
            return;
        }
        if rows.is_empty() {
            ui.label(egui::RichText::new(s.t("editor-structure-empty")).color(theme.text_muted));
            return;
        }
        const ROW: f32 = 24.0;
        let mut go: Option<&OutlineRow> = None;
        egui::ScrollArea::both()
            .id_salt(self.id.with("structure"))
            .auto_shrink([false, false])
            .show_rows(ui, ROW, rows.len(), |ui, range| {
                for row in &rows[range] {
                    let (rect, resp) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), ROW),
                        egui::Sense::click(),
                    );
                    if resp.hovered() {
                        ui.painter().rect_filled(rect, 4.0, theme.surface_hover);
                    }
                    let mut x = rect.left() + 6.0 + row.depth as f32 * 14.0;
                    let mid = rect.center().y;
                    let font = egui::FontId::proportional(14.0);
                    ui.painter().text(
                        egui::pos2(x, mid),
                        egui::Align2::LEFT_CENTER,
                        kind_icon(row.kind),
                        font.clone(),
                        kind_colour(row.kind, theme),
                    );
                    x += 22.0;
                    let name = ui.painter().text(
                        egui::pos2(x, mid),
                        egui::Align2::LEFT_CENTER,
                        &row.name,
                        font,
                        theme.text,
                    );
                    if !row.detail.is_empty() {
                        ui.painter().text(
                            egui::pos2(name.right() + 8.0, mid),
                            egui::Align2::LEFT_CENTER,
                            &row.detail,
                            egui::FontId::proportional(12.0),
                            theme.text_muted,
                        );
                    }
                    let label = row.name.clone();
                    resp.widget_info(move || {
                        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &label)
                    });
                    if resp
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        go = Some(row);
                    }
                }
            });
        if let (Some(row), Some(path)) = (go, path) {
            self.actions.push(LspAction::GoTo {
                path: path.to_path_buf(),
                line: row.line,
                col: row.col,
                enc,
            });
        }
    }

    /// Format the whole document through the server. Returns false when
    /// the server has no formatter.
    pub fn request_formatting(&mut self, path: &Path, buf: &Buffer, view: &EditorView) -> bool {
        self.flush(path, buf);
        let Some(client) = self.client_for(path) else {
            return false;
        };
        if !client.capabilities().formatting {
            return false;
        }
        let enc = client.encoding();
        let tx = self.reply_tx.clone();
        let wake = self.wake.clone();
        let p = path.to_path_buf();
        client.formatting(
            &hs_lsp::uri::from_path(path),
            view.language.indent.max(1) as u32,
            view.tab_inserts_spaces,
            Box::new(move |result| {
                let _ = tx.send(Reply::Formatting {
                    path: p,
                    enc,
                    result,
                });
                wake();
            }),
        );
        true
    }

    /// Open the rename prompt for the symbol at the cursor.
    pub fn start_rename(&mut self, path: &Path, buf: &Buffer, cursors: &Cursors) -> bool {
        let Some(client) = self.client_for(path) else {
            return false;
        };
        if !client.capabilities().rename {
            return false;
        }
        let at = cursors.primary().head;
        let text = buf.slice(word_start(buf, at), buf.word_end(at));
        self.rename = Some(RenamePrompt {
            path: path.to_path_buf(),
            pos: at,
            text,
            focus: true,
        });
        true
    }

    fn request_rename(&mut self, path: &Path, buf: &Buffer, at: usize, new_name: &str) {
        self.flush(path, buf);
        let Some(client) = self.client_for(path) else {
            return;
        };
        let enc = client.encoding();
        let tx = self.reply_tx.clone();
        let wake = self.wake.clone();
        client.rename(
            &hs_lsp::uri::from_path(path),
            Self::position(buf, at, enc),
            new_name,
            Box::new(move |result| {
                let _ = tx.send(Reply::Rename { enc, result });
                wake();
            }),
        );
    }

    // ---- UI ----------------------------------------------------------------

    /// Everything that follows the editor widget: completion triggers and
    /// keys, the completion list, hover, Ctrl+click, the rename prompt.
    #[allow(clippy::too_many_arguments)]
    pub fn after_show(
        &mut self,
        ui: &mut egui::Ui,
        s: &Services,
        theme: &Theme,
        path: Option<&Path>,
        buf: &mut Buffer,
        cursors: &mut Cursors,
        view: &mut EditorView,
        resp: &EditorResponse,
    ) {
        let Some(path) = path.filter(|p| self.has_server(p)) else {
            self.usages = None;
            self.hover = None;
            self.hover_pending = None;
            let Some(p) = path else {
                view.popup_open = false;
                self.completion = None;
                return;
            };
            // No language server: the list holds the file's own words.
            if let Some(t) = &resp.typed {
                if !t.chars().all(Buffer::is_word_char) {
                    self.completion = None;
                } else if self.completion.is_none() && self.complete_on_type {
                    self.request_completion(p, buf, cursors, None);
                }
            } else if resp.changed
                && self
                    .completion
                    .as_ref()
                    .is_some_and(|c| cursors.primary().head < c.anchor)
            {
                self.completion = None;
            }
            if resp.clicked {
                self.completion = None;
            }
            self.completion_keys(p, buf, cursors, view, resp);
            self.refilter(buf, cursors);
            view.popup_open = self
                .completion
                .as_ref()
                .is_some_and(|c| !c.filtered.is_empty());
            self.completion_popup(ui, s, theme, view);
            self.diagnostic_tooltip(ui, p, buf, resp);
            return;
        };
        // Typing: trigger or refine completion; any edit closes hover.
        if let Some(t) = &resp.typed {
            self.hover = None;
            self.hover_pending = None;
            let triggers = self
                .client_for(path)
                .map(|c| c.capabilities().completion_triggers)
                .unwrap_or_default();
            if triggers.iter().any(|tr| tr == t) {
                self.request_completion(path, buf, cursors, Some(t.as_str()));
            } else if t.chars().all(Buffer::is_word_char) {
                let open = self.completion.as_ref().is_some_and(|c| c.path == path);
                if open {
                    if self.completion.as_ref().is_some_and(|c| c.is_incomplete) {
                        self.request_completion(path, buf, cursors, None);
                    }
                } else if self.complete_on_type {
                    self.request_completion(path, buf, cursors, None);
                }
            } else {
                self.completion = None;
            }
        } else if resp.changed {
            // Backspace and the like: the list stays while the word is
            // still being edited and goes when the cursor left it.
            if let Some(c) = &self.completion
                && cursors.primary().head < c.anchor
            {
                self.completion = None;
            }
            self.hover = None;
        }
        if resp.clicked {
            self.completion = None;
            self.hover = None;
        }
        // The usages popup: its keys, and what closes it.
        if resp.clicked
            || resp.changed
            || resp.typed.is_some()
            || self.usages.as_ref().is_some_and(|u| u.path != path)
        {
            self.usages = None;
        }
        let mut go_usage: Option<usize> = None;
        // The view hands the list's keys over while it has the keyboard;
        // when something else has it (the popup was asked for from the
        // palette), they are read where they arrive.
        let usage_keys: Vec<egui::Key> = if self.usages.is_none() {
            Vec::new()
        } else if resp.focused {
            resp.popup_keys.clone()
        } else {
            use egui::Key as K;
            ui.input(|i| {
                [
                    K::ArrowDown,
                    K::ArrowUp,
                    K::PageDown,
                    K::PageUp,
                    K::Enter,
                    K::Escape,
                ]
                .into_iter()
                .filter(|k| i.key_pressed(*k))
                .collect()
            })
        };
        if let Some(u) = self.usages.as_mut() {
            let n = u.rows.len();
            for k in &usage_keys {
                match k {
                    egui::Key::ArrowDown => u.selected = (u.selected + 1) % n,
                    egui::Key::ArrowUp => u.selected = (u.selected + n - 1) % n,
                    egui::Key::PageDown => u.selected = (u.selected + USAGES_ROWS).min(n - 1),
                    egui::Key::PageUp => u.selected = u.selected.saturating_sub(USAGES_ROWS),
                    egui::Key::Enter => go_usage = Some(u.selected),
                    _ => {}
                }
            }
            u.scroll = u
                .scroll
                .clamp((u.selected + 1).saturating_sub(USAGES_ROWS), u.selected);
        }
        if let Some(i) = self.usages_popup(ui, s, theme, view).or(go_usage) {
            if let Some(row) = self.usages.as_ref().and_then(|u| u.rows.get(i)) {
                self.actions.push(LspAction::GoTo {
                    path: row.loc.path.clone(),
                    line: row.loc.line,
                    col: row.loc.col,
                    enc: row.loc.enc,
                });
            }
            self.usages = None;
        }
        if self.usages.is_some() && usage_keys.contains(&egui::Key::Escape) {
            self.usages = None;
        }
        if resp.ctrl_clicked {
            self.request_click(path, buf, cursors.primary().head);
        }
        if resp.ctrl_alt_clicked
            && !self.request_target(Target::Implementation, path, buf, cursors.primary().head)
        {
            self.actions.push(LspAction::Toast(
                ToastLevel::Info,
                s.t("editor-navigate-unsupported"),
            ));
        }
        self.completion_keys(path, buf, cursors, view, resp);
        if self.hover.as_ref().is_some_and(|h| h.sticky)
            && (resp.popup_keys.contains(&egui::Key::Escape)
                || ui.input(|i| i.key_pressed(egui::Key::Escape)))
        {
            self.hover = None;
        }
        self.refilter(buf, cursors);
        view.popup_open = self.usages.is_some()
            || self
                .completion
                .as_ref()
                .is_some_and(|c| !c.filtered.is_empty() || c.loading);
        self.completion_popup(ui, s, theme, view);
        self.hover_logic(ui, s, theme, path, buf, resp);
        self.diagnostic_tooltip(ui, path, buf, resp);
        self.rename_modal(ui, s, buf);
    }

    /// The completion list's own frame work: a cursor that left its line
    /// closes it, then the keys the view handed over while it was open.
    fn completion_keys(
        &mut self,
        path: &Path,
        buf: &mut Buffer,
        cursors: &mut Cursors,
        view: &mut EditorView,
        resp: &EditorResponse,
    ) {
        // A cursor that left the completion's line closes it.
        if let Some(c) = &self.completion {
            let head = cursors.primary().head;
            if c.path != path
                || head < c.anchor
                || buf.char_to_line_col(head).0 != buf.char_to_line_col(c.anchor).0
            {
                self.completion = None;
            }
        }
        // Keys the view handed over while the list was open.
        let mut accept = self.pending_accept.take();
        let mut close = false;
        if let Some(c) = self.completion.as_mut() {
            for k in &resp.popup_keys {
                let n = c.filtered.len();
                match k {
                    egui::Key::Escape => close = true,
                    egui::Key::ArrowDown if n > 0 => c.selected = (c.selected + 1) % n,
                    egui::Key::ArrowUp if n > 0 => c.selected = (c.selected + n - 1) % n,
                    egui::Key::PageDown if n > 0 => {
                        c.selected = (c.selected + COMPLETION_ROWS).min(n - 1)
                    }
                    egui::Key::PageUp if n > 0 => {
                        c.selected = c.selected.saturating_sub(COMPLETION_ROWS)
                    }
                    egui::Key::Enter | egui::Key::Tab => {
                        if n > 0 {
                            accept = Some(c.filtered[c.selected]);
                        } else {
                            close = true;
                        }
                    }
                    _ => {}
                }
            }
        }
        if close {
            self.completion = None;
        }
        if let Some(i) = accept {
            self.accept_completion(i, buf, cursors, view);
        }
    }

    /// The usages popup beside the cursor: a heading, then a row a usage -
    /// its line of code, and the file and line at the right. The row that
    /// was clicked.
    fn usages_popup(
        &self,
        ui: &mut egui::Ui,
        s: &Services,
        theme: &Theme,
        view: &EditorView,
    ) -> Option<usize> {
        let u = self.usages.as_ref()?;
        let rect = view.cursor_rect?;
        let font = egui::FontId::new(view.font_size, hs_ui::fonts::editor_family());
        let small = egui::FontId::proportional((view.font_size - 1.0).max(9.0));
        let row_h = ui.fonts_mut(|fonts| fonts.row_height(&font)) + 6.0;
        let screen = ui.ctx().content_rect();
        let width = 640.0_f32.min(screen.width() - 16.0);
        let rows = u.rows.len().min(USAGES_ROWS);
        let height = (rows + 1) as f32 * row_h + 12.0;
        let below = rect.bottom() + height + 4.0 <= screen.bottom();
        let x =
            (rect.left() - 8.0).clamp(screen.left(), (screen.right() - width).max(screen.left()));
        let y = if below {
            rect.bottom() + 2.0
        } else {
            (rect.top() - height - 2.0).max(screen.top())
        };
        let mut clicked = None;
        egui::Area::new(self.id.with("usages"))
            .order(egui::Order::Foreground)
            .fixed_pos(egui::pos2(x, y))
            .constrain(true)
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style())
                    .fill(theme.surface)
                    .stroke(egui::Stroke::new(1.0, theme.border))
                    .inner_margin(4.0)
                    .show(ui, |ui| {
                        ui.set_width(width);
                        ui.spacing_mut().item_spacing.y = 0.0;
                        let (head, _) =
                            ui.allocate_exact_size(egui::vec2(width, row_h), egui::Sense::hover());
                        ui.painter().text(
                            egui::pos2(head.left() + 6.0, head.center().y),
                            egui::Align2::LEFT_CENTER,
                            s.i18n
                                .t_args("editor-usages-title", &[("n", &u.rows.len().to_string())]),
                            egui::FontId::proportional(view.font_size),
                            theme.text,
                        );
                        ui.separator();
                        let end = (u.scroll + USAGES_ROWS).min(u.rows.len());
                        for i in u.scroll..end {
                            let row = &u.rows[i];
                            let (r, resp) = ui.allocate_exact_size(
                                egui::vec2(width, row_h),
                                egui::Sense::click(),
                            );
                            let selected = i == u.selected;
                            if selected || resp.hovered() {
                                ui.painter().rect_filled(
                                    r,
                                    egui::CornerRadius::same(3),
                                    if selected {
                                        theme.accent.linear_multiply(0.35)
                                    } else {
                                        theme.surface_hover
                                    },
                                );
                            }
                            let place = format!(
                                "{}:{}",
                                row.loc
                                    .path
                                    .file_name()
                                    .map(|n| n.to_string_lossy())
                                    .unwrap_or_default(),
                                row.loc.line + 1
                            );
                            let place_w = (width - 12.0) * 0.38;
                            let place = truncate_to(&place, &small, place_w, ui);
                            let code =
                                truncate_to(&row.text, &font, width - 12.0 - place_w - 12.0, ui);
                            let painter = ui.painter();
                            painter.text(
                                egui::pos2(r.left() + 6.0, r.center().y),
                                egui::Align2::LEFT_CENTER,
                                code,
                                font.clone(),
                                theme.text,
                            );
                            painter.text(
                                egui::pos2(r.right() - 6.0, r.center().y),
                                egui::Align2::RIGHT_CENTER,
                                place,
                                small.clone(),
                                theme.text_muted,
                            );
                            if resp.clicked() {
                                clicked = Some(i);
                            }
                        }
                    });
            });
        clicked
    }

    fn refilter(&mut self, buf: &Buffer, cursors: &Cursors) {
        let Some(c) = self.completion.as_mut() else {
            return;
        };
        let head = cursors.primary().head;
        let prefix = buf.slice(c.anchor, head).to_lowercase();
        let before = c.filtered.get(c.selected).copied();
        c.filtered = ranked(&c.items, &prefix);
        c.selected = before
            .and_then(|b| c.filtered.iter().position(|&i| i == b))
            .unwrap_or(0);
        if c.selected < c.scroll || c.selected >= c.scroll + COMPLETION_ROWS {
            c.scroll = c.selected.saturating_sub(COMPLETION_ROWS / 2);
        }
    }

    fn accept_completion(
        &mut self,
        index: usize,
        buf: &mut Buffer,
        cursors: &mut Cursors,
        view: &mut EditorView,
    ) {
        let Some(c) = self.completion.take() else {
            return;
        };
        let Some(item) = c.items.get(index) else {
            return;
        };
        let head = cursors.primary().head;
        let lines = BufLines(buf);
        let edit = item.edit();
        let raw = match &edit {
            Some(te) => te.new_text.clone(),
            None => item.insert_text().to_string(),
        };
        let start = match &edit {
            Some(te) => text::range_to_chars(&lines, te.range, c.enc).0.min(head),
            None => c.anchor.min(head),
        };
        let mut edits: Vec<(usize, usize, String)> = item
            .additional_text_edits
            .iter()
            .map(|e| {
                let (s, en) = text::range_to_chars(&lines, e.range, c.enc);
                (s, en, e.new_text.clone())
            })
            .collect();
        if item.is_snippet() {
            view.insert_snippet(buf, cursors, edits, (start, head), &raw);
            return;
        }
        let mut cursor = start + raw.chars().count();
        for (s, e, t) in &edits {
            if *e <= start {
                cursor = cursor + t.chars().count() - (e - s);
            }
        }
        edits.push((start, head, raw));
        edits.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
        view.apply_edits(buf, cursors, &edits, Some(cursor));
    }

    fn completion_popup(
        &mut self,
        ui: &mut egui::Ui,
        s: &Services,
        theme: &Theme,
        view: &EditorView,
    ) {
        let id = self.id;
        let Some(c) = self.completion.as_ref() else {
            return;
        };
        if c.filtered.is_empty() && !c.loading {
            return;
        }
        let Some(rect) = view.cursor_rect else {
            return;
        };
        let font = egui::FontId::new(view.font_size, hs_ui::fonts::editor_family());
        let row_h = ui.fonts_mut(|fonts| fonts.row_height(&font)) + 6.0;
        let screen = ui.ctx().content_rect();
        let width = 460.0_f32.min(screen.width() - 16.0);
        let rows = c.filtered.len().clamp(1, COMPLETION_ROWS);
        let height = rows as f32 * row_h + 8.0;
        let below = rect.bottom() + height + 4.0 <= screen.bottom();
        let x =
            (rect.left() - 8.0).clamp(screen.left(), (screen.right() - width).max(screen.left()));
        let y = if below {
            rect.bottom() + 2.0
        } else {
            (rect.top() - height - 2.0).max(screen.top())
        };
        let mut clicked: Option<usize> = None;
        let selected_doc = c
            .filtered
            .get(c.selected)
            .and_then(|&i| c.items.get(i))
            .and_then(|it| {
                let mut parts = Vec::new();
                if let Some(d) = &it.detail {
                    parts.push(d.trim().to_string());
                }
                if let Some(d) = it.documentation_text() {
                    parts.push(d.trim().to_string());
                }
                (!parts.is_empty()).then(|| parts.join("\n\n"))
            });
        let small = egui::FontId::proportional((view.font_size - 1.0).max(9.0));
        egui::Area::new(id.with("completion"))
            .order(egui::Order::Foreground)
            .fixed_pos(egui::pos2(x, y))
            .constrain(true)
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style())
                    .fill(theme.surface)
                    .stroke(egui::Stroke::new(1.0, theme.border))
                    .inner_margin(4.0)
                    .show(ui, |ui| {
                        ui.set_width(width);
                        ui.spacing_mut().item_spacing.y = 0.0;
                        if c.filtered.is_empty() {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(s.t("editor-completion-loading"))
                                        .color(theme.text_muted),
                                )
                                .selectable(false),
                            );
                            return;
                        }
                        let end = (c.scroll + COMPLETION_ROWS).min(c.filtered.len());
                        for row in c.scroll..end {
                            let i = c.filtered[row];
                            let item = &c.items[i];
                            let (r, resp) = ui.allocate_exact_size(
                                egui::vec2(width, row_h),
                                egui::Sense::click(),
                            );
                            let selected = row == c.selected;
                            if selected || resp.hovered() {
                                ui.painter().rect_filled(
                                    r,
                                    egui::CornerRadius::same(3),
                                    if selected {
                                        theme.accent.linear_multiply(0.35)
                                    } else {
                                        theme.surface_hover
                                    },
                                );
                            }
                            let kind = item.kind_name();
                            let ty = r.center().y;
                            let painter = ui.painter();
                            painter.text(
                                egui::pos2(r.left() + 6.0, ty),
                                egui::Align2::LEFT_CENTER,
                                kind_icon(kind),
                                egui::FontId::proportional(view.font_size),
                                kind_colour(kind, theme),
                            );
                            let label_colour = if item.deprecated == Some(true) {
                                theme.text_muted
                            } else {
                                theme.text
                            };
                            let label_w = (width - 36.0) * 0.6;
                            let label = truncate_to(&item.label, &font, label_w, ui);
                            painter.text(
                                egui::pos2(r.left() + 28.0, ty),
                                egui::Align2::LEFT_CENTER,
                                label,
                                font.clone(),
                                label_colour,
                            );
                            if let Some(d) = &item.detail {
                                let detail = truncate_to(
                                    d.lines().next().unwrap_or("").trim(),
                                    &small,
                                    width - 36.0 - label_w - 8.0,
                                    ui,
                                );
                                painter.text(
                                    egui::pos2(r.right() - 6.0, ty),
                                    egui::Align2::RIGHT_CENTER,
                                    detail,
                                    small.clone(),
                                    theme.text_muted,
                                );
                            }
                            if resp.clicked() {
                                clicked = Some(i);
                            }
                        }
                        if c.filtered.len() > COMPLETION_ROWS {
                            ui.add_space(2.0);
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(format!(
                                        "{}/{}",
                                        c.selected + 1,
                                        c.filtered.len()
                                    ))
                                    .small()
                                    .color(theme.text_muted),
                                )
                                .selectable(false),
                            );
                        }
                    });
            });
        // The selected item's documentation beside the list.
        if let Some(doc) = selected_doc {
            let dx = x + width + 6.0;
            let dw = 360.0_f32.min((screen.right() - dx - 8.0).max(120.0));
            let pos = if dx + 120.0 < screen.right() {
                egui::pos2(dx, y)
            } else {
                egui::pos2((x - 366.0).max(screen.left()), y)
            };
            let font_size = view.font_size;
            egui::Area::new(id.with("completion-doc"))
                .order(egui::Order::Foreground)
                .fixed_pos(pos)
                .constrain(true)
                .show(ui.ctx(), |ui| {
                    egui::Frame::popup(ui.style())
                        .fill(theme.surface)
                        .stroke(egui::Stroke::new(1.0, theme.border))
                        .show(ui, |ui| {
                            ui.set_width(dw);
                            ui.set_max_height(260.0);
                            egui::ScrollArea::vertical()
                                .id_salt(id.with("completion-doc-scroll"))
                                .show(ui, |ui| {
                                    markdown(ui, theme, &doc, font_size);
                                });
                        });
                });
        }
        if clicked.is_some() {
            // A click accepts, like Enter, on the next frame.
            self.pending_accept = clicked;
        }
    }

    fn hover_logic(
        &mut self,
        ui: &mut egui::Ui,
        s: &Services,
        theme: &Theme,
        path: &Path,
        buf: &Buffer,
        resp: &EditorResponse,
    ) {
        let enc = self
            .client_for(path)
            .map(|c| c.encoding())
            .unwrap_or_default();
        // Dwell on a symbol asks the server once.
        if let (Some(ch), Some(pos)) = (resp.hover_char, resp.hover_pos)
            && self.completion.is_none()
        {
            let word = (word_start(buf, ch), buf.word_end(ch));
            if word.0 == word.1 {
                self.hover_pending = None;
            } else {
                let mut pending = self.hover_pending.take().unwrap_or(HoverPending {
                    char: ch,
                    since: Instant::now(),
                    requested: false,
                });
                if !(word.0 <= pending.char && pending.char < word.1) {
                    pending = HoverPending {
                        char: ch,
                        since: Instant::now(),
                        requested: false,
                    };
                }
                let already = self
                    .hover
                    .as_ref()
                    .is_some_and(|h| h.path == path && h.range.0 <= ch && ch < h.range.1);
                let ask = !pending.requested && !already && pending.since.elapsed() >= HOVER_DWELL;
                if ask {
                    pending.requested = true;
                } else if !pending.requested && !already {
                    ui.ctx().request_repaint_after(HOVER_DWELL);
                }
                self.hover_pending = Some(pending);
                if ask {
                    self.request_hover(path, buf, ch, egui::pos2(pos.x, pos.y + 18.0), false);
                }
            }
        }
        // Resolve the server's range once against the buffer.
        if let Some(r) = self.hover_range_pending.take()
            && let Some(h) = self.hover.as_mut()
        {
            h.range = text::range_to_chars(&BufLines(buf), r, enc);
            if h.range.1 <= h.range.0 {
                h.range.1 = h.range.0 + 1;
            }
        } else if let Some(h) = self.hover.as_mut()
            && h.range.1 == h.range.0 + 1
        {
            let ch = h.range.0;
            h.range = (word_start(buf, ch), buf.word_end(ch).max(ch + 1));
        }
        let Some(h) = &self.hover else {
            return;
        };
        if h.path != path {
            self.hover = None;
            return;
        }
        let popup_id = self.id.with("hover");
        let pointer_over_popup = ui
            .ctx()
            .read_response(popup_id)
            .is_some_and(|r| r.contains_pointer());
        let over_range = resp
            .hover_char
            .is_some_and(|c| c >= h.range.0 && c < h.range.1);
        if !h.sticky && !over_range && !pointer_over_popup {
            self.hover = None;
            return;
        }
        let text = h.text.clone();
        let pos = h.pos;
        let width = 520.0_f32.min(ui.ctx().content_rect().width() - 16.0);
        let font_size = s.settings.read().editor.font_size;
        egui::Area::new(popup_id)
            .order(egui::Order::Tooltip)
            .fixed_pos(pos)
            .constrain(true)
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style())
                    .fill(theme.surface)
                    .stroke(egui::Stroke::new(1.0, theme.border))
                    .show(ui, |ui| {
                        ui.set_max_width(width);
                        ui.set_max_height(320.0);
                        egui::ScrollArea::vertical()
                            .id_salt(popup_id.with("scroll"))
                            .show(ui, |ui| {
                                markdown(ui, theme, &text, font_size);
                            });
                    });
            });
    }

    /// The diagnostic under the mouse as a tooltip.
    fn diagnostic_tooltip(
        &self,
        ui: &mut egui::Ui,
        path: &Path,
        buf: &Buffer,
        resp: &EditorResponse,
    ) {
        let (Some(ch), Some(pos)) = (resp.hover_char, resp.hover_pos) else {
            return;
        };
        if self.hover.is_some() || self.completion.is_some() {
            return;
        }
        let msgs = self.messages_at(path, buf, ch);
        if msgs.is_empty() {
            return;
        }
        egui::Area::new(self.id.with("diag-tip"))
            .order(egui::Order::Tooltip)
            .fixed_pos(pos + egui::vec2(0.0, 18.0))
            .constrain(true)
            .interactable(false)
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_max_width(480.0);
                    for m in msgs {
                        ui.label(m);
                    }
                });
            });
    }

    fn rename_modal(&mut self, ui: &mut egui::Ui, s: &Services, buf: &Buffer) {
        let Some(mut prompt) = self.rename.take() else {
            return;
        };
        let mut done = false;
        let mut cancel = false;
        let modal = egui::Modal::new(self.id.with("rename")).show(ui.ctx(), |ui| {
            ui.set_width(380.0);
            ui.heading(s.t("editor-rename-symbol"));
            ui.add_space(6.0);
            let r = ui.add(hs_ui::form::line_edit(&mut prompt.text).desired_width(f32::INFINITY));
            if prompt.focus {
                r.request_focus();
                prompt.focus = false;
            }
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                done = true;
            }
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new(s.t("editor-rename-symbol-hint"))
                    .small()
                    .weak(),
            );
            ui.add_space(10.0);
            hs_ui::dialog::button_row(ui, |ui| {
                if ui.button(format!("{} {}", ph::CHECK, s.t("ok"))).clicked() {
                    done = true;
                }
                if ui.button(format!("{} {}", ph::X, s.t("cancel"))).clicked() {
                    cancel = true;
                }
            });
        });
        if modal.should_close() {
            cancel = true;
        }
        if done {
            let name = prompt.text.trim().to_string();
            if !name.is_empty() {
                self.request_rename(&prompt.path, buf, prompt.pos, &name);
            }
        } else if !cancel {
            self.rename = Some(prompt);
        }
    }

    /// The Problems / References panel. Draw it as a bottom panel of the
    /// editor area when `panel_open`.
    pub fn panel_ui(
        &mut self,
        ui: &mut egui::Ui,
        s: &Services,
        theme: &Theme,
        root: Option<&Path>,
    ) {
        let mut go: Option<(PathBuf, u32, u32, Encoding)> = None;
        let mut close = false;
        let mut show_problems = false;
        ui.horizontal(|ui| {
            let title = match &self.panel {
                PanelMode::Problems => {
                    let (e, w) = self.counts();
                    format!(
                        "{}   {} {e}   {} {w}",
                        s.t("editor-problems"),
                        ph::X_CIRCLE,
                        ph::WARNING
                    )
                }
                PanelMode::Locations { title, .. } => title.clone(),
            };
            ui.label(egui::RichText::new(title).strong());
            if matches!(self.panel, PanelMode::Locations { .. })
                && ui
                    .small_button(format!("{} {}", ph::WARNING, s.t("editor-problems")))
                    .tip(s.t("editor-problems-tip"))
                    .clicked()
            {
                show_problems = true;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button(ph::X).tip(s.t("close")).clicked() {
                    close = true;
                }
            });
        });
        ui.separator();
        let rel = |p: &Path| -> String {
            root.and_then(|r| p.strip_prefix(r).ok())
                .map(|r| r.to_string_lossy().to_string())
                .unwrap_or_else(|| p.to_string_lossy().to_string())
        };
        egui::ScrollArea::vertical()
            .id_salt(self.id.with("panel-scroll"))
            .auto_shrink([false, false])
            .show(ui, |ui| match &self.panel {
                PanelMode::Problems => {
                    let mut rows: Vec<(&PathBuf, Encoding, &Diagnostic)> = self
                        .diagnostics
                        .iter()
                        .chain(&self.unformatted)
                        .flat_map(|(p, (enc, list))| list.iter().map(move |d| (p, *enc, d)))
                        .collect();
                    rows.sort_by(|a, b| a.0.cmp(b.0).then(a.2.range.start.cmp(&b.2.range.start)));
                    if rows.is_empty() {
                        ui.label(
                            egui::RichText::new(s.t("editor-problems-none"))
                                .color(theme.text_muted),
                        );
                    }
                    for (p, enc, d) in rows {
                        let (icon, colour) = match d.severity() {
                            Severity::Error => (ph::X_CIRCLE, theme.error),
                            Severity::Warning => (ph::WARNING, theme.warning),
                            _ => (ph::INFO, theme.secondary),
                        };
                        let text = format!(
                            "{}   {}:{}:{}",
                            d.message.lines().next().unwrap_or(""),
                            rel(p),
                            d.range.start.line + 1,
                            d.range.start.character + 1
                        );
                        let r = ui.horizontal(|ui| {
                            ui.colored_label(colour, icon);
                            ui.add(egui::Label::new(text).truncate().selectable(false))
                        });
                        let r = r.inner.union(r.response);
                        if r.interact(egui::Sense::click()).clicked() {
                            go =
                                Some((p.clone(), d.range.start.line, d.range.start.character, enc));
                        }
                    }
                }
                PanelMode::Locations { items, .. } => {
                    for l in items {
                        let text = format!("{}:{}:{}", rel(&l.path), l.line + 1, l.col + 1);
                        if ui
                            .add(
                                egui::Label::new(text)
                                    .truncate()
                                    .selectable(false)
                                    .sense(egui::Sense::click()),
                            )
                            .clicked()
                        {
                            go = Some((l.path.clone(), l.line, l.col, l.enc));
                        }
                    }
                }
            });
        if let Some((path, line, col, enc)) = go {
            self.actions.push(LspAction::GoTo {
                path,
                line,
                col,
                enc,
            });
        }
        if show_problems {
            self.panel = PanelMode::Problems;
        }
        if close {
            self.panel_open = false;
        }
    }

    pub fn toggle_problems(&mut self) {
        if self.panel_open && matches!(self.panel, PanelMode::Problems) {
            self.panel_open = false;
        } else {
            self.panel = PanelMode::Problems;
            self.panel_open = true;
        }
    }

    /// `registry::resolve` for `language`, from memory while the answer is
    /// younger than [`RESOLVED_TTL`].
    fn resolve_cached(&self, language: &str) -> Option<Resolved> {
        self.resolved.get(language, std::time::Instant::now(), || {
            hs_lsp::registry::resolve(language, &self.overrides)
        })
    }

    /// The status-bar segment for a file: the server's state, or how to
    /// install one: `(text, tooltip, busy)`. `None` when there is nothing
    /// to say (servers off, a language without one).
    pub fn status(&self, s: &Services, path: Option<&Path>, language: &str) -> Option<LspStatus> {
        if !self.enabled {
            return None;
        }
        let path = path?;
        if let Some(d) = self.docs.get(path)
            && let Some(srv) = self.servers.get(&d.server)
        {
            let busy = !srv.progress.is_empty() || !srv.ready;
            let text = if let Some(e) = &srv.error {
                format!("{} {}: {e}", ph::WARNING, srv.spec.id)
            } else if let Some(p) = srv.progress.values().next() {
                format!("{} {}: {p}", ph::CIRCLE_NOTCH, srv.spec.id)
            } else if !srv.ready {
                s.i18n
                    .t_args("editor-lsp-starting", &[("server", &srv.spec.id)])
            } else {
                format!("{} {}", ph::CHECK, srv.spec.id)
            };
            let tip = s.i18n.t_args(
                "editor-lsp-tip",
                &[("server", &srv.spec.id), ("command", &srv.spec.command)],
            );
            return Some(LspStatus {
                text,
                tip,
                busy,
                install: None,
            });
        }
        let spec = self.resolve_cached(language)?;
        if spec.path.is_some() {
            // Installed, but this file has no server session (no project).
            return None;
        }
        Some(LspStatus {
            text: format!("{} {}", ph::WARNING, spec.id),
            tip: s.i18n.t_args(
                "editor-lsp-missing-tip",
                &[
                    ("language", language),
                    ("server", &spec.id),
                    ("install", &spec.install),
                ],
            ),
            busy: false,
            install: Some(Install {
                server: spec.id.clone(),
                command: spec.install_command.clone(),
                url: spec.install_url.clone(),
            }),
        })
    }
}

impl Drop for Lsp {
    fn drop(&mut self) {
        self.shutdown_all();
    }
}

/// Start of the identifier `at` is in or right after.
fn word_start(buf: &Buffer, at: usize) -> usize {
    if at > 0 && buf.char_at(at - 1).is_some_and(Buffer::is_word_char) {
        buf.word_start(at - 1)
    } else if buf.char_at(at).is_some_and(Buffer::is_word_char) {
        buf.word_start(at)
    } else {
        at
    }
}

/// What fits `prefix` (in lower case), the best first: what starts with
/// it, what holds it, what has its letters in order; within these as the
/// server sorts them.
fn ranked(items: &[CompletionItem], prefix: &str) -> Vec<usize> {
    let mut scored: Vec<(u8, &str, usize)> = items
        .iter()
        .enumerate()
        .filter_map(|(i, item)| {
            let key = item.filter_key().to_lowercase();
            let tier = if prefix.is_empty() {
                u8::from(item.preselect != Some(true))
            } else if key.starts_with(prefix) {
                0
            } else if key.contains(prefix) {
                1
            } else if is_subsequence(prefix, &key) {
                2
            } else {
                return None;
            };
            Some((tier, item.sort_text.as_deref().unwrap_or(&item.label), i))
        })
        .collect();
    scored.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(b.1)));
    scored.truncate(MAX_ITEMS);
    scored.into_iter().map(|(_, _, i)| i).collect()
}

/// The user's snippets for a file's language. They come first among those
/// that fit what is typed as well: the user made them for this.
fn snippet_items(snippets: &[hs_core::settings::Snippet], path: &Path) -> Vec<CompletionItem> {
    let language = hs_editor::languages::detect(&path.to_string_lossy()).name;
    snippets
        .iter()
        .filter(|s| s.language == language && !s.prefix.trim().is_empty())
        .map(|s| CompletionItem {
            label: s.prefix.trim().to_string(),
            kind: Some(15),
            detail: (!s.description.is_empty()).then(|| s.description.clone()),
            sort_text: Some(String::new()),
            insert_text: Some(s.body.clone()),
            insert_text_format: Some(2),
            ..Default::default()
        })
        .collect()
}

/// The most words of a file the completion list is given.
const MAX_WORDS: usize = 400;
/// How far from the cursor a file's words are read, each way.
const WORD_REACH: usize = 200_000;

/// The file's own words as completion items (FEAT-0195): every name of
/// three characters or more that starts with a letter or `_`, once, the
/// nearest the cursor first - except the word being typed, which lies
/// between `anchor` and `head`.
fn word_items(buf: &Buffer, anchor: usize, head: usize) -> Vec<CompletionItem> {
    let from = anchor.saturating_sub(WORD_REACH);
    let to = (head + WORD_REACH).min(buf.len_chars());
    let text = buf.slice(from, to);
    let mut found: Vec<(usize, &str)> = Vec::new();
    let mut start: Option<(usize, usize)> = None; // (byte, char) of a word
    for (at, (byte, c)) in (from..).zip(text.char_indices().chain([(text.len(), ' ')])) {
        match (Buffer::is_word_char(c), start) {
            (true, None) => start = Some((byte, at)),
            (false, Some((b, ch))) => {
                start = None;
                let word = &text[b..byte];
                if ch != anchor
                    && at - ch >= 3
                    && word.starts_with(|c: char| c.is_alphabetic() || c == '_')
                {
                    found.push((ch.abs_diff(head), word));
                }
            }
            _ => {}
        }
    }
    found.sort_by_key(|(far, _)| *far);
    let mut seen = std::collections::HashSet::new();
    found.retain(|(_, word)| seen.insert(*word));
    found.truncate(MAX_WORDS);
    found
        .into_iter()
        .enumerate()
        .filter_map(|(i, (_, word))| {
            serde_json::from_value(serde_json::json!({
                "label": word,
                "kind": 1,
                "sortText": format!("{i:04}"),
            }))
            .ok()
        })
        .collect()
}

/// A Java server's diagnostic that says it cannot read the JDK it was
/// given: it is older than that JDK (BUG-0178).
fn jdk_unreadable(message: &str) -> bool {
    message.contains("java.lang.Object cannot be resolved")
        || message.contains("Unbound classpath container: 'JRE System Library")
}

/// A server that was started, has not failed and has not said it is
/// ready: what is asked of it now has to wait (BUG-0182).
fn is_starting(srv: &Server) -> bool {
    !srv.ready && srv.error.is_none()
}

fn is_subsequence(needle: &str, hay: &str) -> bool {
    let mut it = hay.chars();
    needle.chars().all(|c| it.any(|h| h == c))
}

pub(crate) fn kind_icon(kind: &str) -> &'static str {
    match kind {
        "method" | "function" | "constructor" => ph::FUNCTION,
        "field" | "property" => ph::TAG,
        "variable" | "constant" | "value" => ph::CUBE,
        "class" | "struct" | "interface" | "type parameter" => ph::SHAPES,
        "module" | "folder" | "file" => ph::FOLDER,
        "enum" | "enum member" => ph::LIST_BULLETS,
        "keyword" => ph::KEY,
        "snippet" => ph::TEXT_T,
        "text" => ph::TEXT_AA,
        _ => ph::DOT,
    }
}

pub(crate) fn kind_colour(kind: &str, theme: &Theme) -> egui::Color32 {
    match kind {
        "method" | "function" | "constructor" => theme.secondary,
        "class" | "struct" | "interface" | "enum" | "type parameter" => theme.warning,
        "keyword" | "snippet" => theme.accent,
        _ => theme.text_muted,
    }
}

fn truncate_to(text: &str, font: &egui::FontId, max_w: f32, ui: &egui::Ui) -> String {
    let w = |t: &str| {
        ui.fonts_mut(|f| {
            f.layout_no_wrap(t.to_string(), font.clone(), egui::Color32::WHITE)
                .size()
                .x
        })
    };
    if w(text) <= max_w {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut n = chars.len();
    while n > 1 {
        n -= 1;
        let candidate: String = chars[..n].iter().collect::<String>() + "…";
        if w(&candidate) <= max_w {
            return candidate;
        }
    }
    "…".into()
}

/// Hover and documentation text: Markdown with fenced code in monospace.
fn markdown(ui: &mut egui::Ui, theme: &Theme, text: &str, font_size: f32) {
    let style = hs_editor::markdown::MarkdownStyle {
        dark: theme.dark,
        text: theme.text,
        muted: theme.text_muted,
        link: theme.accent,
        code_bg: theme.panel_bg,
        quote_bar: theme.border,
        base_size: font_size,
    };
    hs_editor::markdown::render(ui, text, &style);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// BUG-0182: a go-to asked while the server was starting did nothing
    /// and said nothing. A server that is neither ready nor failed is one
    /// to wait for; a failed one has its own message in the status bar.
    #[test]
    fn a_server_that_is_starting_is_one_to_wait_for() {
        let (_server_reads, client_writes) = std::io::pipe().unwrap();
        let (client_reads, _server_writes) = std::io::pipe().unwrap();
        let (tx, rx) = mpsc::channel();
        let mut srv = Server {
            client: Client::from_streams(
                "fake",
                client_reads,
                client_writes,
                None,
                Path::new("."),
                None,
                tx,
                Arc::new(|| {}),
            ),
            spec: Resolved {
                language: "java".into(),
                language_id: "java".into(),
                id: "jdtls".into(),
                command: "jdtls".into(),
                args: Vec::new(),
                install: String::new(),
                install_command: String::new(),
                install_url: String::new(),
                path: None,
            },
            rx,
            ready: false,
            error: None,
            progress: BTreeMap::new(),
            debug_plugin: false,
            jdk_warned: false,
        };
        assert!(is_starting(&srv));
        srv.error = Some("exited".into());
        assert!(!is_starting(&srv));
        srv.error = None;
        srv.ready = true;
        assert!(!is_starting(&srv));
    }

    /// BUG-0081: the status segment asked for the server on every frame,
    /// and every answer searched PATH. One search serves five seconds.
    #[test]
    fn a_resolved_server_is_asked_for_once_in_five_seconds() {
        let server = |id: &str| Resolved {
            language: "rust".into(),
            language_id: "rust".into(),
            id: id.into(),
            command: id.into(),
            args: Vec::new(),
            install: String::new(),
            install_command: String::new(),
            install_url: String::new(),
            path: None,
        };
        let cache = ResolveCache::default();
        let asked = std::cell::Cell::new(0);
        let ask = |id: &'static str| {
            let asked = &asked;
            move || {
                asked.set(asked.get() + 1);
                Some(server(id))
            }
        };
        let start = std::time::Instant::now();
        let later = |secs| start + std::time::Duration::from_secs(secs);
        assert_eq!(
            cache.get("rust", start, ask("first")).expect("a server").id,
            "first"
        );
        // Sixty frames a second for four seconds: one search.
        for _ in 0..240 {
            cache.get("rust", later(4), ask("second"));
        }
        assert_eq!(asked.get(), 1);
        // After five seconds PATH is searched again: a server installed
        // meanwhile is found.
        assert_eq!(
            cache
                .get("rust", later(6), ask("second"))
                .expect("a server")
                .id,
            "second"
        );
        assert_eq!(asked.get(), 2);
        // Another language is its own answer, and "no server" is kept too.
        assert!(cache.get("toml", later(6), || None).is_none());
        assert!(cache.get("toml", later(7), ask("never")).is_none());
        assert_eq!(asked.get(), 2);
        // New overrides: nothing kept is an answer any more.
        cache.clear();
        cache.get("rust", later(7), ask("third"));
        assert_eq!(asked.get(), 3);
    }

    /// CR-0117: a Ctrl+click on a use goes to the declaration; on the
    /// declaration itself - the server answers with where the click
    /// already is - it lists the usages instead.
    #[test]
    fn a_ctrl_click_on_the_declaration_itself_asks_for_its_usages() {
        use hs_lsp::types::{Location, Position, Range};
        let here = std::env::temp_dir().join("Pricing.java");
        let answer = |path: &Path| Location {
            uri: hs_lsp::uri::from_path(path),
            range: Range {
                start: Position::new(3, 9),
                end: Position::new(3, 16),
            },
        };
        // Inside the declared name, and at either end of it.
        for col in [9, 12, 16] {
            assert!(on_declaration(&answer(&here), &here, Position::new(3, col)));
        }
        // A use on another line, or past the name, goes to the declaration.
        assert!(!on_declaration(&answer(&here), &here, Position::new(8, 12)));
        assert!(!on_declaration(&answer(&here), &here, Position::new(3, 17)));
        assert!(!on_declaration(&answer(&here), &here, Position::new(3, 8)));
        // The same place in another file is a use too.
        let other = std::env::temp_dir().join("FlatPricing.java");
        assert!(!on_declaration(
            &answer(&other),
            &here,
            Position::new(3, 12)
        ));
    }

    fn row(depth: usize, kind: &'static str, name: &str, line: u32) -> OutlineRow {
        OutlineRow {
            depth,
            name: name.into(),
            detail: String::new(),
            kind,
            line,
            col: 4,
        }
    }

    /// FEAT-0191: the gutter asks about types and the methods declared
    /// directly in them - not fields, not a method's own locals, not a
    /// Rust `impl` block's methods (an "object" in the outline).
    #[test]
    fn the_gutter_asks_about_types_and_their_methods_only() {
        let rows = [
            row(0, "interface", "Pricing", 2),
            row(1, "method", "priceOf", 3),
            row(1, "constant", "RATE", 4),
            row(0, "class", "Flat", 7),
            row(1, "field", "flat", 8),
            row(1, "constructor", "Flat", 9),
            row(1, "method", "priceOf", 12),
            row(2, "variable", "x", 13),
            row(2, "class", "Local", 14),
            row(0, "object", "impl Pricing for Flat", 20),
            row(1, "method", "price_of", 21),
            row(0, "function", "main", 30),
            row(0, "struct", "Vat", 40),
        ];
        let got: Vec<(String, u32)> = impl_candidates(&rows)
            .into_iter()
            .map(|c| (c.name, c.line))
            .collect();
        let want = [
            ("Pricing", 2),
            ("priceOf", 3),
            ("Flat", 7),
            ("priceOf", 12),
            ("Local", 14),
        ];
        assert_eq!(
            got,
            want.map(|(n, l)| (n.to_string(), l)),
            "types and the methods directly in them"
        );
        // A huge file asks a bounded number of questions.
        let many: Vec<OutlineRow> = (0..500).map(|i| row(0, "class", "C", i)).collect();
        assert_eq!(impl_candidates(&many).len(), IMPL_MARKS_MAX);
    }

    /// FEAT-0191: a declaration wears the arrow when its implementations
    /// are anywhere but on its own line; a server that gives a method
    /// nothing overrides back as its own implementation earns it none.
    #[test]
    fn a_declaration_is_not_its_own_implementation() {
        use hs_lsp::types::{Location, Position, Range};
        let here = std::env::temp_dir().join("Pricing.java");
        let other = std::env::temp_dir().join("FlatPricing.java");
        let at = |path: &Path, line: u32| Location {
            uri: hs_lsp::uri::from_path(path),
            range: Range {
                start: Position::new(line, 4),
                end: Position::new(line, 9),
            },
        };
        assert!(!implemented_elsewhere(&[], &here, 3));
        assert!(!implemented_elsewhere(&[at(&here, 3)], &here, 3));
        assert!(implemented_elsewhere(&[at(&other, 3)], &here, 3));
        assert!(implemented_elsewhere(&[at(&here, 11)], &here, 3));
        assert!(implemented_elsewhere(
            &[at(&here, 3), at(&other, 10)],
            &here,
            3
        ));
    }

    /// FEAT-0192: each usage is listed with its line of code, read from
    /// the file, trimmed; a file that cannot be read still has its row.
    #[test]
    fn a_usage_is_listed_with_its_line_of_code() {
        use hs_lsp::types::{Location, Position, Range};
        let tmp = tempfile::tempdir().expect("tempdir");
        let file = tmp.path().join("Flat.java");
        std::fs::write(
            &file,
            "class Flat {\n    long price = pricing.priceOf(sku);\n}\n",
        )
        .expect("write");
        let gone = tmp.path().join("Gone.java");
        let at = |path: &Path, line: u32| Location {
            uri: hs_lsp::uri::from_path(path),
            range: Range {
                start: Position::new(line, 17),
                end: Position::new(line, 24),
            },
        };
        let rows = usage_rows(&[at(&file, 1), at(&gone, 5), at(&file, 0)], Encoding::Utf16);
        let got: Vec<(u32, u32, &str)> = rows
            .iter()
            .map(|r| (r.loc.line, r.loc.col, r.text.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                (1, 17, "long price = pricing.priceOf(sku);"),
                (5, 17, ""),
                (0, 17, "class Flat {"),
            ]
        );
        assert_eq!(rows[0].loc.path, crate::normalize_path(file.clone()));
        let many: Vec<Location> = (0..USAGES_MAX as u32 + 50).map(|_| at(&file, 1)).collect();
        assert_eq!(usage_rows(&many, Encoding::Utf16).len(), USAGES_MAX);
    }

    #[test]
    fn word_start_finds_the_identifier_under_or_before_the_cursor() {
        let buf = Buffer::from_text("let foo_bar = baz;");
        assert_eq!(word_start(&buf, 11), 4, "inside foo_bar");
        assert_eq!(word_start(&buf, 4), 4, "at its start");
        assert_eq!(word_start(&buf, 12), 12, "after a space");
        assert_eq!(word_start(&buf, 0), 0);
    }

    /// FEAT-0195: a file without a language server, or a server with
    /// nothing to say, still completes from the file's own words.
    #[test]
    fn a_snippet_is_offered_first_and_in_its_language_only() {
        let own = |language: &str, prefix: &str| hs_core::settings::Snippet {
            language: language.into(),
            prefix: prefix.into(),
            body: "test $0".into(),
            ..Default::default()
        };
        let list = [own("Rust", "test"), own("Python", "test"), own("Rust", " ")];
        let mine = snippet_items(&list, Path::new("src/a.rs"));
        assert_eq!(mine.len(), 1, "of its language, and with a word to type");
        assert!(mine[0].is_snippet());
        assert!(snippet_items(&list, Path::new("a.go")).is_empty());

        let word = |label: &str| CompletionItem {
            label: label.into(),
            sort_text: Some("0000".into()),
            ..Default::default()
        };
        let mut items = vec![word("test_a"), word("my_test")];
        items.extend(mine);
        let order = ranked(&items, "te");
        assert_eq!(order, [2, 0, 1], "a word that only holds it comes last");
        assert_eq!(ranked(&items, "my"), [1]);
    }

    #[test]
    fn a_files_own_words_are_offered_nearest_first_and_once() {
        let buf = Buffer::from_text("let total = price_of(sku);\nlet tax = total * to\n");
        let head = buf.len_chars() - 1;
        let labels: Vec<String> = word_items(&buf, head - 2, head)
            .into_iter()
            .map(|i| i.label)
            .collect();
        assert_eq!(labels, ["total", "tax", "let", "sku", "price_of"]);
        assert!(
            !labels.contains(&"to".to_string()),
            "not the word being typed"
        );
        assert!(word_items(&Buffer::from_text("a b 12 x9"), 0, 0).is_empty());
    }

    /// BUG-0178: the two things a Java server says when the JDK is newer
    /// than it can read - and nothing else is taken for one.
    #[test]
    fn a_java_server_that_cannot_read_the_jdk_is_recognised() {
        assert!(jdk_unreadable(
            "The type java.lang.Object cannot be resolved. It is indirectly referenced from required .class files"
        ));
        assert!(jdk_unreadable(
            "Unbound classpath container: 'JRE System Library [J2SE-1.5]' in project 'shop-core'"
        ));
        assert!(!jdk_unreadable("SpringApplication cannot be resolved"));
    }

    /// FEAT-0193: the class to debug is the one a configuration names,
    /// else the first the server found under the module's folder.
    #[test]
    fn the_main_class_to_debug_is_the_named_one_or_the_modules_first() {
        let found = serde_json::json!([
            {"mainClass": "shop.batch.Nightly", "projectName": "shop-batch",
             "filePath": "D:\\shop\\batch\\src\\main\\java\\shop\\batch\\Nightly.java"},
            {"mainClass": "shop.web.WebApp", "projectName": "shop-web",
             "filePath": "D:\\shop\\web\\src\\main\\java\\shop\\web\\WebApp.java"},
        ]);
        let pick = |want: Option<&str>, dir: &str| {
            pick_main_class(&found, want, Path::new(dir)).map(|(c, p)| format!("{c} in {p}"))
        };
        assert_eq!(
            pick(None, "D:/shop/web").as_deref(),
            Some("shop.web.WebApp in shop-web")
        );
        assert_eq!(
            pick(Some("shop.batch.Nightly"), "D:/shop/web").as_deref(),
            Some("shop.batch.Nightly in shop-batch")
        );
        assert_eq!(pick(None, "D:/shop/core"), None);
        assert_eq!(pick(Some("shop.Missing"), "D:/shop/web"), None);
        let args = java_launch_arguments(
            "shop.web.WebApp",
            "shop-web",
            &serde_json::json!([[], ["D:/shop/web/target/classes"]]),
            Path::new("D:/shop/web"),
        );
        assert_eq!(args["mainClass"], "shop.web.WebApp");
        assert_eq!(args["projectName"], "shop-web");
        assert_eq!(args["classPaths"][0], "D:/shop/web/target/classes");
        assert_eq!(args["modulePaths"], serde_json::json!([]));
    }

    #[test]
    fn subsequence_matching_is_loose_but_ordered() {
        assert!(is_subsequence("fb", "foo_bar"));
        assert!(!is_subsequence("bf", "foo_bar"));
        assert!(is_subsequence("", "x"));
    }

    #[test]
    fn buffer_lines_match_the_protocol_view() {
        let buf = Buffer::from_text("ab\r\ncd\n");
        let l = BufLines(&buf);
        assert_eq!(l.line(0), "ab");
        assert_eq!(l.line(1), "cd");
        // The buffer keeps LF inside and remembers CRLF for saving.
        assert_eq!(l.line_start_char(1), 3);
        assert_eq!(l.line_count(), 3);
    }
}
