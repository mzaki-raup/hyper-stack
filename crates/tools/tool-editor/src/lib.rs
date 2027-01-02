//! Code editor tool (docs/tools/editor.md): one window tab per project
//! (folder), titled with the folder's name, with the project tree in the
//! sidebar and the project's open files as a multi-row strip of file tabs
//! above the text. Files outside every project share an "Other Files" tab. Files open
//! with encodings and line endings, the watcher reports changes on disk,
//! Markdown files get a preview, and every project feeds the quick-open
//! palette.

use hs_ui::tip::TipExt;
use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant, SystemTime};

use hs_core::Services;
use hs_core::events::Event;
use hs_core::tool::{
    Accept, CommandDescriptor, DragItem, OpenRequest, QuickOpenItem, ToastLevel, Tool,
    ToolCategory, ToolContext, ToolDescriptor, ToolFactory,
};
use hs_editor::buffer::{Edit, EditKind, Encoding, Eol};
use hs_editor::view::{EditorTheme, EditorView};
use hs_editor::{Buffer, Cursor, Cursors, languages};
use hs_ui::fileicons;
use hs_ui::icons::ph;
use hs_ui::theme::Theme;
use hs_ui::tree::{TreeNode, TreeState};

mod ai_panel;
mod debug;
mod debugconfigs;
pub mod formatter;
mod git_ops;
mod git_view;
mod langver;
mod local_history;
mod lsp;
mod modules;
pub mod project;
mod runbar;
mod runconfigs;
mod terminal;
mod testrun;
mod testview;
mod toolwindows;
use local_history::LocalHistory;
use notify::Watcher;
use serde::{Deserialize, Serialize};

pub static DESCRIPTOR: ToolDescriptor = ToolDescriptor {
    id: "editor",
    title_key: "tool-editor",
    icon: ph::CODE,
    category: ToolCategory::Code,
    accepts: &[Accept::LocalFile, Accept::Text],
};

/// Files above this open read-only without highlighting.
const READ_ONLY_BYTES: u64 = 32 * 1024 * 1024;
/// Files above this are refused until the streaming mode exists.
const MAX_BYTES: u64 = 256 * 1024 * 1024;
const INDEX_CAP: usize = 10_000;
const SKIP_DIRS: &[&str] = &[
    ".git",
    "target",
    "node_modules",
    "HyperStackData",
    ".hg",
    ".svn",
];

pub struct EditorFactory;

impl ToolFactory for EditorFactory {
    fn descriptor(&self) -> &ToolDescriptor {
        &DESCRIPTOR
    }
    fn create(&self, services: &Services, restore: Option<serde_json::Value>) -> Box<dyn Tool> {
        let state: State = restore
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        Box::new(EditorTool::new(services, state))
    }
}

// ---- saved state -------------------------------------------------------------

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct State {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    projects: Vec<ProjectState>,
    #[serde(default)]
    active: usize,
    /// The sidebar shows Source Control instead of the project tree.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    source_control: bool,
    /// The side column's view when it is not Source Control: empty for
    /// the project tree, else `structure` or `build` (FEAT-0180).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    side: String,
    /// The side column is collapsed; its stripe stays.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    side_closed: bool,
    /// The side column and its stripe are both hidden.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    column_hidden: bool,
    /// Diffs side by side rather than inline.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    side_by_side: bool,
    /// Breakpoints per file (1-based lines).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    breakpoints: Vec<(PathBuf, Vec<u32>)>,
    // The layout before several projects: one file and one folder per tab.
    // Read once to migrate, never written.
    #[serde(default, skip_serializing)]
    path: Option<PathBuf>,
    #[serde(default, skip_serializing)]
    root: Option<PathBuf>,
    #[serde(default, skip_serializing)]
    preview: bool,
    #[serde(default, skip_serializing)]
    cursor: usize,
    #[serde(default, skip_serializing)]
    expanded: Vec<PathBuf>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
struct ProjectState {
    /// `None` is the "Other Files" group for files outside every project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    root: Option<PathBuf>,
    /// Folders expanded in the tree; only the user collapses them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    expanded: Vec<PathBuf>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    files: Vec<FileState>,
    #[serde(default)]
    active: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
struct FileState {
    path: PathBuf,
    #[serde(default)]
    cursor: usize,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    preview: bool,
    #[serde(default, skip_serializing_if = "Folded::is_none")]
    folded: Folded,
}

/// The folded ranges of a file's tab, and the length of the text they are
/// of: a text of another length opens with none.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
struct Folded {
    chars: usize,
    lines: Vec<(usize, usize)>,
}

impl Folded {
    fn of(buf: &Buffer) -> Self {
        Self {
            chars: buf.len_chars(),
            lines: buf.folded(),
        }
    }

    fn is_none(&self) -> bool {
        self.lines.is_empty()
    }

    fn restore(&self, buf: &mut Buffer) {
        if self.chars == buf.len_chars() {
            buf.fold(&self.lines);
        }
    }
}

impl State {
    /// The projects to restore, turning a one-file layout into projects.
    fn into_projects(self) -> (Vec<ProjectState>, usize) {
        if !self.projects.is_empty() {
            return (self.projects, self.active);
        }
        let file = self.path.map(|path| FileState {
            path,
            cursor: self.cursor,
            preview: self.preview,
            folded: Folded::default(),
        });
        let mut out = Vec::new();
        let mut loose = None;
        if let Some(root) = self.root {
            let mut p = ProjectState {
                root: Some(root.clone()),
                expanded: self.expanded,
                ..Default::default()
            };
            match file {
                Some(f) if f.path.starts_with(&root) => p.files.push(f),
                other => loose = other,
            }
            out.push(p);
        } else {
            loose = file;
        }
        let mut active = 0;
        if let Some(f) = loose {
            out.push(ProjectState {
                files: vec![f],
                ..Default::default()
            });
            active = out.len() - 1;
        }
        (out, active)
    }
}

// ---- one open file -----------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiskState {
    Clean,
    Changed,
    Deleted,
}

/// From this size a file is read, and a buffer written, on the blocking
/// pool, with the tab saying Loading or Saving (BUG-0085). A smaller file
/// is read where it is asked for: that is a bounded read of under a
/// megabyte, and handing it over would cost every ordinary source file a
/// frame of "Loading" for nothing. What held the window was the file that
/// is not ordinary - a log, a dump, a minified bundle, up to
/// [`MAX_BYTES`] - read, decoded and built into a buffer inside the frame.
const OFF_THREAD_BYTES: u64 = 1024 * 1024;

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// What is on disk before a save writes over it, for Local History.
fn read_to_keep(path: &Path) -> Option<Vec<u8>> {
    let len = std::fs::metadata(path).ok()?.len();
    let small = len <= local_history::MAX_FILE;
    small.then(|| std::fs::read(path).ok()).flatten()
}

/// Whether a file or buffer of `len` bytes is handled off the UI thread.
fn off_thread(len: u64) -> bool {
    len >= OFF_THREAD_BYTES
}

/// A file as read from disk, ready to become a document's content.
struct Loaded {
    buf: Buffer,
    len: u64,
    modified: Option<SystemTime>,
    writable: bool,
}

/// Why a file could not be read.
#[derive(Debug)]
enum LoadError {
    /// Larger than [`MAX_BYTES`]: its size.
    TooLarge(u64),
    Io(String),
}

/// Read `path` and build its buffer. Everything here is disk and CPU and
/// nothing is the UI's, so it can run on any thread.
fn read_file(path: &Path) -> Result<Loaded, LoadError> {
    let meta = std::fs::metadata(path).map_err(|e| LoadError::Io(e.to_string()))?;
    if meta.len() > MAX_BYTES {
        return Err(LoadError::TooLarge(meta.len()));
    }
    let bytes = std::fs::read(path).map_err(|e| LoadError::Io(e.to_string()))?;
    Ok(Loaded {
        buf: Buffer::from_bytes(&bytes),
        len: meta.len(),
        modified: meta.modified().ok(),
        writable: is_writable(&meta),
    })
}

/// A [`LoadError`] as the sentence the user reads.
fn load_error_text(e: LoadError, path: &Path, services: &Services) -> String {
    match e {
        LoadError::TooLarge(size) => services.i18n.t_args(
            "editor-too-large",
            &[
                (
                    "name",
                    &path
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default(),
                ),
                ("size", &human_size(size)),
            ],
        ),
        LoadError::Io(e) => e,
    }
}

/// A document whose file is being read off the UI thread.
struct Loading {
    work: hs_core::runtime::Offload<Result<Loaded, LoadError>>,
    /// Where the cursor goes once the text is there (a restored tab, a
    /// reload), the line to show (opened at a line), and whether the
    /// Markdown preview was on.
    cursor: Option<usize>,
    line: Option<u32>,
    preview: Option<bool>,
    folded: Folded,
    /// For a reload of a document that already has its text: whether it
    /// was read-only and why, to put back if the read fails. `None` for a
    /// document that has nothing yet - a failed read closes it.
    reload: Option<(bool, Option<String>)>,
}

/// The files being written off the UI thread, by any Editor tab.
///
/// `write_atomic` has one temporary file per target, so two writes of one
/// file must never run together. While every save was made on the UI
/// thread they could not; a save on the blocking pool can meet another -
/// the same file open in a second tab or a second project is a second
/// document. A file is on this list from the moment its write is handed
/// over until it has ended ([`WriteMark`]).
static WRITING: StdMutex<Vec<PathBuf>> = StdMutex::new(Vec::new());

/// `path` on the [`WRITING`] list for as long as this lives.
struct WriteMark(PathBuf);

impl WriteMark {
    /// Put `path` on the list; `None` when a write of it is under way.
    fn take(path: &Path) -> Option<Self> {
        let mut writing = WRITING.lock().unwrap_or_else(|e| e.into_inner());
        if writing.iter().any(|p| p == path) {
            return None;
        }
        writing.push(path.to_path_buf());
        Some(Self(path.to_path_buf()))
    }
}

impl Drop for WriteMark {
    fn drop(&mut self) {
        WRITING
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|p| p != &self.0);
    }
}

/// Whether a write of `path` is under way off the UI thread.
fn is_being_written(path: &Path) -> bool {
    WRITING
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .any(|p| p == path)
}

/// A document whose buffer is being written off the UI thread.
struct Saving {
    /// The buffer's version that was handed to the write: if it is still
    /// the buffer's when the write ends, the document is saved; if the
    /// user typed meanwhile, it is not.
    version: u64,
    name: String,
    path: PathBuf,
    work: hs_core::runtime::Offload<Result<Option<SystemTime>, String>>,
}

/// A document that is being formatted (FEAT-0220).
struct Formatting {
    /// The text that was handed over: the answer is for no other.
    version: u64,
    since: Instant,
    /// Saved when it is done, whatever came of it.
    save: bool,
    /// The command that does it; without one it is the language server.
    command: Option<(String, Arc<parking_lot::Mutex<Option<Formatted>>>)>,
}

type Formatted = Result<Vec<formatter::Edit>, formatter::Failure>;

struct Doc {
    path: Option<PathBuf>,
    buf: Buffer,
    cursors: Cursors,
    view: EditorView,
    read_only_reason: Option<String>,
    saved_mtime: Option<SystemTime>,
    just_saved: Option<Instant>,
    disk: DiskState,
    preview: bool,
    preview_cache: (u64, String),
    /// Stable id for the file tab strip.
    uid: u64,
    git: git_view::DocGit,
    /// The file being read off the UI thread; the pane says Loading.
    loading: Option<Loading>,
    /// The buffer being written off the UI thread.
    saving: Option<Saving>,
    formatting: Option<Formatting>,
}

static NEXT_DOC: AtomicU64 = AtomicU64::new(1);

impl Doc {
    fn new(s: &Services) -> Self {
        let st = s.settings.read();
        let dark = Theme::from_settings(&st.appearance).dark;
        let mut view = EditorView::new(
            egui::Id::new(("hs-editor", hs_core::new_id())),
            languages::plain(),
            dark,
            st.editor.font_size,
        );
        view.right_click_copy_paste = st.editor.right_click_copy_paste;
        view.minimap = st.editor.minimap;
        drop(st);
        view.labels = find_labels(s);
        view.folding = true;
        Self {
            path: None,
            buf: Buffer::default(),
            cursors: Cursors::default(),
            view,
            read_only_reason: None,
            saved_mtime: None,
            just_saved: None,
            disk: DiskState::Clean,
            preview: false,
            preview_cache: (u64::MAX, String::new()),
            uid: NEXT_DOC.fetch_add(1, Ordering::Relaxed),
            git: git_view::DocGit::default(),
            loading: None,
            saving: None,
            formatting: None,
        }
    }

    /// A document on `path`. A large file's content arrives later
    /// ([`Doc::start_load`]); `place` says where to go once it is there.
    fn open(path: &Path, s: &Services) -> Result<Self, String> {
        let mut d = Self::new(s);
        d.start_load(path, s)?;
        Ok(d)
    }

    /// Read `path` into this document: here and now when the file is
    /// small, on the blocking pool when it is [`off_thread`] size, with
    /// the document read-only and the pane saying Loading until
    /// `EditorTool::poll_files` applies what was read.
    fn start_load(&mut self, path: &Path, services: &Services) -> Result<(), String> {
        let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
        if meta.len() > MAX_BYTES {
            return Err(load_error_text(
                LoadError::TooLarge(meta.len()),
                path,
                services,
            ));
        }
        if !off_thread(meta.len()) {
            return self.load(path, services);
        }
        let reload = (self.path.as_deref() == Some(path))
            .then(|| (self.view.read_only, self.read_only_reason.clone()));
        self.path = Some(path.to_path_buf());
        // Nothing may be typed into, or saved from, a document whose text
        // is not its file's yet.
        self.view.read_only = true;
        let file = path.to_path_buf();
        self.loading = Some(Loading {
            work: services.runtime.offload(move || read_file(&file)),
            cursor: None,
            line: None,
            preview: None,
            folded: Folded::default(),
            reload,
        });
        Ok(())
    }

    /// Put the cursor, the line and the preview where they belong: now if
    /// the text is here, once it has arrived if it is still being read.
    fn place(&mut self, cursor: Option<usize>, line: Option<u32>, preview: Option<bool>) {
        if let Some(l) = &mut self.loading {
            l.cursor = cursor.or(l.cursor);
            l.line = line.or(l.line);
            l.preview = preview.or(l.preview);
            return;
        }
        if let Some(pos) = cursor {
            self.cursors
                .set_single(Cursor::at(pos.min(self.buf.len_chars())));
            self.view.scroll_to_cursor();
        }
        if let Some(p) = preview {
            self.preview = p && self.view.language.is_markdown;
        }
        if let Some(l) = line {
            self.goto_line(l);
        }
    }

    fn file_name(&self) -> String {
        self.path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default()
    }

    /// The empty untitled file a fresh tab starts with; opening a file
    /// replaces it instead of adding a tab next to it.
    fn is_placeholder(&self) -> bool {
        self.path.is_none() && !self.buf.dirty() && self.buf.len_chars() == 0
    }

    fn load(&mut self, path: &Path, services: &Services) -> Result<(), String> {
        let loaded = read_file(path).map_err(|e| load_error_text(e, path, services))?;
        self.apply_loaded(path, loaded, services);
        Ok(())
    }

    /// Make `loaded` this document's content: the buffer, the language,
    /// whether it can be written, and when the file was last changed.
    fn apply_loaded(&mut self, path: &Path, loaded: Loaded, services: &Services) {
        self.buf = loaded.buf;
        self.cursors = Cursors::default();
        let lang = languages::detect(&path.to_string_lossy());
        if loaded.len > READ_ONLY_BYTES {
            self.view.set_language(languages::plain());
            self.view.read_only = true;
            self.read_only_reason = Some(services.t("editor-read-only"));
        } else {
            self.view.set_language(lang);
            self.view.read_only = !loaded.writable;
            self.read_only_reason = self.view.read_only.then(|| services.t("editor-read-only"));
        }
        self.saved_mtime = loaded.modified;
        self.disk = DiskState::Clean;
        self.path = Some(path.to_path_buf());
        self.preview = self.preview && self.view.language.is_markdown;
        if services.settings.read().editor.format_minified_on_open {
            self.lay_out_minified();
        }
    }

    /// A JSON file that arrives on one line (a source map, a minified
    /// payload) cannot be read: lay it out as one undoable edit. The file
    /// on disk is untouched until the user saves, and the tab shows the
    /// unsaved dot to say so. Files that are already laid out, and every
    /// other language, are left exactly as they are.
    fn lay_out_minified(&mut self) {
        if self.view.read_only || self.view.language.syntax_token != "json" {
            return;
        }
        let lines = self.buf.len_lines();
        let longest = self.buf.max_line_chars();
        if lines > 2 && longest <= 400 {
            return;
        }
        let text = self.buf.text();
        let Some(pretty) = hs_core::fmt::pretty_json(&text) else {
            return;
        };
        self.view
            .replace_all_text(&mut self.buf, &mut self.cursors, &pretty);
    }

    fn set_text(&mut self, text: &str, name_hint: Option<&str>) {
        self.buf = Buffer::from_text(text);
        self.cursors = Cursors::default();
        self.path = None;
        self.saved_mtime = None;
        self.disk = DiskState::Clean;
        self.view.read_only = false;
        self.read_only_reason = None;
        self.view.set_language(
            name_hint
                .map(languages::detect)
                .unwrap_or_else(languages::plain),
        );
    }

    fn goto_line(&mut self, line: u32) {
        let pos = self
            .buf
            .line_col_to_char((line as usize).saturating_sub(1), 0);
        self.cursors.set_single(Cursor::at(pos));
        self.view.scroll_to_cursor();
    }

    fn prepare_save(&mut self, trim_trailing: bool, final_newline: bool) {
        if !trim_trailing && !final_newline {
            return;
        }
        let before = self.cursors.snapshot();
        let mut edits = Vec::new();
        if trim_trailing {
            for line in (0..self.buf.len_lines()).rev() {
                let text = self.buf.line_text(line);
                let trimmed = text.trim_end_matches([' ', '\t']);
                if trimmed.len() != text.len() {
                    let start = self.buf.line_start(line) + trimmed.chars().count();
                    edits.push(Edit {
                        pos: start,
                        removed: text[trimmed.len()..].to_string(),
                        inserted: String::new(),
                    });
                }
            }
        }
        if final_newline
            && self.buf.len_chars() > 0
            && self.buf.char_at(self.buf.len_chars() - 1) != Some('\n')
        {
            edits.insert(
                0,
                Edit {
                    pos: self.buf.len_chars(),
                    removed: String::new(),
                    inserted: "\n".into(),
                },
            );
        }
        if !edits.is_empty() {
            self.buf
                .apply(edits, EditKind::Other, before.clone(), before.clone());
            self.cursors.restore(&before, self.buf.len_chars());
            self.view.scroll_to_cursor();
        }
    }

    fn reload(&mut self, services: &Services) {
        let Some(path) = self.path.clone() else {
            return;
        };
        // Not while its text is on its way in, and not while it is on its
        // way out: a read that overtakes the write would bring back the
        // file as it was before the save.
        if self.loading.is_some() || self.saving.is_some() {
            return;
        }
        let pos = self.cursors.primary().head;
        let preview = self.preview;
        if self.start_load(&path, services).is_ok() {
            self.place(Some(pos), None, Some(preview));
        }
    }

    fn reopen_with_encoding(&mut self, encoding: Encoding) -> Result<(), String> {
        let Some(path) = self.path.clone() else {
            return Err("This document has no file on disk to reopen.".into());
        };
        if self.loading.is_some() || self.saving.is_some() {
            // Its text is on its way in or out; asked again, it reopens.
            return Ok(());
        }
        let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
        let pos = self.cursors.primary().head;
        self.buf = Buffer::from_bytes_with_encoding(&bytes, encoding);
        self.cursors
            .set_single(Cursor::at(pos.min(self.buf.len_chars())));
        self.buf.mark_saved();
        self.saved_mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        self.disk = DiskState::Clean;
        self.preview_cache.0 = u64::MAX;
        self.preview = self.preview && self.view.language.is_markdown;
        self.view.scroll_to_cursor();
        Ok(())
    }

    fn on_disk_event(&mut self, kind: &notify::EventKind, auto_reload: bool, s: &Services) {
        let Some(path) = self.path.clone() else {
            return;
        };
        if matches!(kind, notify::EventKind::Remove(_)) && !path.exists() {
            self.disk = DiskState::Deleted;
            self.buf.mark_modified_externally();
            return;
        }
        if self
            .just_saved
            .is_some_and(|t| t.elapsed() < Duration::from_millis(1500))
        {
            return;
        }
        let Ok(meta) = std::fs::metadata(&path) else {
            return;
        };
        if meta.modified().ok() == self.saved_mtime {
            return;
        }
        if !self.buf.dirty() && auto_reload {
            self.reload(s);
        } else {
            self.disk = DiskState::Changed;
        }
    }

    fn apply_settings(&mut self, s: &Services) {
        let st = s.settings.read();
        self.view.font_size = st.editor.font_size;
        self.view.right_click_copy_paste = st.editor.right_click_copy_paste;
        self.view.minimap = st.editor.minimap;
        drop(st);
        self.view.labels = find_labels(s);
    }

    fn status_row(
        &mut self,
        ui: &mut egui::Ui,
        s: &Services,
        lsp: Option<&lsp::LspStatus>,
        counts: (usize, usize),
    ) -> StatusRow {
        let mut reopen_error = None;
        let mut problems_clicked = false;
        let mut install_clicked = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 14.0;
            let c = self.cursors.primary();
            let (line, col) = self.buf.char_to_line_col(c.head);
            let mut pos = s.i18n.t_args(
                "editor-position",
                &[
                    ("line", &(line + 1).to_string()),
                    ("col", &(col + 1).to_string()),
                ],
            );
            let selected: usize = self
                .cursors
                .list
                .iter()
                .map(|c| c.range().1 - c.range().0)
                .sum();
            if selected > 0 {
                pos.push_str(&format!(
                    "  ({})",
                    s.i18n
                        .t_args("editor-selected", &[("n", &selected.to_string())])
                ));
            }
            if self.cursors.list.len() > 1 {
                pos.push_str(&format!("  ×{}", self.cursors.list.len()));
            }
            let small = |t: String| egui::RichText::new(t).size(12.0);
            ui.label(small(pos));
            if counts.0 + counts.1 > 0 || lsp.is_some() {
                let text = format!(
                    "{} {}  {} {}",
                    ph::X_CIRCLE,
                    counts.0,
                    ph::WARNING,
                    counts.1
                );
                if ui
                    .add(egui::Button::new(small(text)).frame(false))
                    .tip(s.t("editor-problems-tip"))
                    .clicked()
                {
                    problems_clicked = true;
                }
            }
            if let Some(st) = lsp {
                // A progress message can carry a long path: keep it short.
                ui.scope(|ui| {
                    ui.set_max_width(260.0);
                    ui.add(
                        egui::Label::new(small(st.text.clone()).weak())
                            .truncate()
                            .selectable(false),
                    )
                    .tip(format!(
                        "{}

{}",
                        st.text, st.tip
                    ));
                });
                if let Some(install) = &st.install {
                    let label = small(format!(
                        "{} {}",
                        ph::DOWNLOAD_SIMPLE,
                        s.t("editor-lsp-install")
                    ));
                    let tip = if install.command.is_empty() {
                        s.i18n
                            .t_args("editor-lsp-install-page-tip", &[("url", &install.url)])
                    } else {
                        s.i18n.t_args(
                            "editor-lsp-install-run-tip",
                            &[("command", &install.command)],
                        )
                    };
                    if ui
                        .add(egui::Button::new(label.color(theme_accent(s))).frame(false))
                        .tip(tip)
                        .clicked()
                    {
                        install_clicked = true;
                    }
                }
                if st.busy {
                    ui.ctx().request_repaint_after(Duration::from_millis(400));
                }
            }
            if let Some(r) = &self.read_only_reason {
                ui.colored_label(egui::Color32::from_rgb(0xD9, 0xB0, 0x2A), small(r.clone()));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if let Some(p) = &self.path {
                    // The path takes what is left after the other segments.
                    ui.scope(|ui| {
                        ui.set_max_width((ui.available_width() - 320.0).max(80.0));
                        ui.add(
                            egui::Label::new(small(p.to_string_lossy().to_string()).weak())
                                .truncate(),
                        );
                    });
                }
                // Language.
                let lang_name = self.view.language.name.to_string();
                ui.menu_button(small(lang_name), |ui| {
                    for (name, ext) in languages::MENU {
                        if hs_ui::form::selectable_label(
                            ui,
                            self.view.language.name == *name,
                            *name,
                        )
                        .clicked()
                        {
                            self.view.set_language(languages::by_extension(ext));
                            ui.close();
                        }
                    }
                });
                // EOL.
                ui.menu_button(small(self.buf.eol.label().into()), |ui| {
                    for eol in [Eol::Lf, Eol::CrLf] {
                        if hs_ui::form::selectable_label(ui, self.buf.eol == eol, eol.label())
                            .clicked()
                        {
                            if self.buf.eol != eol {
                                self.buf.eol = eol;
                                self.buf.mark_modified_externally();
                            }
                            ui.close();
                        }
                    }
                });
                // Encoding.
                ui.menu_button(small(self.buf.encoding.label().into()), |ui| {
                    for enc in Encoding::all() {
                        if hs_ui::form::selectable_label(ui, self.buf.encoding == enc, enc.label())
                            .clicked()
                        {
                            if self.buf.encoding != enc {
                                self.buf.encoding = enc;
                                self.buf.mark_modified_externally();
                            }
                            ui.close();
                        }
                    }
                    ui.separator();
                    let reopen_label = format!(
                        "{} {}",
                        ph::ARROW_CLOCKWISE,
                        s.t("editor-reopen-with-encoding")
                    );
                    ui.menu_button(reopen_label, |ui| {
                        let can_reopen = self.path.is_some() && !self.buf.dirty();
                        for enc in Encoding::all() {
                            if ui
                                .add_enabled(
                                    can_reopen,
                                    egui::Button::new(enc.label())
                                        .selected(self.buf.encoding == enc),
                                )
                                .clicked()
                            {
                                if let Err(e) = self.reopen_with_encoding(enc) {
                                    reopen_error = Some(e);
                                }
                                ui.close();
                            }
                        }
                        if !can_reopen {
                            ui.separator();
                            ui.label(
                                egui::RichText::new(s.t("editor-reopen-with-encoding-hint"))
                                    .small()
                                    .weak(),
                            );
                        }
                    });
                });
                // Indentation.
                let indent_label = if self.view.tab_inserts_spaces {
                    s.i18n.t_args(
                        "editor-spaces",
                        &[("n", &self.view.language.indent.to_string())],
                    )
                } else {
                    s.t("editor-tabs")
                };
                ui.menu_button(small(indent_label), |ui| {
                    for n in [2usize, 4, 8] {
                        let label = s.i18n.t_args("editor-spaces", &[("n", &n.to_string())]);
                        if hs_ui::form::selectable_label(
                            ui,
                            self.view.tab_inserts_spaces && self.view.language.indent == n,
                            label,
                        )
                        .clicked()
                        {
                            self.view.tab_inserts_spaces = true;
                            self.view.language.indent = n;
                            ui.close();
                        }
                    }
                    if hs_ui::form::selectable_label(
                        ui,
                        !self.view.tab_inserts_spaces,
                        s.t("editor-tabs"),
                    )
                    .clicked()
                    {
                        self.view.tab_inserts_spaces = false;
                        ui.close();
                    }
                });
            });
        });
        StatusRow {
            encoding_error: reopen_error,
            problems_clicked,
            install_clicked,
        }
    }

    fn disk_banner(&mut self, ui: &mut egui::Ui, s: &Services) {
        if self.disk == DiskState::Clean {
            return;
        }
        let name = self.file_name();
        let colour = egui::Color32::from_rgb(0xD9, 0xB0, 0x2A);
        egui::Frame::new()
            .fill(colour.linear_multiply(0.18))
            .inner_margin(egui::Margin::symmetric(10, 6))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let key = if self.disk == DiskState::Deleted {
                        "editor-deleted-on-disk"
                    } else {
                        "editor-changed-on-disk"
                    };
                    ui.label(s.i18n.t_args(key, &[("name", &name)]));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if self.disk == DiskState::Changed
                            && ui
                                .button(format!(
                                    "{} {}",
                                    hs_ui::icons::ph::ARROW_CLOCKWISE,
                                    s.t("editor-reload")
                                ))
                                .clicked()
                        {
                            self.reload(s);
                        }
                        if ui
                            .button(format!(
                                "{} {}",
                                hs_ui::icons::ph::CHECK,
                                s.t("editor-keep-mine")
                            ))
                            .clicked()
                        {
                            self.disk = DiskState::Clean;
                            if let Some(p) = &self.path {
                                self.saved_mtime =
                                    std::fs::metadata(p).and_then(|m| m.modified()).ok();
                            }
                        }
                    });
                });
            });
    }

    fn preview_ui(&mut self, ui: &mut egui::Ui, dark: bool, theme: &Theme) {
        if self.preview_cache.0 != self.buf.version() {
            self.preview_cache = (self.buf.version(), self.buf.text());
        }
        let style = hs_editor::markdown::MarkdownStyle {
            dark,
            text: theme.text,
            muted: theme.text_muted,
            link: theme.secondary,
            code_bg: theme.surface,
            quote_bar: theme.border,
            base_size: 14.0,
        };
        let text = self.preview_cache.1.clone();
        egui::ScrollArea::vertical()
            .id_salt(self.view.id.with("preview-scroll"))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                egui::Frame::new()
                    .inner_margin(egui::Margin::same(16))
                    .show(ui, |ui| {
                        hs_editor::markdown::render(ui, &text, &style);
                    });
            });
    }
}

// ---- one project -------------------------------------------------------------

/// What a native file dialog was asked for.
enum EditorAsk {
    /// Where the document with this id goes, and what waits for it.
    SaveAs { doc: u64, then: Option<UnsavedFor> },
    /// A file or a folder to open.
    Open,
    /// Where the archive of this folder goes.
    Zip(PathBuf),
    /// A folder to add as a project.
    AddProject,
}

/// What the user asked for when the unsaved-files prompt went up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UnsavedFor {
    Run,
    Debug,
    Tests,
}

struct Project {
    /// `None`: the "Other Files" group.
    root: Option<PathBuf>,
    docs: Vec<Doc>,
    active: usize,
    index: Arc<StdMutex<Vec<PathBuf>>>,
    index_building: Arc<AtomicBool>,
    index_dirty: bool,
    index_built_at: Option<Instant>,
    /// What the root folder is (Maven, Cargo, npm, …), re-detected every
    /// few seconds rather than on every toolbar frame: detection stats
    /// the manifests, reads pom.xml/package.json and, for a folder with no
    /// manifest, lists the whole root.
    detected: Option<(Instant, Option<project::Project>)>,
}

const PROJECT_DETECT_TTL: Duration = Duration::from_secs(3);

impl Project {
    fn new(root: Option<PathBuf>) -> Self {
        let mut p = Self {
            root,
            docs: Vec::new(),
            active: 0,
            index: Arc::new(StdMutex::new(Vec::new())),
            index_building: Arc::new(AtomicBool::new(false)),
            index_dirty: false,
            index_built_at: None,
            detected: None,
        };
        p.rebuild_index();
        p
    }

    /// The detected project kind, from the cache when it is fresh.
    fn detected(&mut self) -> Option<project::Project> {
        let now = Instant::now();
        if let Some((at, p)) = &self.detected
            && now.duration_since(*at) < PROJECT_DETECT_TTL
        {
            return p.clone();
        }
        let p = self.root.as_deref().and_then(project::detect);
        self.detected = Some((now, p.clone()));
        p
    }

    fn contains(&self, path: &Path) -> bool {
        self.root.as_ref().is_some_and(|r| path.starts_with(r))
    }

    fn relative(&self, path: &Path) -> String {
        match &self.root {
            Some(r) => path
                .strip_prefix(r)
                .unwrap_or(path)
                .to_string_lossy()
                .replace('\\', "/"),
            None => path.to_string_lossy().to_string(),
        }
    }

    fn rebuild_index(&mut self) {
        let Some(root) = self.root.clone() else {
            return;
        };
        if self.index_building.swap(true, Ordering::SeqCst) {
            return;
        }
        self.index_dirty = false;
        self.index_built_at = Some(Instant::now());
        let index = self.index.clone();
        let building = self.index_building.clone();
        std::thread::Builder::new()
            .name("hs-editor-index".into())
            .spawn(move || {
                let mut out = Vec::new();
                walk(&root, &mut out, INDEX_CAP);
                if let Ok(mut i) = index.lock() {
                    *i = out;
                }
                building.store(false, Ordering::SeqCst);
            })
            .ok();
    }
}

// ---- the tool ----------------------------------------------------------------

/// One watcher for every project root (recursive) and the folders of open
/// files outside them (not recursive).
struct Watch {
    watcher: notify::RecommendedWatcher,
    rx: mpsc::Receiver<notify::Result<notify::Event>>,
    watched: Vec<(PathBuf, bool)>,
}

#[derive(Debug, Clone)]
enum PromptKind {
    NewFile(PathBuf),
    NewFolder(PathBuf),
    Rename(PathBuf),
}

#[derive(Debug, Clone)]
struct Prompt {
    kind: PromptKind,
    text: String,
    focus: bool,
}

/// Closing that would throw away unsaved changes, waiting for a yes.
#[derive(Debug, Clone, Copy, PartialEq)]
enum CloseTarget {
    File(usize, usize),
    Others(usize, usize),
    /// The files left (`true`) or right of one.
    Side(usize, usize, bool),
    Project(usize),
}

/// What the status bar's buttons were asked for this frame.
#[derive(Default)]
struct StatusRow {
    /// Reopening with another encoding failed.
    encoding_error: Option<String>,
    problems_clicked: bool,
    /// The language server is missing and the user asked to install it.
    install_clicked: bool,
}

/// The find bar's words, from the active locale. `find-position` keeps
/// its two placeholders so the view can fill in the numbers it has.
fn find_labels(s: &Services) -> hs_editor::view::FindLabels {
    hs_editor::view::FindLabels {
        find: s.t("editor-find"),
        replace: s.t("editor-replace"),
        replace_all: s.t("editor-replace-all"),
        match_case: s.t("find-match-case"),
        whole_word: s.t("find-whole-word"),
        regex: s.t("find-regex"),
        previous: s.t("find-previous"),
        next: s.t("find-next"),
        close: s.t("find-close"),
        no_results: s.t("find-no-results"),
        position: s.i18n.t_args(
            "find-position",
            &[("current", "{current}"), ("total", "{total}")],
        ),
    }
}

/// The accent of the current scheme (the status bar builds its own
/// labels and has no `Theme` to hand).
fn theme_accent(s: &Services) -> egui::Color32 {
    Theme::from_settings(&s.settings.read().appearance).accent
}

/// The outcome of a folder ZIP written on a worker: the archive path and
/// its file count, or the error; `None` while it is still running.
type ZipSlot = std::sync::Arc<parking_lot::Mutex<Option<Result<(PathBuf, usize), String>>>>;

pub struct EditorTool {
    projects: Vec<Project>,
    /// Index into `projects`; that project always has an open file.
    active: usize,
    auto_reload: bool,
    trim_trailing: bool,
    final_newline: bool,

    /// One root node per project with a folder, in project order.
    nodes: Vec<TreeNode>,
    tree: TreeState,
    watch: Option<Watch>,

    /// A folder download in progress: the worker's outcome, once.
    zip_result: Option<ZipSlot>,
    menu: Option<(PathBuf, egui::Pos2)>,
    prompt: Option<Prompt>,
    confirm_delete: Option<PathBuf>,
    /// A file or folder being deleted on the blocking pool; the tree is
    /// read again when it is gone.
    deleting: Vec<hs_core::runtime::Offload<Result<(), String>>>,
    confirm_close: Option<CloseTarget>,
    /// Run or Debug asked for while files are unsaved: which one, so the
    /// answer can go on to the right action.
    confirm_unsaved: Option<UnsavedFor>,
    /// Run or Debug, while it saves the dirty documents: a Save As asked
    /// for on the way remembers it, and goes on with it once answered.
    saving_for: Option<UnsavedFor>,
    /// Run or Debug waiting for a large document's Save As, which writes
    /// off the UI thread: the path it goes to, and what goes on once it
    /// is on disk (BUG-0163).
    after_save_as: Option<(PathBuf, UnsavedFor)>,
    /// The file dialog asked for and what it was for (BUG-0098).
    file_ask: hs_core::file_dialog::FileAsk<EditorAsk>,
    /// A rename's edits to files that are not open, to be written off the
    /// UI thread, and the write that is running (BUG-0220).
    closed_edits: Vec<ClosedEdits>,
    writing_edits: Option<hs_core::runtime::Offload<Vec<String>>>,
    id: egui::Id,
    tab_id: u64,
    /// Whether this activity draws the Material file icons, refreshed at
    /// the top of each frame so the tree does not take the settings lock
    /// once per node (FEAT-0084).
    material: bool,
    ai: ai_panel::AiPanel,
    /// The editor's own terminal, at the foot of the pane.
    terminal: terminal::TerminalPanel,
    /// Projects of a tab saved by an older version that held several:
    /// they move to tabs of their own on the first frame.
    split_off: Vec<ProjectState>,
    git: git_view::Git,
    /// Language servers for this tab's project (completion, diagnostics,
    /// navigation).
    lsp: lsp::Lsp,
    /// The tests run from here, and their panel.
    tests: testview::Tests,
    /// The debug session, breakpoints and the debug panel.
    debug: debug::Debugger,
    /// Whether the work pane's left column and its stripe are showing. A
    /// toolbar toggle, because an editor on a narrow screen wants all the
    /// width it can get.
    show_column: bool,
    /// The tool windows: which view the column shows, the build's
    /// modules, Recent Files and the Back history.
    tw: toolwindows::ToolWindows,
    /// The second toolbar: the run configuration and what it was made from.
    rb: runbar::RunBar,
    /// Expand All, while its folders are being read off the UI thread.
    expand_job: Option<hs_core::runtime::Offload<ExpandRead>>,
    /// This tab is the activity's dashboard. The shell says so once, when
    /// the tab is made; it cannot arrive through `ToolContext`, because a
    /// tab nobody draws would never hear it.
    is_home: bool,
    /// The saved project's own name and language for the folder this tab
    /// has open, refreshed each frame from the store. Cached because
    /// `title()` and `tab_icon()` are asked every frame with no services
    /// to look anything up in.
    proj_name: String,
    proj_lang: String,
    /// The languages of the projects in the folders below, by id.
    sub_langs: Vec<&'static str>,
    /// The workspace's name, for the dashboard tab's label.
    ws_name: String,
}

impl EditorTool {
    fn new(services: &Services, state: State) -> Self {
        let st = services.settings.read();
        let auto_reload = st.editor.auto_reload;
        let trim_trailing = st.editor.trim_trailing_whitespace;
        let final_newline = st.editor.insert_final_newline;
        drop(st);
        let id = egui::Id::new(("hs-editor-tool", hs_core::new_id()));
        let lsp = lsp::Lsp::new(services, id);
        let mut debug = debug::Debugger::new(services, id);
        debug.restore_breakpoints(&state.breakpoints);
        let mut t = Self {
            projects: Vec::new(),
            active: 0,
            auto_reload,
            trim_trailing,
            final_newline,
            nodes: Vec::new(),
            tree: TreeState::default(),
            watch: None,
            menu: None,
            zip_result: None,
            prompt: None,
            tests: testview::Tests::default(),
            confirm_delete: None,
            deleting: Vec::new(),
            confirm_close: None,
            confirm_unsaved: None,
            saving_for: None,
            after_save_as: None,
            file_ask: Default::default(),
            closed_edits: Vec::new(),
            writing_edits: None,
            show_column: !state.column_hidden,
            tw: toolwindows::ToolWindows::new(
                toolwindows::Side::from_id(&state.side),
                state.side_closed,
            ),
            rb: runbar::RunBar::default(),
            expand_job: None,
            is_home: false,
            proj_name: String::new(),
            proj_lang: String::new(),
            sub_langs: Vec::new(),
            ws_name: String::new(),
            id,
            tab_id: 0,
            material: true,
            ai: ai_panel::AiPanel::default(),
            terminal: terminal::TerminalPanel::default(),
            split_off: Vec::new(),
            git: git_view::Git::new(state.source_control, state.side_by_side),
            lsp,
            debug,
        };
        t.start_watch(services);
        // One project per tab: keep the active one, hand the rest to tabs
        // of their own (layouts saved when a tab held several).
        let (projects, active) = state.into_projects();
        let mut mine = None;
        for (i, ps) in projects.into_iter().enumerate() {
            if ps.root.is_none() && ps.files.is_empty() {
                continue;
            }
            if i == active && mine.is_none() {
                mine = Some(ps);
            } else {
                t.split_off.push(ps);
            }
        }
        if mine.is_none() && !t.split_off.is_empty() {
            mine = Some(t.split_off.remove(0));
        }
        let mut restored_active = None;
        for (i, ps) in mine.into_iter().enumerate() {
            let pi = match ps.root.clone().filter(|r| r.is_dir()) {
                Some(root) => {
                    let pi = t.add_project(root);
                    t.expand_dirs(&ps.expanded);
                    pi
                }
                None if ps.files.is_empty() => continue,
                None => t.loose_project(),
            };
            let mut active_doc = None;
            for (fi, f) in ps.files.iter().enumerate() {
                if !f.path.is_file() {
                    continue;
                }
                match Doc::open(&f.path, services) {
                    Ok(mut d) => {
                        match &mut d.loading {
                            Some(l) => l.folded = f.folded.clone(),
                            None => f.folded.restore(&mut d.buf),
                        }
                        d.place(Some(f.cursor), None, Some(f.preview));
                        let target = t.project_for(&f.path).unwrap_or(pi);
                        t.projects[target].docs.push(d);
                        if fi == ps.active && target == pi {
                            active_doc = Some(t.projects[pi].docs.len() - 1);
                        }
                    }
                    Err(e) => tracing::warn!("editor: could not restore {}: {e}", f.path.display()),
                }
            }
            if let Some(d) = active_doc {
                t.projects[pi].active = d;
            }
            if i == 0 {
                restored_active = Some(pi);
            }
        }
        if let Some(pi) = restored_active {
            t.active = pi;
        }
        t.ensure_doc(services);
        t.sync_watches();
        t.select_in_tree();
        t
    }

    fn theme(s: &Services) -> (Theme, EditorTheme) {
        let ui_theme = Theme::from_settings(&s.settings.read().appearance);
        let ed = EditorTheme::for_theme(&ui_theme);
        (ui_theme, ed)
    }

    // ---- projects and files ---------------------------------------------------

    fn doc(&self) -> &Doc {
        let p = &self.projects[self.active];
        &p.docs[p.active]
    }

    fn doc_mut(&mut self) -> &mut Doc {
        let p = &mut self.projects[self.active];
        &mut p.docs[p.active]
    }

    fn total_docs(&self) -> usize {
        self.projects.iter().map(|p| p.docs.len()).sum()
    }

    /// Keep the invariant: the active project has an open file (an empty
    /// untitled one when nothing else is open) and every index is in range.
    fn ensure_doc(&mut self, s: &Services) {
        if self.projects.is_empty() {
            self.projects.push(Project::new(None));
        }
        if self.total_docs() == 0 {
            self.active = self.active.min(self.projects.len() - 1);
            self.projects[self.active].docs.push(Doc::new(s));
        }
        if self
            .projects
            .get(self.active)
            .is_none_or(|p| p.docs.is_empty())
        {
            self.active = self
                .projects
                .iter()
                .position(|p| !p.docs.is_empty())
                .unwrap_or(0);
        }
        for p in &mut self.projects {
            p.active = p.active.min(p.docs.len().saturating_sub(1));
        }
    }

    /// The project whose folder holds `path` (the innermost one when
    /// projects are nested).
    fn project_for(&self, path: &Path) -> Option<usize> {
        self.projects
            .iter()
            .enumerate()
            .filter(|(_, p)| p.contains(path))
            .max_by_key(|(_, p)| p.root.as_ref().map_or(0, |r| r.components().count()))
            .map(|(i, _)| i)
    }

    /// The "Other Files" group, created on first use.
    fn loose_project(&mut self) -> usize {
        if let Some(i) = self.projects.iter().position(|p| p.root.is_none()) {
            return i;
        }
        self.projects.push(Project::new(None));
        self.projects.len() - 1
    }

    fn find_doc(&self, path: &Path) -> Option<(usize, usize)> {
        self.projects.iter().enumerate().find_map(|(pi, p)| {
            p.docs
                .iter()
                .position(|d| {
                    d.path
                        .as_deref()
                        .is_some_and(|opened| same_path(opened, path))
                })
                .map(|di| (pi, di))
        })
    }

    fn close_project(&mut self, pi: usize, services: &Services) {
        if pi >= self.projects.len() {
            return;
        }
        let p = self.projects.remove(pi);
        if let Some(root) = &p.root {
            let id = root.to_string_lossy().to_string();
            self.nodes.retain(|n| n.id != id);
            self.tree
                .expanded
                .retain(|e| !Path::new(e).starts_with(root));
        }
        if self.active > pi || self.active >= self.projects.len() {
            self.active = self.active.saturating_sub(1);
        }
        self.ensure_doc(services);
        self.sync_watches();
        self.select_in_tree();
    }

    fn activate(&mut self, pi: usize, di: usize) {
        if pi < self.projects.len() && di < self.projects[pi].docs.len() {
            self.active = pi;
            self.projects[pi].active = di;
            self.git.close_main();
            self.select_in_tree();
        }
    }

    fn select_in_tree(&mut self) {
        if let Some(p) = self.doc().path.clone()
            && self.project_for(&p).is_some()
        {
            self.tree.selected = Some(p.to_string_lossy().to_string());
        }
    }

    /// Open `path` in this tab, in the row of the project that holds it
    /// (or "Other Files"), or switch to it when it is already open.
    fn open_file(&mut self, path: &Path, line: Option<u32>, s: &Services) -> Result<(), String> {
        if let Some((pi, di)) = self.find_doc(path) {
            self.activate(pi, di);
        } else {
            let doc = Doc::open(path, s)?;
            let pi = match self.project_for(path) {
                Some(pi) => pi,
                None => self.loose_project(),
            };
            self.drop_placeholder();
            let p = &mut self.projects[pi];
            let di = (p.active + 1).min(p.docs.len());
            p.docs.insert(di, doc);
            self.activate(pi, di);
            self.sync_watches();
        }
        if line.is_some() {
            self.doc_mut().place(None, line, None);
        }
        Ok(())
    }

    /// What the blocking pool has finished since the last frame: a large
    /// file read, a large buffer written, a file or folder deleted
    /// (BUG-0085).
    fn poll_files(&mut self, cx: &mut ToolContext) {
        self.take_file_answer(cx);
        let s = cx.services;
        let mut closed: Vec<(usize, usize)> = Vec::new();
        let mut written: Vec<PathBuf> = Vec::new();
        for (pi, p) in self.projects.iter_mut().enumerate() {
            for (di, d) in p.docs.iter_mut().enumerate() {
                if let Some(done) = d.loading.as_ref().and_then(|l| l.work.take())
                    && let Some(was) = d.loading.take()
                    && let Some(path) = d.path.clone()
                {
                    match (done, was.reload) {
                        (Ok(loaded), _) => {
                            d.apply_loaded(&path, loaded, s);
                            was.folded.restore(&mut d.buf);
                            d.place(was.cursor, was.line, was.preview);
                        }
                        (Err(e), Some((read_only, reason))) => {
                            // A reload that failed leaves the text as it was.
                            d.view.read_only = read_only;
                            d.read_only_reason = reason;
                            tracing::warn!("editor: could not reload {}: {e:?}", path.display());
                        }
                        (Err(e), None) => {
                            let name = d.file_name();
                            let error = load_error_text(e, &path, s);
                            cx.toast(
                                ToastLevel::Error,
                                s.i18n.t_args(
                                    "editor-open-failed",
                                    &[("name", &name), ("error", &error)],
                                ),
                            );
                            closed.push((pi, di));
                        }
                    }
                }
                if let Some(done) = d.saving.as_ref().and_then(|w| w.work.take())
                    && let Some(was) = d.saving.take()
                {
                    match done {
                        Ok(modified) => {
                            // Saved only if nothing was typed while the
                            // write ran: the file holds what was handed
                            // over, not what is in the buffer now.
                            if d.buf.version() == was.version {
                                d.buf.mark_saved();
                            }
                            d.saved_mtime = modified;
                            d.just_saved = Some(Instant::now());
                            d.disk = DiskState::Clean;
                            s.events.publish(Event::FileSaved {
                                uri: format!("file://{}", was.path.display()),
                            });
                            cx.status(s.i18n.t_args("editor-saved", &[("name", &was.name)]));
                            written.push(was.path);
                        }
                        Err(e) => {
                            let msg = s.i18n.t_args(
                                "editor-save-failed",
                                &[("name", &was.name), ("error", &e)],
                            );
                            cx.toast(ToastLevel::Error, msg);
                        }
                    }
                }
            }
        }
        let mut go_on = None;
        for path in written {
            if let Some((pi, di)) = self.find_doc(&path) {
                let d = &self.projects[pi].docs[di];
                self.lsp.saved(&path, &d.buf);
            }
            if self.after_save_as.as_ref().is_some_and(|(p, _)| *p == path) {
                go_on = self.after_save_as.take().map(|(_, what)| what);
            }
        }
        // A large Save As that Run or Debug was waiting for is on disk.
        // One that failed was toasted above and leaves it waiting no more:
        // no document is saving to its path then.
        if let Some((path, _)) = &self.after_save_as
            && !self.projects.iter().any(|p| {
                p.docs
                    .iter()
                    .any(|d| d.saving.as_ref().is_some_and(|w| w.path == *path))
            })
        {
            self.after_save_as = None;
        }
        // Last first, so an index stays good while the ones after it go.
        for (pi, di) in closed.into_iter().rev() {
            self.close_file(pi, di, s);
        }
        let mut gone = false;
        self.deleting.retain(|work| match work.take() {
            Some(done) => {
                if let Err(e) = done {
                    cx.toast(ToastLevel::Error, e);
                }
                gone = true;
                false
            }
            None => true,
        });
        if gone {
            self.refresh_tree();
        }
        if let Some(what) = go_on {
            self.save_all_then(what, cx);
        }
    }

    /// Remove the active empty untitled file before something replaces it.
    fn drop_placeholder(&mut self) {
        let a = self.active;
        let p = &mut self.projects[a];
        if p.docs.get(p.active).is_some_and(Doc::is_placeholder) {
            p.docs.remove(p.active);
            p.active = p.active.saturating_sub(1);
        }
    }

    /// The project folder of this tab (`None`: the Other Files tab, or a
    /// tab with nothing in it yet).
    fn root(&self) -> Option<&Path> {
        self.projects.iter().find_map(|p| p.root.as_deref())
    }

    /// No project and nothing but an empty untitled file: the next folder
    /// or file opened becomes this tab's.
    fn is_empty_tab(&self) -> bool {
        self.root().is_none() && self.total_docs() <= 1 && self.doc().is_placeholder()
    }

    /// The user opened `path` from this tab (tree, Open File/Folder): open
    /// it here when it belongs here, otherwise let the shell route it to
    /// its project's tab, the Other Files tab or a new tab.
    /// A Ctrl+clicked link in the editor's terminal: a file opens here, in
    /// this project; a URL opens the way the dock terminal opens one -
    /// the system browser, or HyperStack's own with Shift held.
    fn open_terminal_link(
        &mut self,
        link: hs_term::links::LinkTarget,
        ctx: &egui::Context,
        cx: &mut ToolContext,
    ) {
        match link {
            hs_term::links::LinkTarget::Url(url) => {
                if ctx.input(|i| i.modifiers.shift) {
                    cx.open("browser", Some(OpenRequest::Url { url }));
                } else {
                    ctx.open_url(egui::OpenUrl::new_tab(url));
                }
            }
            hs_term::links::LinkTarget::Path { path, line, .. } => {
                let p = PathBuf::from(&path);
                let p = match (p.is_absolute(), self.projects[self.active].root.clone()) {
                    (true, _) => p,
                    (false, Some(root)) => root.join(p),
                    (false, None) => cx.services.workspace.read().root().join(p),
                };
                if p.is_file() {
                    self.open_path(p, line, cx);
                } else {
                    let msg = cx
                        .services
                        .i18n
                        .t_args("terminal-link-missing", &[("path", &path)]);
                    cx.toast(ToastLevel::Warning, msg);
                }
            }
        }
    }

    fn open_path(&mut self, path: PathBuf, line: Option<u32>, cx: &mut ToolContext) {
        let path = normalize_path(std::fs::canonicalize(&path).unwrap_or(path));
        // Pictures open in the graphics tool, not as bytes in a buffer.
        if path.is_file() && hs_core::sniff::is_image_path(&path) {
            cx.open(
                "graphics",
                Some(OpenRequest::File {
                    uri: path.to_string_lossy().to_string(),
                    line: None,
                }),
            );
            self.select_in_tree();
            return;
        }
        let here = if path.is_dir() {
            self.is_empty_tab() || self.root().is_some_and(|r| same_path(r, &path))
        } else {
            self.find_doc(&path).is_some()
                || self.root().is_some_and(|r| path.starts_with(r))
                || self.is_empty_tab()
        };
        if here {
            self.take_path(path, line, cx);
        } else {
            cx.open(
                "editor",
                Some(OpenRequest::File {
                    uri: path.to_string_lossy().to_string(),
                    line,
                }),
            );
            // The click selected it in this tab's tree; it opened elsewhere.
            self.select_in_tree();
        }
    }

    /// Open `path` in this tab (the shell routed it here, or it belongs here).
    fn take_path(&mut self, path: PathBuf, line: Option<u32>, cx: &mut ToolContext) {
        let path = normalize_path(std::fs::canonicalize(&path).unwrap_or(path));
        if path.is_dir() {
            if self.root().is_some_and(|r| same_path(r, &path)) {
                return;
            }
            if !self.is_empty_tab() {
                // A second project never shares a tab.
                cx.open_new_tab(
                    "editor",
                    Some(OpenRequest::File {
                        uri: path.to_string_lossy().to_string(),
                        line: None,
                    }),
                );
                return;
            }
            self.add_project(path);
            self.ensure_doc(cx.services);
            return;
        }
        if let Err(e) = self.open_file(&path, line, cx.services) {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            cx.toast(
                ToastLevel::Error,
                cx.services
                    .i18n
                    .t_args("editor-open-failed", &[("name", &name), ("error", &e)]),
            );
        }
    }

    fn new_file(&mut self, s: &Services) {
        let pi = self.active;
        let p = &mut self.projects[pi];
        let di = (p.active + 1).min(p.docs.len());
        p.docs.insert(di, Doc::new(s));
        self.activate(pi, di);
    }

    fn close_file(&mut self, pi: usize, di: usize, s: &Services) {
        if pi >= self.projects.len() || di >= self.projects[pi].docs.len() {
            return;
        }
        let p = &mut self.projects[pi];
        p.docs.remove(di);
        if p.active > di || p.active >= p.docs.len() {
            p.active = p.active.saturating_sub(1);
        }
        self.ensure_doc(s);
        self.sync_watches();
        self.select_in_tree();
    }

    fn close_others(&mut self, pi: usize, di: usize, s: &Services) {
        if pi >= self.projects.len() || di >= self.projects[pi].docs.len() {
            return;
        }
        let p = &mut self.projects[pi];
        let keep = p.docs.remove(di);
        p.docs.clear();
        p.docs.push(keep);
        p.active = 0;
        self.activate(pi, 0);
        self.ensure_doc(s);
        self.sync_watches();
    }

    /// Close at once when nothing would be lost, otherwise ask first.
    fn request_close(&mut self, target: CloseTarget, s: &Services) {
        let dirty = match target {
            CloseTarget::File(pi, di) => self
                .projects
                .get(pi)
                .and_then(|p| p.docs.get(di))
                .is_some_and(|d| d.buf.dirty()),
            CloseTarget::Others(pi, di) => self.projects.get(pi).is_some_and(|p| {
                p.docs
                    .iter()
                    .enumerate()
                    .any(|(i, d)| i != di && d.buf.dirty())
            }),
            CloseTarget::Side(pi, di, left) => self.projects.get(pi).is_some_and(|p| {
                p.docs
                    .iter()
                    .enumerate()
                    .any(|(i, d)| (if left { i < di } else { i > di }) && d.buf.dirty())
            }),
            CloseTarget::Project(pi) => self
                .projects
                .get(pi)
                .is_some_and(|p| p.docs.iter().any(|d| d.buf.dirty())),
        };
        if dirty {
            self.confirm_close = Some(target);
        } else {
            self.do_close(target, s);
        }
    }

    fn do_close(&mut self, target: CloseTarget, s: &Services) {
        match target {
            CloseTarget::File(pi, di) => self.close_file(pi, di, s),
            CloseTarget::Others(pi, di) => self.close_others(pi, di, s),
            CloseTarget::Side(pi, di, left) => {
                let n = self.projects.get(pi).map_or(0, |p| p.docs.len());
                let range: Vec<usize> = if left {
                    (0..di).rev().collect()
                } else {
                    (di + 1..n).rev().collect()
                };
                for i in range {
                    self.close_file(pi, i, s);
                }
            }
            CloseTarget::Project(pi) => self.close_project(pi, s),
        }
    }

    /// Step through every open file, project by project.
    fn cycle(&mut self, forward: bool) {
        let all: Vec<(usize, usize)> = self
            .projects
            .iter()
            .enumerate()
            .flat_map(|(pi, p)| (0..p.docs.len()).map(move |di| (pi, di)))
            .collect();
        let cur = (self.active, self.projects[self.active].active);
        let Some(i) = all.iter().position(|x| *x == cur) else {
            return;
        };
        let n = all.len();
        let next = if forward {
            (i + 1) % n
        } else {
            (i + n - 1) % n
        };
        let (pi, di) = all[next];
        self.activate(pi, di);
    }

    /// Every document with unsaved changes, in every project. Returns
    /// false if any of them could not be written, so the caller can stop
    /// rather than run code that is not on disk. A document that has never
    /// had a path would open a file dialog, so it is left alone: Run and
    /// Debug work on files that exist.
    fn save_all_dirty(&mut self, cx: &mut ToolContext) -> bool {
        let (was_project, was_doc) = (self.active, self.projects[self.active].active);
        let mut ok = true;
        for pi in 0..self.projects.len() {
            for di in 0..self.projects[pi].docs.len() {
                let d = &self.projects[pi].docs[di];
                if !d.buf.dirty() {
                    continue;
                }
                // A document with no path is saved too: `save` falls back
                // to Save As and asks where it should go. It used to be
                // skipped, so a brand-new file was never written and never
                // even mentioned - the one case where running what is on
                // screen rather than on disk is certain. Owner's
                // requirement, 2026-10-17.
                self.active = pi;
                self.projects[pi].active = di;
                ok &= self.save(cx);
            }
        }
        self.active = was_project;
        self.projects[was_project].active = was_doc;
        ok
    }

    /// The names of the documents that would be written, for the prompt.
    fn dirty_names(&self, s: &Services) -> Vec<String> {
        self.projects
            .iter()
            .flat_map(|p| p.docs.iter())
            .filter(|d| d.buf.dirty())
            .map(|d| {
                let n = d.file_name();
                if n.is_empty() {
                    s.t("editor-untitled")
                } else {
                    n
                }
            })
            .collect()
    }

    /// Save from the keyboard, the toolbar or the palette: formatted
    /// first when Format on Save is on.
    fn save_by_hand(&mut self, cx: &mut ToolContext) {
        if cx.services.settings.read().editor.format_on_save {
            self.format_document(true, cx);
        } else {
            self.save_soon(cx);
        }
    }

    /// Format the document in front (editor.md §5), and then save it when
    /// that is what was asked for. A save says nothing of a document that
    /// nothing formats or that is laid out already.
    fn format_document(&mut self, save: bool, cx: &mut ToolContext) {
        let s = cx.services;
        let root = self.projects[self.active].root.clone();
        let d = self.doc_mut();
        if d.view.read_only || d.loading.is_some() || d.saving.is_some() {
            return;
        }
        if let Some(f) = &mut d.formatting {
            f.save |= save;
            return;
        }
        let language = d.view.language.clone();
        let file = d
            .path
            .clone()
            .unwrap_or_else(|| formatter::untitled(root.as_deref(), language.syntax_token));
        let command =
            formatter::resolve(language.name, &s.settings.read().editor.formatters, &file);
        let target = Self::lsp_target(&self.projects, self.active);
        let lsp = &mut self.lsp;
        let by_server =
            || target.is_some_and(|(path, d)| lsp.request_formatting(&path, &d.buf, &d.view));
        let json = language.syntax_token == "json";
        let way = formatter::way(command, by_server, json);
        let d = self.doc_mut();
        let mut formatting = Formatting {
            version: d.buf.version(),
            since: Instant::now(),
            save,
            command: None,
        };
        let told = match way {
            formatter::Way::Command(c) => {
                let text = d.buf.text();
                let title = s
                    .i18n
                    .t_args("editor-formatting", &[("name", &d.file_name())]);
                let answer = Arc::new(parking_lot::Mutex::new(None));
                formatting.command = Some((c.name.clone(), answer.clone()));
                d.formatting = Some(formatting);
                let dir = file.parent().unwrap_or(Path::new(".")).to_path_buf();
                s.jobs.spawn(title, "editor", move |job| async move {
                    let work = move || {
                        let new = formatter::run(&c, &dir, text.clone(), formatter::LIMIT, || {
                            job.is_cancelled()
                        });
                        let done = new.map(|new| formatter::changes(&text, &new));
                        let said = done.as_ref().map(|_| ()).map_err(|e| format!("{e:?}"));
                        *answer.lock() = Some(done);
                        said
                    };
                    let ended = tokio::task::spawn_blocking(work).await;
                    ended.unwrap_or_else(|e| Err(e.to_string()))
                });
                return;
            }
            formatter::Way::Server => {
                d.formatting = Some(formatting);
                return;
            }
            formatter::Way::Json => match json_format(true, &d.buf.text()) {
                JsonFormat::To(pretty) => {
                    d.view.replace_all_text(&mut d.buf, &mut d.cursors, &pretty);
                    None
                }
                JsonFormat::Invalid => Some((ToastLevel::Warning, "editor-format-json-invalid")),
                _ => Some((ToastLevel::Info, "editor-format-nothing")),
            },
            formatter::Way::Nothing => Some((ToastLevel::Info, "editor-format-none")),
        };
        if save {
            self.save_soon(cx);
        } else if let Some((level, key)) = told {
            cx.toast(level, s.t(key));
        }
    }

    /// The answers of formatter commands, and the servers that gave none.
    fn poll_formatting(&mut self, ctx: &egui::Context, cx: &mut ToolContext) {
        let mut ended = Vec::new();
        for (pi, p) in self.projects.iter().enumerate() {
            for (di, d) in p.docs.iter().enumerate() {
                let Some(f) = &d.formatting else {
                    continue;
                };
                match &f.command {
                    Some((_, answer)) => {
                        ended.extend(answer.lock().take().map(|done| (pi, di, done)));
                    }
                    None if f.since.elapsed() >= formatter::LIMIT => {
                        ended.push((pi, di, Err(formatter::Failure::TooLong)));
                    }
                    None => ctx.request_repaint_after(formatter::LIMIT),
                }
            }
        }
        for (pi, di, done) in ended {
            self.formatted(pi, di, done, cx);
        }
    }

    fn formatted(&mut self, pi: usize, di: usize, done: Formatted, cx: &mut ToolContext) {
        let s = cx.services;
        let d = &mut self.projects[pi].docs[di];
        let Some(was) = d.formatting.take() else {
            return;
        };
        let name = match &was.command {
            Some((name, _)) => name.clone(),
            None => s.t("editor-format-server"),
        };
        let mut said = None;
        match done {
            Ok(edits) if edits.is_empty() => {
                if !was.save {
                    cx.toast(ToastLevel::Info, s.t("editor-format-nothing"));
                }
            }
            Ok(_) if d.buf.version() != was.version => {
                cx.toast(ToastLevel::Info, s.t("editor-format-overtaken"));
            }
            Ok(edits) => d.view.apply_edits(&mut d.buf, &mut d.cursors, &edits, None),
            Err(formatter::Failure::Cancelled) => {}
            Err(failure) => {
                let message = match failure {
                    formatter::Failure::NotFound => s.t("editor-format-missing"),
                    formatter::Failure::TooLong => s.t("editor-format-slow"),
                    formatter::Failure::Refused(e) if e.is_empty() => s.t("editor-format-empty"),
                    formatter::Failure::Refused(e) | formatter::Failure::Broken(e) => e,
                    formatter::Failure::Cancelled => unreachable!("matched above"),
                };
                let first = message.lines().next().unwrap_or_default().to_string();
                cx.toast(
                    ToastLevel::Error,
                    s.i18n.t_args(
                        "editor-format-failed",
                        &[("name", &name), ("error", &first)],
                    ),
                );
                said = Some(message);
            }
        }
        if was.command.is_some()
            && let Some(path) = &d.path
        {
            let said = said.map(|message| (name.as_str(), message));
            self.lsp.set_unformatted(path, said);
        }
        if was.save {
            self.save_of(pi, di, cx);
        }
    }

    /// Save a document that need not be the one in front.
    fn save_of(&mut self, pi: usize, di: usize, cx: &mut ToolContext) {
        let (was_project, was_doc) = (self.active, self.projects[self.active].active);
        self.active = pi;
        let was_there = std::mem::replace(&mut self.projects[pi].active, di);
        self.save_soon(cx);
        self.projects[pi].active = was_there;
        self.active = was_project;
        self.projects[was_project].active = was_doc;
    }

    /// Write the document in front. A large buffer
    /// is written on the blocking pool and the status bar says Saving;
    /// `poll_files` marks the document saved when the write has ended. A
    /// small one is written here, as `save` does.
    fn save_soon(&mut self, cx: &mut ToolContext) {
        let Some(path) = self.doc().path.clone() else {
            self.save_as();
            return;
        };
        let d = self.doc();
        if d.loading.is_some() || d.saving.is_some() {
            // Not its file's text yet, or already on its way to disk.
            return;
        }
        if !off_thread(d.buf.len_chars() as u64) {
            self.save(cx);
            return;
        }
        // Another tab is writing this file: one write of a file at a time.
        let Some(mark) = WriteMark::take(&path) else {
            return;
        };
        let (trim, final_nl) = (self.trim_trailing, self.final_newline);
        let d = self.doc_mut();
        d.prepare_save(trim, final_nl);
        let bytes = d.buf.to_bytes();
        let name = d.file_name();
        let file = path.clone();
        let history = LocalHistory::for_save(cx.services, &path);
        let work = cx.services.runtime.offload(move || {
            // Off the list when the write has ended, however it ended.
            let _mark = mark;
            let before = history.as_ref().and_then(|_| read_to_keep(&file));
            hs_core::storage::write_atomic(&file, &bytes).map_err(|e| e.to_string())?;
            let written = std::fs::metadata(&file).and_then(|m| m.modified()).ok();
            if let Some(h) = history {
                h.keep(&file, before.as_deref(), &bytes, now_ms());
            }
            Ok(written)
        });
        d.saving = Some(Saving {
            version: d.buf.version(),
            name: name.clone(),
            path,
            work,
        });
        cx.status(cx.services.i18n.t_args("editor-saving", &[("name", &name)]));
    }

    /// Write the active document now and say whether it was written: the
    /// road for closing and for Save As, which go on only once the file
    /// is on disk.
    fn save(&mut self, cx: &mut ToolContext) -> bool {
        let Some(path) = self.doc().path.clone() else {
            return self.save_as();
        };
        if self.doc().loading.is_some() {
            // Its text is not its file's yet: writing it would empty the file.
            return false;
        }
        // A write of this file that is still under way off the UI thread
        // - this document's or another tab's - finishes first: two writes
        // of one file share a temporary name.
        while is_being_written(&path) {
            std::thread::sleep(Duration::from_millis(5));
        }
        // This write is the newer one: what the earlier one would have
        // reported is no longer this document's state.
        self.doc_mut().saving = None;
        let (trim, final_nl) = (self.trim_trailing, self.final_newline);
        let d = self.doc_mut();
        d.prepare_save(trim, final_nl);
        let bytes = d.buf.to_bytes();
        let name = d.file_name();
        let history = LocalHistory::for_save(cx.services, &path);
        let before = history.as_ref().and_then(|_| read_to_keep(&path));
        let saved = match hs_core::storage::write_atomic(&path, &bytes) {
            Ok(()) => {
                if let Some(h) = history {
                    let (file, at) = (path.clone(), now_ms());
                    cx.services
                        .runtime
                        .spawn_blocking(move || h.keep(&file, before.as_deref(), &bytes, at));
                }
                d.buf.mark_saved();
                d.saved_mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
                d.just_saved = Some(Instant::now());
                d.disk = DiskState::Clean;
                cx.services.events.publish(Event::FileSaved {
                    uri: format!("file://{}", path.display()),
                });
                cx.status(cx.services.i18n.t_args("editor-saved", &[("name", &name)]));
                true
            }
            Err(e) => {
                let msg = cx.services.i18n.t_args(
                    "editor-save-failed",
                    &[("name", &name), ("error", &e.to_string())],
                );
                cx.toast(ToastLevel::Error, msg);
                false
            }
        };
        if saved {
            let pa = self.active;
            let p = &self.projects[pa];
            let d = &p.docs[p.active];
            self.lsp.saved(&path, &d.buf);
        }
        saved
    }

    /// Ask where the active document goes. The dialog is answered on a
    /// later frame (`take_file_answer` saves it then), so this says
    /// `false`: nothing is on disk yet. What was waiting for the save -
    /// Run or Debug - goes on from there.
    fn save_as(&mut self) -> bool {
        if self.doc().loading.is_some() {
            // Its text is not here yet: there is nothing of it to save,
            // and naming it now would let the read land on the new name.
            return false;
        }
        let root = self.projects[self.active].root.clone();
        let dir = self
            .doc()
            .path
            .as_ref()
            .and_then(|p| p.parent())
            .or(root.as_deref())
            .map(Path::to_path_buf);
        let name = self.doc().file_name();
        let ask = EditorAsk::SaveAs {
            doc: self.doc().uid,
            then: self.saving_for,
        };
        self.file_ask.ask(ask, || {
            let mut dlg = hs_core::file_dialog::Dialog::new();
            if let Some(dir) = dir {
                dlg = dlg.set_directory(dir);
            }
            if !name.is_empty() {
                dlg = dlg.set_file_name(name);
            }
            dlg.save_file()
        });
        false
    }

    /// Save As, once the place is picked: the document takes the path and
    /// is written. It is found by its id, because the one in front may be
    /// another by now (Run saves every dirty document in turn).
    fn save_as_to(&mut self, doc: u64, path: PathBuf, cx: &mut ToolContext) -> bool {
        let Some((pi, di)) = self
            .projects
            .iter()
            .enumerate()
            .find_map(|(pi, p)| p.docs.iter().position(|d| d.uid == doc).map(|di| (pi, di)))
        else {
            return false;
        };
        let (was_project, was_doc) = (self.active, self.projects[self.active].active);
        self.active = pi;
        self.projects[pi].active = di;
        let ok = self.save_active_as(path, cx);
        // The save may have been of a document behind the one in front.
        if was_project < self.projects.len() && was_doc < self.projects[was_project].docs.len() {
            self.active = was_project;
            self.projects[was_project].active = was_doc;
        }
        ok
    }

    fn save_active_as(&mut self, path: PathBuf, cx: &mut ToolContext) -> bool {
        let d = self.doc_mut();
        d.path = Some(path.clone());
        d.view
            .set_language(languages::detect(&path.to_string_lossy()));
        d.view.read_only = false;
        d.read_only_reason = None;
        // A large document is written on the blocking pool, as Save does
        // (BUG-0163): it is not on disk yet, so this says `false`.
        let large = off_thread(d.buf.len_chars() as u64);
        let ok = if large {
            self.save_soon(cx);
            false
        } else {
            self.save(cx)
        };
        if ok || large {
            self.sync_watches();
            if let Some(pi) = self.project_for(&path) {
                self.projects[pi].index_dirty = true;
            }
        }
        ok
    }

    fn open_file_dialog(&mut self) {
        let root = self.projects[self.active].root.clone();
        self.file_ask.ask(EditorAsk::Open, || {
            let mut dlg = hs_core::file_dialog::Dialog::new();
            if let Some(dir) = root {
                dlg = dlg.set_directory(dir);
            }
            dlg.pick_file()
        });
    }

    fn open_folder_dialog(&mut self) {
        let root = self.projects[self.active].root.clone();
        self.file_ask.ask(EditorAsk::Open, || {
            let mut dlg = hs_core::file_dialog::Dialog::new();
            if let Some(dir) = root {
                dlg = dlg.set_directory(dir);
            }
            dlg.pick_folder()
        });
    }

    /// What a native file dialog answered, with what it was asked for
    /// (BUG-0098): taken at the start of a frame.
    /// Write what a rename changed in files that are not open, one rename
    /// after the other, and say what could not be written.
    fn poll_closed_edits(&mut self, cx: &mut ToolContext) {
        if let Some(failed) = self.writing_edits.as_ref().and_then(|w| w.take()) {
            self.writing_edits = None;
            for e in failed {
                cx.toast(ToastLevel::Error, e);
            }
        }
        if self.writing_edits.is_none() && !self.closed_edits.is_empty() {
            let edits = std::mem::take(&mut self.closed_edits);
            let write = move || edits.iter().filter_map(|e| e.write().err()).collect();
            self.writing_edits = Some(cx.services.runtime.offload(write));
        }
    }

    fn take_file_answer(&mut self, cx: &mut ToolContext) {
        match hs_core::download::saved(("editor-download", self.id)) {
            Some(Ok(to)) => cx.toast(
                ToastLevel::Success,
                cx.services
                    .i18n
                    .t_args("download-saved", &[("path", &to.display().to_string())]),
            ),
            Some(Err(e)) => cx.toast(ToastLevel::Error, e),
            None => {}
        }
        let Some((ask, path)) = self.file_ask.take_one() else {
            return;
        };
        match ask {
            EditorAsk::SaveAs { doc, then } => {
                let saved = self.save_as_to(doc, path.clone(), cx);
                if let Some(what) = then {
                    if saved {
                        // Run or Debug was waiting for this file: the other
                        // dirty documents, then what was asked for.
                        self.save_all_then(what, cx);
                    } else if self.projects.iter().any(|p| {
                        p.docs
                            .iter()
                            .any(|d| d.saving.as_ref().is_some_and(|w| w.path == path))
                    }) {
                        // Being written off the UI thread: go on when it
                        // has landed (BUG-0163).
                        self.after_save_as = Some((path, what));
                    }
                }
            }
            EditorAsk::Open => self.open_path(path, None, cx),
            EditorAsk::Zip(dir) => self.zip_to(&dir, path, cx),
            EditorAsk::AddProject => self.add_project_folder(&path, cx),
        }
    }

    /// Save every dirty document and, once all are on disk, do what was
    /// waiting for them. A document with no path asks where it goes and
    /// this is called again when it has been answered.
    fn save_all_then(&mut self, what: UnsavedFor, cx: &mut ToolContext) {
        self.saving_for = Some(what);
        let saved = self.save_all_dirty(cx);
        self.saving_for = None;
        if saved {
            self.after_unsaved(what, cx);
        }
    }

    /// How the assistant names the open file: relative to its project.
    fn ai_file_label(&self) -> String {
        match &self.doc().path {
            Some(p) => self.projects[self.active].relative(p),
            None => "untitled".into(),
        }
    }

    // ---- project tree and watcher ----------------------------------------------

    /// Expand these folders (outermost first, so each parent is loaded
    /// before its child is looked up). Folders gone from disk are skipped.
    fn expand_dirs(&mut self, dirs: &[PathBuf]) {
        let mut dirs: Vec<&PathBuf> = dirs
            .iter()
            .filter(|d| self.project_for(d).is_some() && d.is_dir())
            .collect();
        dirs.sort_by_key(|d| d.components().count());
        for d in dirs {
            let id = d.to_string_lossy().to_string();
            if !node_has_children(&self.nodes, &id) {
                set_children(&mut self.nodes, &id, load_children(d, self.material));
            }
            self.tree.expanded.insert(id);
        }
    }

    /// Expand every folder of the project in front (FEAT-0190). The
    /// folders are read on the blocking pool; [`Self::poll_expand`] opens
    /// them when they arrive.
    fn expand_all(&mut self, s: &Services) {
        let Some(root) = self.projects[self.active].root.clone() else {
            return;
        };
        let material = self.material;
        self.expand_job = Some(
            s.runtime
                .offload(move || expand_walk(&root, material, EXPAND_CAP)),
        );
    }

    /// Open the folders Expand All read, parents before their children.
    fn poll_expand(&mut self, cx: &mut ToolContext) {
        let Some((folders, capped)) = self
            .expand_job
            .as_ref()
            .and_then(hs_core::runtime::Offload::take)
        else {
            return;
        };
        self.expand_job = None;
        for (id, children) in folders {
            if !node_has_children(&self.nodes, &id) {
                set_children(&mut self.nodes, &id, children);
            }
            self.tree.expanded.insert(id);
        }
        if capped {
            let s = cx.services;
            cx.toast(
                ToastLevel::Info,
                s.i18n.t_args(
                    "editor-expand-capped",
                    &[("count", &EXPAND_CAP.to_string())],
                ),
            );
        }
    }

    /// Close every folder but the projects' own, so each project still
    /// shows its first level (FEAT-0190).
    fn collapse_all(&mut self) {
        self.expand_job = None;
        let roots: Vec<String> = self
            .projects
            .iter()
            .filter_map(|p| p.root.as_ref())
            .map(|r| r.to_string_lossy().to_string())
            .collect();
        self.tree.expanded.retain(|id| roots.contains(id));
    }

    /// The expanded folders under `root` in a stable order, for the layout.
    fn expanded_dirs(&self, root: &Path) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = self
            .tree
            .expanded
            .iter()
            .map(PathBuf::from)
            .filter(|p| p.starts_with(root))
            .collect();
        v.sort();
        v
    }

    fn start_watch(&mut self, services: &Services) {
        let (tx, rx) = mpsc::channel();
        let waker = services.runtime.waker();
        match notify::recommended_watcher(move |res| {
            let _ = tx.send(res);
            waker.request_repaint();
        }) {
            Ok(watcher) => {
                self.watch = Some(Watch {
                    watcher,
                    rx,
                    watched: Vec::new(),
                })
            }
            Err(e) => tracing::warn!("editor: file watcher unavailable: {e}"),
        }
    }

    /// Watch every project root and the folders of open files outside them.
    fn sync_watches(&mut self) {
        let roots: Vec<PathBuf> = self
            .projects
            .iter()
            .filter_map(|p| p.root.clone())
            .collect();
        self.git.sync(&roots);
        let mut want: Vec<(PathBuf, bool)> = roots.into_iter().map(|r| (r, true)).collect();
        for g in self.git.extra_watch_dirs() {
            want.push((g, false));
        }
        for p in &self.projects {
            for d in &p.docs {
                if let Some(path) = &d.path
                    && self.project_for(path).is_none()
                    && let Some(dir) = path.parent()
                    && !want.iter().any(|(w, _)| w == dir)
                {
                    want.push((dir.to_path_buf(), false));
                }
            }
        }
        let Some(w) = self.watch.as_mut() else { return };
        for old in w.watched.clone() {
            if !want.contains(&old) {
                let _ = w.watcher.unwatch(&old.0);
                w.watched.retain(|x| *x != old);
            }
        }
        for (dir, recursive) in want {
            if w.watched.contains(&(dir.clone(), recursive)) {
                continue;
            }
            let mode = if recursive {
                notify::RecursiveMode::Recursive
            } else {
                notify::RecursiveMode::NonRecursive
            };
            match w.watcher.watch(&dir, mode) {
                Ok(()) => w.watched.push((dir, recursive)),
                Err(e) => tracing::warn!("editor: watch {} failed: {e}", dir.display()),
            }
        }
    }

    fn poll_watch(&mut self, services: &Services) {
        let Some(w) = &self.watch else { return };
        let mut events = Vec::new();
        while let Ok(ev) = w.rx.try_recv() {
            if let Ok(ev) = ev {
                events.push(ev);
            }
        }
        if events.is_empty() {
            return;
        }
        let mut dirs_to_refresh: Vec<PathBuf> = Vec::new();
        for ev in events {
            use notify::EventKind as K;
            let structural = matches!(
                ev.kind,
                K::Create(_) | K::Remove(_) | K::Modify(notify::event::ModifyKind::Name(_))
            );
            for p in &ev.paths {
                self.git.on_fs_event(p);
                if toolwindows::is_build_file(p)
                    || structural
                        && self
                            .tw
                            .model_root()
                            .is_some_and(|r| hs_core::projects::is_sub_manifest(r, p))
                {
                    self.tw.model_dirty = true;
                }
                if structural {
                    if let Some(parent) = p.parent()
                        && !dirs_to_refresh.iter().any(|d| d == parent)
                    {
                        dirs_to_refresh.push(parent.to_path_buf());
                    }
                    for pr in &mut self.projects {
                        if pr.contains(p) {
                            pr.index_dirty = true;
                        }
                    }
                }
                let auto_reload = self.auto_reload;
                for pr in &mut self.projects {
                    for d in &mut pr.docs {
                        if d.path.as_deref() == Some(p.as_path()) {
                            d.on_disk_event(&ev.kind, auto_reload, services);
                        }
                    }
                }
            }
        }
        for dir in dirs_to_refresh {
            let id = dir.to_string_lossy().to_string();
            if node_has_children(&self.nodes, &id) {
                set_children(&mut self.nodes, &id, load_children(&dir, self.material));
            }
        }
        for pr in &mut self.projects {
            if pr.index_dirty
                && pr
                    .index_built_at
                    .is_none_or(|t| t.elapsed() > Duration::from_secs(2))
            {
                pr.rebuild_index();
            }
        }
    }

    fn refresh_tree(&mut self) {
        let expanded: Vec<String> = self.tree.expanded.iter().cloned().collect();
        for id in expanded {
            let dir = PathBuf::from(&id);
            if dir.is_dir() && node_has_children(&self.nodes, &id) {
                set_children(&mut self.nodes, &id, load_children(&dir, self.material));
            }
        }
        for p in &mut self.projects {
            p.index_dirty = true;
        }
        self.tw.model_dirty = true;
    }

    fn apply_git(
        &mut self,
        actions: Vec<git_view::GitAction>,
        ui: &egui::Ui,
        cx: &mut ToolContext,
    ) {
        for a in actions {
            match a {
                git_view::GitAction::OpenFile(p) => {
                    self.git.close_main();
                    self.open_path(p, None, cx);
                }
                git_view::GitAction::Restore(path, text) => self.restore_version(&path, &text, cx),
                git_view::GitAction::CopyPath(p) => ui.ctx().copy_text(p),
                git_view::GitAction::Toast(level, text) => cx.toast(level, text),
            }
        }
    }

    /// Local History of the document in front.
    fn local_history(&mut self, cx: &mut ToolContext) {
        let d = self.doc();
        let Some(path) = d.path.clone() else {
            cx.toast(
                ToastLevel::Info,
                cx.services.t("editor-local-history-no-file"),
            );
            return;
        };
        if d.loading.is_some() {
            return;
        }
        let text = d.buf.text();
        self.git.open_local_history(path, text, cx.services);
    }

    /// Put an earlier version's text into its document, as one undo step.
    fn restore_version(&mut self, path: &Path, text: &str, cx: &mut ToolContext) {
        let doc = self
            .projects
            .iter_mut()
            .flat_map(|p| &mut p.docs)
            .find(|d| d.path.as_deref() == Some(path) && d.loading.is_none());
        let Some(d) = doc.filter(|d| !d.view.read_only) else {
            let text = cx.services.t("editor-local-history-read-only");
            cx.toast(ToastLevel::Error, text);
            return;
        };
        d.view.replace_all_text(&mut d.buf, &mut d.cursors, text);
        d.view.scroll_to_cursor();
        self.git.close_main();
        let text = cx.services.t("editor-local-history-restored");
        cx.toast(ToastLevel::Success, text);
    }

    fn relative(&self, path: &Path) -> String {
        match self.project_for(path) {
            Some(pi) => self.projects[pi].relative(path),
            None => path.to_string_lossy().to_string(),
        }
    }

    // ---- ui pieces -----------------------------------------------------------

    /// The open files of this tab as a multi-row strip of file tabs.
    /// The row of file tabs. True when a tab asked to be maximized to
    /// the window, or restored (FEAT-0198).
    fn file_tabs(&mut self, ui: &mut egui::Ui, s: &Services, theme: &Theme) -> bool {
        struct FileTab {
            id: u64,
            title: String,
            dirty: bool,
            tooltip: String,
            /// The file list's icon for this file: the Material picture
            /// when those icons are on, the generic glyph when not
            /// (CR-0035).
            glyph: String,
            image: Option<egui::ImageSource<'static>>,
            /// With Material icons off, the glyph wears the colour of the
            /// language's picture.
            colour: Option<egui::Color32>,
        }
        impl hs_ui::tabs::TabItem for FileTab {
            fn id(&self) -> u64 {
                self.id
            }
            fn title(&self) -> String {
                self.title.clone()
            }
            fn icon(&self) -> &str {
                &self.glyph
            }
            fn icon_image(&self) -> Option<egui::ImageSource<'static>> {
                self.image.clone()
            }
            fn icon_colour(&self) -> Option<egui::Color32> {
                self.colour
            }
            fn pinned(&self) -> bool {
                false
            }
            fn dirty(&self) -> bool {
                self.dirty
            }
            fn tooltip(&self) -> String {
                self.tooltip.clone()
            }
        }
        // (project, doc) per strip position.
        let order: Vec<(usize, usize)> = self
            .projects
            .iter()
            .enumerate()
            .flat_map(|(pi, p)| (0..p.docs.len()).map(move |di| (pi, di)))
            .collect();
        let tabs: Vec<FileTab> = order
            .iter()
            .map(|&(pi, di)| {
                let d = &self.projects[pi].docs[di];
                let title = if d.path.is_some() {
                    d.file_name()
                } else {
                    s.t("editor-untitled")
                };
                let (glyph, image) = match fileicons::file_icon(self.material, &title, ph::FILE) {
                    hs_ui::tree::TreeIcon::Image(src) => (ph::FILE.to_string(), Some(src)),
                    hs_ui::tree::TreeIcon::Glyph(g) => (g, None),
                };
                let colour = image
                    .is_none()
                    .then(|| fileicons::picture_colour(&fileicons::for_file(&title)))
                    .flatten();
                FileTab {
                    id: d.uid,
                    glyph,
                    image,
                    colour,
                    tooltip: d
                        .path
                        .as_ref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_else(|| title.clone()),
                    title,
                    dirty: d.buf.dirty(),
                }
            })
            .collect();
        let pa = self.active;
        let active = self.projects[pa]
            .docs
            .get(self.projects[pa].active)
            .map(|d| d.uid);
        let labels = hs_ui::tabs::TabStripLabels {
            new_tab: s.t("editor-new-file"),
            close: s.t("editor-close-file"),
            close_others: s.t("editor-close-others"),
            close_left: s.t("tab-close-left"),
            close_right: s.t("tab-close-right"),
            pin: String::new(),
            unpin: String::new(),
            duplicate: String::new(),
            duplicate_blocked: String::new(),
            copy_path: s.t("editor-copy-path"),
            maximize: hs_ui::tabs::maximize_label(s, ui.ctx()),
        };
        let (min_width, sub_h) = {
            let st = s.settings.read();
            (
                st.appearance.min_file_tab_width,
                st.appearance.sub_tab_height(),
            )
        };
        let r = ui
            .push_id(self.id.with("file-tabs"), |ui| {
                hs_ui::tabs::TabStrip {
                    theme,
                    min_width,
                    gap: 2.0,
                    active,
                    labels: &labels,
                    compact: true,
                    show_new_tab: true,
                    height: Some(sub_h),
                    maximize: Some(hs_ui::tabs::maximized(ui.ctx())),
                }
                .show(ui, &tabs)
            })
            .inner;
        ui.add_space(2.0);
        let at = |id: u64| tabs.iter().position(|t| t.id == id).map(|i| order[i]);
        if let Some((pi, di)) = r.activated.and_then(at) {
            self.activate(pi, di);
        }
        if let Some((pi, di)) = r.close.and_then(at) {
            self.request_close(CloseTarget::File(pi, di), s);
        }
        if r.new_tab {
            self.new_file(s);
        }
        if let Some((from, to)) = r.reorder
            && let (Some(&(pf, df)), Some(&(pt, dt))) = (order.get(from), order.get(to))
            && pf == pt
        {
            let p = &mut self.projects[pf];
            let d = p.docs.remove(df);
            p.docs.insert(dt, d);
            p.active = dt;
            self.active = pf;
        }
        if let Some((id, action)) = r.menu
            && let Some((pi, di)) = at(id)
        {
            use hs_ui::tabs::TabMenuAction as M;
            match action {
                M::Close => self.request_close(CloseTarget::File(pi, di), s),
                M::CloseOthers => self.request_close(CloseTarget::Others(pi, di), s),
                M::CloseLeft => self.request_close(CloseTarget::Side(pi, di, true), s),
                M::CloseRight => self.request_close(CloseTarget::Side(pi, di, false), s),
                M::CopyPath => {
                    if let Some(p) = &self.projects[pi].docs[di].path {
                        ui.ctx().copy_text(p.to_string_lossy().to_string());
                    }
                }
                _ => {}
            }
        }
        r.maximize
    }

    /// The full path of the active file, under the file tabs and separated
    /// from the code by a rule. Click copies it; untitled buffers say so.
    fn path_row(&self, ui: &mut egui::Ui, s: &Services, theme: &Theme) {
        let d = self.doc();
        let text = d
            .path
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| s.t("editor-untitled"));
        // Material icons on: the file's own picture, as its tab wears.
        let name = d
            .path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned());
        let material = s.settings.read().appearance.material_icons("editor");
        let icon = hs_ui::fileicons::file_icon(
            material && name.is_some(),
            name.as_deref().unwrap_or_default(),
            ph::FILE_TEXT,
        );
        egui::Frame::new()
            .fill(theme.panel_bg)
            .inner_margin(egui::Margin {
                left: 10,
                right: 8,
                top: 3,
                bottom: 3,
            })
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    hs_ui::fileicons::show_icon(ui, &icon, 14.0, theme.text_muted);
                    let r = ui.add(
                        egui::Label::new(
                            egui::RichText::new(&text).small().color(theme.text_muted),
                        )
                        .truncate()
                        .selectable(false)
                        .sense(egui::Sense::click()),
                    );
                    if r.tip(s.t("editor-path-row-tip")).clicked() {
                        ui.ctx().copy_text(text.clone());
                    }
                });
            });
        let rect = ui.available_rect_before_wrap();
        ui.painter().hline(
            rect.x_range(),
            rect.top(),
            egui::Stroke::new(1.0, theme.border),
        );
        ui.add_space(1.0);
    }

    fn close_dialog(&mut self, ui: &mut egui::Ui, s: &Services) {
        let Some(target) = self.confirm_close else {
            return;
        };
        let (theme, _) = Self::theme(s);
        let names: Vec<String> = match target {
            CloseTarget::File(pi, di) => self
                .projects
                .get(pi)
                .and_then(|p| p.docs.get(di))
                .map(|d| vec![d.file_name()])
                .unwrap_or_default(),
            CloseTarget::Others(pi, di) => self
                .projects
                .get(pi)
                .map(|p| {
                    p.docs
                        .iter()
                        .enumerate()
                        .filter(|(i, d)| *i != di && d.buf.dirty())
                        .map(|(_, d)| d.file_name())
                        .collect()
                })
                .unwrap_or_default(),
            CloseTarget::Side(pi, di, left) => self
                .projects
                .get(pi)
                .map(|p| {
                    p.docs
                        .iter()
                        .enumerate()
                        .filter(|(i, d)| (if left { *i < di } else { *i > di }) && d.buf.dirty())
                        .map(|(_, d)| d.file_name())
                        .collect()
                })
                .unwrap_or_default(),
            CloseTarget::Project(pi) => self
                .projects
                .get(pi)
                .map(|p| {
                    p.docs
                        .iter()
                        .filter(|d| d.buf.dirty())
                        .map(|d| d.file_name())
                        .collect()
                })
                .unwrap_or_default(),
        };
        let names: Vec<String> = names
            .into_iter()
            .map(|n| {
                if n.is_empty() {
                    s.t("editor-untitled")
                } else {
                    n
                }
            })
            .collect();
        match hs_ui::dialog::confirm(
            ui.ctx(),
            &theme,
            "editor-close-unsaved",
            &s.t("editor-unsaved-title"),
            &s.i18n
                .t_args("editor-unsaved-body", &[("names", &names.join(", "))]),
            &s.t("editor-discard-close"),
            &s.t("cancel"),
            true,
        ) {
            hs_ui::dialog::DialogResult::Ok => {
                self.confirm_close = None;
                self.do_close(target, s);
            }
            hs_ui::dialog::DialogResult::Cancel => self.confirm_close = None,
            hs_ui::dialog::DialogResult::Open => {}
        }
    }

    /// Run or Debug was asked for with unsaved files: Save writes them all
    /// and carries on, Ignore carries on without, Cancel does neither.
    fn unsaved_before_running(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        let Some(what) = self.confirm_unsaved else {
            return;
        };
        let s = cx.services;
        let (theme, _) = Self::theme(s);
        let names = self.dirty_names(s);
        if names.is_empty() {
            self.confirm_unsaved = None;
            return;
        }
        let action = match what {
            UnsavedFor::Run => s.t("editor-run"),
            UnsavedFor::Debug => s.t("debug-button"),
            UnsavedFor::Tests => s.t("editor-tests-run"),
        };
        let decision = hs_ui::dialog::three_way(
            ui.ctx(),
            &theme,
            "editor-run-unsaved",
            &s.t("editor-run-unsaved-title"),
            &s.i18n.t_args(
                "editor-run-unsaved-body",
                &[("names", &names.join(", ")), ("action", &action)],
            ),
            &s.t("editor-run-unsaved-save"),
            &s.t("editor-run-unsaved-ignore"),
            &s.t("cancel"),
        );
        match decision {
            hs_ui::dialog::ThreeWay::Primary => {
                self.confirm_unsaved = None;
                self.save_all_then(what, cx);
            }
            hs_ui::dialog::ThreeWay::Secondary => {
                self.confirm_unsaved = None;
                self.after_unsaved(what, cx);
            }
            hs_ui::dialog::ThreeWay::Cancel => self.confirm_unsaved = None,
            hs_ui::dialog::ThreeWay::Open => {}
        }
    }

    fn after_unsaved(&mut self, what: UnsavedFor, cx: &mut ToolContext) {
        match what {
            UnsavedFor::Run => self.run_now(cx),
            UnsavedFor::Debug => self.debug_now(cx),
            UnsavedFor::Tests => self.tests_now(cx),
        }
    }

    /// Zip a folder to a place the user picks. The archive is written on a
    /// worker; the toast arrives through `zip_result` when it is done.
    fn download_zip(&mut self, dir: &Path) {
        let name = dir
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "folder".into());
        self.file_ask.ask(EditorAsk::Zip(dir.to_path_buf()), || {
            hs_core::file_dialog::Dialog::new()
                .set_file_name(format!("{name}.zip"))
                .add_filter("ZIP", &["zip"])
                .save_file()
        });
    }

    /// The archive of `dir`, once its place is picked.
    fn zip_to(&mut self, dir: &Path, target: PathBuf, cx: &mut ToolContext) {
        let name = dir
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "folder".into());
        let slot = std::sync::Arc::new(parking_lot::Mutex::new(None));
        self.zip_result = Some(slot.clone());
        let src = dir.to_path_buf();
        let waker = cx.services.runtime.waker();
        cx.toast(
            ToastLevel::Info,
            cx.services
                .i18n
                .t_args("editor-download-zipping", &[("name", &name)]),
        );
        std::thread::spawn(move || {
            let result = zip_dir(&src, &target).map(|n| (target, n));
            *slot.lock() = Some(result);
            waker.request_repaint();
        });
    }

    fn context_menu(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        let Some((path, pos)) = self.menu.clone() else {
            return;
        };
        let s = cx.services;
        let is_dir = path.is_dir();
        let root_of = self
            .projects
            .iter()
            .position(|p| p.root.as_deref() == Some(path.as_path()));
        let mut close = false;
        let area = egui::Area::new(self.id.with("ctx-menu"))
            .order(egui::Order::Foreground)
            .fixed_pos(pos)
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_min_width(200.0);
                    ui.set_max_width(240.0);
                    // Every menu item leads with its verb's glyph.
                    let item = |ui: &mut egui::Ui, glyph: &str, label: String| {
                        ui.add(
                            egui::Button::new(format!("{glyph} {label}"))
                                .frame(false)
                                .min_size(egui::vec2(ui.available_width(), 0.0)),
                        )
                        .clicked()
                    };
                    if !is_dir && item(ui, ph::ARROW_SQUARE_OUT, s.t("editor-open-in-new-tab")) {
                        cx.open_new_tab(
                            "editor",
                            Some(OpenRequest::File {
                                uri: path.to_string_lossy().to_string(),
                                line: None,
                            }),
                        );
                        close = true;
                    }
                    if item(ui, ph::TERMINAL_WINDOW, s.t("editor-open-terminal-here")) {
                        let dir = if is_dir {
                            path.clone()
                        } else {
                            path.parent().map(Path::to_path_buf).unwrap_or(path.clone())
                        };
                        // The editor's own terminal, in that folder: a
                        // shell asked for from the project tree belongs
                        // beside the tree. Owner's report, 2026-10-18.
                        self.terminal.show_in(s, &dir);
                        close = true;
                    }
                    ui.separator();
                    if is_dir {
                        if item(ui, ph::FILE_PLUS, s.t("editor-new-file")) {
                            self.prompt = Some(Prompt {
                                kind: PromptKind::NewFile(path.clone()),
                                text: String::new(),
                                focus: true,
                            });
                            close = true;
                        }
                        if item(ui, ph::FOLDER_PLUS, s.t("editor-new-folder")) {
                            self.prompt = Some(Prompt {
                                kind: PromptKind::NewFolder(path.clone()),
                                text: String::new(),
                                focus: true,
                            });
                            close = true;
                        }
                    }
                    if let Some(pi) = root_of {
                        if item(ui, ph::X, s.t("editor-close-project")) {
                            self.request_close(CloseTarget::Project(pi), s);
                            close = true;
                        }
                    } else {
                        if item(ui, ph::PENCIL_SIMPLE, s.t("editor-rename")) {
                            let name = path
                                .file_name()
                                .map(|n| n.to_string_lossy().to_string())
                                .unwrap_or_default();
                            self.prompt = Some(Prompt {
                                kind: PromptKind::Rename(path.clone()),
                                text: name,
                                focus: true,
                            });
                            close = true;
                        }
                        if item(ui, ph::TRASH, s.t("editor-delete")) {
                            self.confirm_delete = Some(path.clone());
                            close = true;
                        }
                    }
                    ui.separator();
                    if is_dir {
                        if item(ui, ph::FILE_ZIP, s.t("editor-download-zip")) {
                            self.download_zip(&path);
                            close = true;
                        }
                    } else if item(ui, ph::DOWNLOAD_SIMPLE, s.t("editor-download")) {
                        // `take_file_answer` says where it went.
                        hs_core::download::save_copy(("editor-download", self.id), &path);
                        close = true;
                    }
                    if !is_dir && item(ui, ph::CLOCK_COUNTER_CLOCKWISE, s.t("editor-local-history"))
                    {
                        self.open_path(path.clone(), None, cx);
                        self.local_history(cx);
                        close = true;
                    }
                    if item(ui, ph::COPY, s.t("editor-copy-path")) {
                        ui.ctx().copy_text(path.to_string_lossy().to_string());
                        close = true;
                    }
                    if item(ui, ph::COPY, s.t("editor-copy-relative-path")) {
                        ui.ctx().copy_text(self.relative(&path));
                        close = true;
                    }
                    if item(ui, ph::FOLDER_OPEN, s.t("editor-reveal")) {
                        reveal(&path);
                        close = true;
                    }
                });
            });
        let clicked_outside = ui.input(|i| i.pointer.any_pressed())
            && !ui
                .input(|i| i.pointer.interact_pos())
                .is_some_and(|p| area.response.rect.contains(p));
        if close || clicked_outside || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.menu = None;
        }
    }

    fn prompt_modal(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        let Some(mut prompt) = self.prompt.take() else {
            return;
        };
        let s = cx.services;
        let title = match &prompt.kind {
            PromptKind::NewFile(_) => s.t("editor-new-file"),
            PromptKind::NewFolder(_) => s.t("editor-new-folder"),
            PromptKind::Rename(_) => s.t("editor-rename"),
        };
        let mut done = false;
        let mut cancel = false;
        let modal = egui::Modal::new(self.id.with("prompt")).show(ui.ctx(), |ui| {
            ui.set_width(380.0);
            ui.heading(title);
            ui.add_space(6.0);
            hs_ui::form::centred_row(ui, |ui| {
                ui.label(s.t("editor-name-prompt"));
                let r =
                    ui.add(hs_ui::form::line_edit(&mut prompt.text).desired_width(f32::INFINITY));
                if prompt.focus {
                    r.request_focus();
                    prompt.focus = false;
                }
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    done = true;
                }
            });
            ui.add_space(10.0);
            hs_ui::dialog::button_row(ui, |ui| {
                if ui
                    .button(format!("{} {}", hs_ui::icons::ph::CHECK, s.t("ok")))
                    .clicked()
                {
                    done = true;
                }
                if ui
                    .button(format!("{} {}", hs_ui::icons::ph::X, s.t("cancel")))
                    .clicked()
                {
                    cancel = true;
                }
            });
        });
        if modal.should_close() {
            cancel = true;
        }
        if done && !prompt.text.trim().is_empty() {
            let name = prompt.text.trim();
            let result = match &prompt.kind {
                PromptKind::NewFile(dir) => {
                    let p = dir.join(name);
                    if p.exists() {
                        Err("exists".to_string())
                    } else {
                        if let Some(parent) = p.parent() {
                            let _ = std::fs::create_dir_all(parent);
                        }
                        std::fs::write(&p, b"")
                            .map(|_| Some(p))
                            .map_err(|e| e.to_string())
                    }
                }
                PromptKind::NewFolder(dir) => std::fs::create_dir_all(dir.join(name))
                    .map(|_| None)
                    .map_err(|e| e.to_string()),
                PromptKind::Rename(old) => {
                    let new = old.with_file_name(name);
                    std::fs::rename(old, &new)
                        .map(|_| {
                            self.renamed(old, &new);
                            None
                        })
                        .map_err(|e| e.to_string())
                }
            };
            match result {
                Ok(Some(new_file)) => self.open_path(new_file, None, cx),
                Ok(None) => {}
                Err(e) => cx.toast(ToastLevel::Error, e),
            }
            self.refresh_tree();
        } else if !done && !cancel {
            self.prompt = Some(prompt);
        }
    }

    /// A file or folder was renamed in the tree: open files follow it.
    fn renamed(&mut self, old: &Path, new: &Path) {
        for p in &mut self.projects {
            for d in &mut p.docs {
                let Some(path) = d.path.clone() else { continue };
                if let Ok(rest) = path.strip_prefix(old) {
                    let moved = if rest.as_os_str().is_empty() {
                        new.to_path_buf()
                    } else {
                        new.join(rest)
                    };
                    if path == old {
                        d.view
                            .set_language(languages::detect(&moved.to_string_lossy()));
                    }
                    d.path = Some(moved);
                }
            }
        }
        self.select_in_tree();
    }

    fn delete_dialog(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        let Some(path) = self.confirm_delete.clone() else {
            return;
        };
        let s = cx.services;
        let (theme, _) = Self::theme(s);
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        match hs_ui::dialog::confirm(
            ui.ctx(),
            &theme,
            "editor-delete",
            &s.t("editor-delete"),
            &s.i18n.t_args("editor-delete-confirm", &[("name", &name)]),
            &s.t("editor-delete"),
            &s.t("cancel"),
            true,
        ) {
            hs_ui::dialog::DialogResult::Ok => {
                // A folder can hold a build's worth of files: removed on
                // the blocking pool, with the status bar saying so, and
                // the tree read again when it is gone (`poll_files`).
                cx.status(s.i18n.t_args("editor-deleting", &[("name", &name)]));
                self.deleting.push(s.runtime.offload(move || {
                    let r = if path.is_dir() {
                        std::fs::remove_dir_all(&path)
                    } else {
                        std::fs::remove_file(&path)
                    };
                    r.map_err(|e| e.to_string())
                }));
                self.confirm_delete = None;
            }
            hs_ui::dialog::DialogResult::Cancel => self.confirm_delete = None,
            hs_ui::dialog::DialogResult::Open => {}
        }
    }
}

impl EditorTool {
    /// Ctrl+F5: continue a stopped session, start the last configuration
    /// again, or open the picker.
    fn debug_start(&mut self, cx: &mut ToolContext) {
        // Debugging a file that is not on disk steps through stale code, so
        // ask first; the answer comes back through unsaved_before_running.
        if self
            .debug
            .state()
            .is_none_or(|st| st == debug::State::Ended)
            && !self.dirty_names(cx.services).is_empty()
        {
            self.confirm_unsaved = Some(UnsavedFor::Debug);
            return;
        }
        self.debug_now(cx);
    }

    fn debug_now(&mut self, cx: &mut ToolContext) {
        match self.debug.state() {
            Some(debug::State::Stopped) => self.debug.continue_(),
            Some(st) if st != debug::State::Ended => {}
            _ => {
                let root = self.projects[self.active].root.clone();
                let file = self.doc().path.clone();
                // The ones made from the build files, in the user's order.
                self.configs(cx.services);
                self.debug
                    .refresh_configs(root.as_deref(), file.as_deref(), &self.rb.launches);
                if !self.debug.start_last(cx.services) {
                    self.debug.picker_open = true;
                }
            }
        }
    }

    /// Run the active file or project in a new terminal tab (F5), or
    /// continue a stopped debug session.
    fn run_current(&mut self, cx: &mut ToolContext) {
        if self.debug.state() == Some(debug::State::Stopped) {
            self.debug.continue_();
            return;
        }
        // Running what is on screen rather than what is on disk is the
        // classic wasted debugging hour: ask before it happens.
        if !self.dirty_names(cx.services).is_empty() {
            self.confirm_unsaved = Some(UnsavedFor::Run);
            return;
        }
        self.run_now(cx);
    }

    fn run_now(&mut self, cx: &mut ToolContext) {
        // The configuration the toolbar shows: the file in front, a
        // module of the build, or one the user saved (FEAT-0186).
        let Some(c) = self.selected_config(cx.services) else {
            cx.toast(ToastLevel::Info, cx.services.t("editor-run-none"));
            return;
        };
        // In the editor's own terminal, not a tab of the Terminal
        // activity: running a project is editing work, and changing
        // activity to watch it is what interrupts it.
        // Owner's report, 2026-10-18.
        self.terminal
            .run_with_env(cx.services, Some(&c.cwd), &c.command, c.web, &c.env);
    }

    /// The project this tab's folder holds (Maven, Gradle, Cargo, npm, …).
    fn project(&mut self) -> Option<project::Project> {
        self.projects[self.active].detected()
    }

    /// What Build builds, and where: the project the folder is, else the
    /// Java build below it that holds the file in front, else the first
    /// one below (FEAT-0230).
    fn build_target(&mut self) -> Option<(PathBuf, project::Project)> {
        let root = self.projects[self.active].root.clone()?;
        if let Some(p) = self.project() {
            return Some((root, p));
        }
        let file = self.doc().path.clone();
        self.rb
            .sub_of(file.as_deref())
            .or_else(|| self.rb.subs.first())
            .map(|b| (b.dir.clone(), b.project.clone()))
    }

    /// Build the project in the editor's terminal.
    fn build_now(&mut self, cx: &mut ToolContext) {
        let Some((root, p)) = self.build_target() else {
            cx.toast(ToastLevel::Info, cx.services.t("editor-build-none"));
            return;
        };
        let cmd = {
            let st = cx.services.settings.read();
            project::build_command(&p, &st.editor)
        };
        self.terminal.run(cx.services, Some(&root), &cmd, false);
    }
}

/// The command that runs `path`: a project runner found at `root` (Cargo,
/// npm, Make, Gradle, Maven, Go) wins over the file's interpreter.
pub fn run_plan(
    path: &Path,
    root: Option<&Path>,
    settings: &hs_core::settings::Editor,
) -> Option<(PathBuf, String)> {
    let project = root.and_then(project::detect);
    run_plan_with(path, root, project.as_ref(), settings)
}

/// `run_plan` with the project already detected (the editor caches it).
pub fn run_plan_with(
    path: &Path,
    root: Option<&Path>,
    project: Option<&project::Project>,
    settings: &hs_core::settings::Editor,
) -> Option<(PathBuf, String)> {
    let file = path.file_name()?.to_string_lossy().to_string();
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let dir = path.parent().map(Path::to_path_buf)?;
    let q = |p: &Path| {
        let t = p.to_string_lossy().to_string();
        if t.contains(' ') {
            format!("\"{t}\"")
        } else {
            t
        }
    };
    // What the folder itself is (Maven, Gradle, Cargo, npm, …) decides
    // how to run its own code: that is where Spring Boot's goal, a
    // project's wrapper and the configured Maven/Gradle paths come from.
    // Owner's requirement, 2026-10-17.
    if let Some(root) = root
        && let Some(p) = project
        && (project::owns_file(p.kind, &ext) || project::is_manifest(p.kind, &file))
    {
        return Some((root.to_path_buf(), project::run_command(p, settings)));
    }
    if let Some(root) = root {
        let has = |n: &str| root.join(n).is_file();
        let project = match ext.as_str() {
            "rs" if has("Cargo.toml") => Some("cargo run".to_string()),
            "go" if has("go.mod") => Some("go run .".to_string()),
            "java" | "kt" if has("gradlew") || has("build.gradle") || has("build.gradle.kts") => {
                Some(
                    if cfg!(windows) {
                        "gradlew.bat run"
                    } else {
                        "./gradlew run"
                    }
                    .to_string(),
                )
            }
            "java" if has("pom.xml") => Some("mvn -q compile exec:java".to_string()),
            "js" | "ts" | "jsx" | "tsx" | "mjs" if has("package.json") => {
                Some("npm start".to_string())
            }
            "cs" if std::fs::read_dir(root).ok().is_some_and(|rd| {
                rd.flatten()
                    .any(|e| e.path().extension().is_some_and(|x| x == "csproj"))
            }) =>
            {
                Some("dotnet run".to_string())
            }
            _ => None,
        };
        if let Some(cmd) = project {
            return Some((root.to_path_buf(), cmd));
        }
        if file.eq_ignore_ascii_case("makefile") {
            return Some((dir, "make".into()));
        }
        if file == "package.json" {
            return Some((dir, "npm start".into()));
        }
        if file == "Cargo.toml" {
            return Some((dir, "cargo run".into()));
        }
    }
    let cmd = match ext.as_str() {
        "py" => format!("python {}", q(path)),
        "js" | "mjs" | "cjs" => format!("node {}", q(path)),
        "ts" => format!("npx tsx {}", q(path)),
        "sh" | "bash" => format!("bash {}", q(path)),
        "ps1" => format!("pwsh -File {}", q(path)),
        "bat" | "cmd" => q(path),
        "rb" => format!("ruby {}", q(path)),
        "php" => format!("php {}", q(path)),
        "go" => format!("go run {}", q(path)),
        "rs" => format!(
            "rustc {} -o {} && {}",
            q(path),
            q(&dir.join(format!("{}.exe", path.file_stem()?.to_string_lossy()))),
            q(&dir.join(format!("{}.exe", path.file_stem()?.to_string_lossy())))
        ),
        "java" => format!("java {}", q(path)),
        "kts" => format!("kotlinc -script {}", q(path)),
        "lua" => format!("lua {}", q(path)),
        "pl" => format!("perl {}", q(path)),
        "r" => format!("Rscript {}", q(path)),
        "sql" => return None,
        _ => return None,
    };
    Some((dir, cmd))
}

/// The project list, the dashboard and the work pane's left column.
impl EditorTool {
    /// Where the editor's terminal should open.
    ///
    /// The project's own root, every time there is one. A tab showing a
    /// loose file has no project root, and the fallback used to be the
    /// *workspace* root - the app's own data folder, which is nobody's
    /// idea of where to run a build (owner's report, 2026-10-27). The
    /// file's own folder is the honest answer there.
    fn terminal_cwd(&self) -> Option<PathBuf> {
        if let Some(r) = self.projects[self.active].root.clone() {
            return Some(r);
        }
        // A tab may hold several projects; any real root beats none.
        if let Some(r) = self.projects.iter().find_map(|p| p.root.clone()) {
            return Some(r);
        }
        self.doc()
            .path
            .as_ref()
            .and_then(|p| p.parent())
            .map(Path::to_path_buf)
    }

    /// Add `root` to the workspace's project list and open it.
    ///
    /// A folder already listed is opened rather than added twice: two
    /// rows for one folder is never what the gesture meant.
    fn add_project_folder(&mut self, root: &Path, cx: &mut ToolContext) {
        let s = cx.services;
        let existing = s.projects.read().by_root(root).map(|p| p.id.clone());
        if existing.is_none() {
            let entry = hs_core::projects::ProjectEntry::for_root(root);
            if let Err(e) = s.projects.write().upsert(entry) {
                cx.toast(ToastLevel::Error, e.to_string());
                return;
            }
        }
        cx.open(
            "editor",
            Some(OpenRequest::File {
                uri: root.to_string_lossy().to_string(),
                line: None,
            }),
        );
    }

    /// Keep the cached project name, language and workspace name true.
    ///
    /// `title()` and `tab_icon()` are asked every frame and handed no
    /// services, so what they show has to be sitting on the tool already.
    /// One lock read a frame, and nothing is cloned unless it changed.
    fn sync_project(&mut self, s: &Services) {
        let ws = s.workspace.read().meta.name.clone();
        if ws != self.ws_name {
            self.ws_name = ws;
        }
        let Some(root) = self.root().map(|r| r.to_path_buf()) else {
            self.proj_name.clear();
            self.proj_lang.clear();
            return;
        };
        let found = s
            .projects
            .read()
            .by_root(&root)
            .map(|p| (p.label(), p.language.clone()));
        match found {
            Some((name, lang)) => {
                if name != self.proj_name {
                    self.proj_name = name;
                }
                if lang != self.proj_lang {
                    self.proj_lang = lang;
                }
            }
            None => {
                // A folder opened without being saved to the list: it is
                // still a project as far as this tab is concerned, so it
                // keeps the folder's name and a detected language rather
                // than reading as nothing at all.
                self.proj_name.clear();
                let mut lang = hs_core::projects::detect_language(&root);
                if lang.is_empty() {
                    lang = self.sub_langs.first().copied().unwrap_or_default();
                }
                if lang != self.proj_lang {
                    self.proj_lang = lang.to_string();
                }
            }
        }
    }

    /// The activity's dashboard: what this workspace has, and a card per
    /// project to open it.
    /// The activity's home page, laid out as the Scratchpad's is: a
    /// band, the figures, and a section per thing a reader might want to
    /// do - start a project, open a saved one, or go back to one already
    /// open (owner's requirement, 2026-10-27).
    fn dashboard(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        let s = cx.services;
        let (theme, _) = Self::theme(s);
        let projects: Vec<(String, String, String, hs_ui::icons::ConnIcon)> = s
            .projects
            .read()
            .all()
            .iter()
            .map(|p| {
                (
                    p.id.clone(),
                    p.label(),
                    p.root.display().to_string(),
                    hs_ui::icons::language_conn_icon(&p.language),
                )
            })
            .collect();
        let tabs = s.open_tabs.of("editor");
        let labels = hs_ui::dashboard::DashboardLabels {
            open_heading: &s.t("dash-open"),
            nothing_open: &s.t("dash-nothing-open"),
            no_preview: &s.t("dash-no-preview"),
        };
        let mut add = false;
        let mut manage = false;
        let mut open: Option<String> = None;
        let mut remove: Option<String> = None;
        let mut focus: Option<u64> = None;
        egui::ScrollArea::vertical()
            .id_salt(self.id.with("dashboard"))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                hs_ui::dashboard::head(
                    ui,
                    &theme,
                    // The activity's own mark, the one the rail shows -
                    // not the workspace glyph the *tab* wears.
                    DESCRIPTOR.icon,
                    &s.t("tool-editor"),
                    &s.t("editor-dash-sub"),
                );
                hs_ui::dashboard::rule(ui, &theme);

                let material = s.settings.read().appearance.material_icons("editor");
                hs_ui::dashboard::stats(
                    ui,
                    &theme,
                    &[
                        hs_ui::dashboard::Stat {
                            icon: ph::FOLDER,
                            value: &projects.len().to_string(),
                            label: &s.t("editor-dash-projects"),
                            picture: hs_ui::dashboard::picture(material, "project"),
                        },
                        hs_ui::dashboard::Stat {
                            icon: ph::COLUMNS,
                            value: &s.open_tabs.projects().len().to_string(),
                            label: &s.t("dash-open-tabs"),
                            picture: hs_ui::dashboard::picture(material, "tabs"),
                        },
                    ],
                );
                hs_ui::dashboard::rule(ui, &theme);

                hs_ui::dashboard::section(ui, &theme, &s.t("dash-start-here"));
                ui.horizontal(|ui| {
                    ui.add_space(8.0);
                    if ui
                        .add(
                            egui::Button::new(
                                egui::RichText::new(format!(
                                    "{} {}",
                                    ph::FOLDER_PLUS,
                                    s.t("editor-add-project")
                                ))
                                .size(14.0)
                                .color(egui::Color32::WHITE),
                            )
                            .min_size(egui::vec2(200.0, 32.0))
                            .fill(theme.accent),
                        )
                        .clicked()
                    {
                        add = true;
                    }
                    ui.add_space(8.0);
                    if ui
                        .add(
                            egui::Button::new(
                                egui::RichText::new(format!(
                                    "{} {}",
                                    ph::GEAR,
                                    s.t("editor-manage-projects")
                                ))
                                .size(14.0),
                            )
                            .min_size(egui::vec2(200.0, 32.0)),
                        )
                        .clicked()
                    {
                        manage = true;
                    }
                });
                hs_ui::dashboard::rule(ui, &theme);

                hs_ui::dashboard::section(ui, &theme, &s.t("editor-dash-saved"));
                if projects.is_empty() {
                    ui.horizontal(|ui| {
                        ui.add_space(8.0);
                        hs_ui::form::note(ui, &theme, ph::LIGHTBULB, &s.t("editor-no-projects"));
                    });
                } else {
                    // A grid of equal cells rather than a column of rows:
                    // a project is a name and a path, which is narrow,
                    // and one per row left most of a wide pane empty.
                    const CELL: f32 = 300.0;
                    let spacing = ui.spacing().item_spacing.x;
                    let avail = (ui.available_width() - 32.0).max(CELL);
                    let columns = (((avail + spacing) / (CELL + spacing)).floor() as usize).max(1);
                    ui.horizontal(|ui| {
                        ui.add_space(8.0);
                        egui::Grid::new("editor-saved-projects")
                            .num_columns(columns)
                            .spacing([spacing, spacing])
                            .show(ui, |ui| {
                                for (i, (id, name, path, icon)) in projects.iter().enumerate() {
                                    let card = hs_ui::dashboard::item_button_icon(
                                        ui, &theme, *icon, name, path, CELL,
                                    );
                                    if card.clicked() {
                                        open = Some(id.clone());
                                    }
                                    // Remove From List, as the sidebar
                                    // has it; the shell asks first and
                                    // never touches the folder (CR-0067).
                                    card.context_menu(|ui| {
                                        if ui
                                            .button(format!(
                                                "{} {}",
                                                hs_ui::icons::TRASH,
                                                s.t("settings-project-remove")
                                            ))
                                            .clicked()
                                        {
                                            remove = Some(id.clone());
                                            ui.close();
                                        }
                                    });
                                    if (i + 1) % columns == 0 {
                                        ui.end_row();
                                    }
                                }
                            });
                    });
                }
                hs_ui::dashboard::rule(ui, &theme);

                if let Some(id) = hs_ui::dashboard::open_tabs_section(ui, &theme, &tabs, &labels) {
                    focus = Some(id);
                }
                ui.add_space(8.0);
            });
        if manage {
            cx.actions.push(hs_core::tool::Action::RunCommand {
                id: "settings:editor:projects".into(),
            });
        }
        if let Some(id) = remove {
            cx.actions.push(hs_core::tool::Action::RunCommand {
                id: format!("project:remove:{id}"),
            });
        }
        if let Some(id) = open {
            let root = s.projects.read().by_id(&id).map(|p| p.root.clone());
            if let Some(root) = root {
                cx.open(
                    "editor",
                    Some(OpenRequest::File {
                        uri: root.to_string_lossy().to_string(),
                        line: None,
                    }),
                );
            }
        }
        if let Some(tab_id) = focus {
            cx.actions.push(hs_core::tool::Action::FocusTab { tab_id });
        }
        if add {
            self.file_ask.ask(EditorAsk::AddProject, || {
                hs_core::file_dialog::Dialog::new().pick_folder()
            });
        }
    }

    /// Add `root` as a project (or find it) and make it the one new files go to.
    fn add_project(&mut self, root: PathBuf) -> usize {
        let root = normalize_path(std::fs::canonicalize(&root).unwrap_or(root));
        if let Some(i) = self
            .projects
            .iter()
            .position(|p| p.root.as_deref().is_some_and(|old| same_path(old, &root)))
        {
            return i;
        }
        let id = root.to_string_lossy().to_string();
        let name = root
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| id.clone());
        let icon = fileicons::folder_icon(self.material, &name, hs_ui::icons::ph::FOLDER);
        let mut node =
            TreeNode::branch(id.clone(), name, icon, load_children(&root, self.material));
        node.leaf = false;
        self.nodes.push(node);
        self.tree.expanded.insert(id);
        // Keep "Other Files" last.
        let at = self
            .projects
            .iter()
            .position(|p| p.root.is_none())
            .unwrap_or(self.projects.len());
        let before = self.projects.len();
        self.projects.insert(at, Project::new(Some(root)));
        if self.active < before && self.active >= at {
            // The active project moved one place down.
            self.active += 1;
        }
        // Files open in "Other Files" that belong to the new project move to it.
        if let Some(li) = self.projects.iter().position(|p| p.root.is_none()) {
            let mut moved = Vec::new();
            let mut i = 0;
            while i < self.projects[li].docs.len() {
                let inside = self.projects[li].docs[i]
                    .path
                    .as_ref()
                    .is_some_and(|p| self.projects[at].contains(p));
                if inside {
                    moved.push(self.projects[li].docs.remove(i));
                } else {
                    i += 1;
                }
            }
            self.projects[at].docs.extend(moved);
        }
        self.projects[at].rebuild_index();
        self.sync_watches();
        at
    }

    /// The work pane's left column: the view its stripe picked - Project
    /// (the file tree), Commit (Source Control), Structure or the build
    /// tool's modules (FEAT-0180).
    ///
    /// This used to be the activity sidebar. The sidebar now lists every
    /// project in the workspace, which is a different question - "what
    /// could I open?" rather than "what is in the thing I have open?" -
    /// and the two want to be visible at the same time (owner's
    /// requirement, 2026-10-26).
    fn workspace_column(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) -> bool {
        let s = cx.services;
        let (theme, _) = Self::theme(s);
        match self.side() {
            toolwindows::Side::Structure => {
                self.structure_column(ui, s, &theme);
                return true;
            }
            toolwindows::Side::Build => {
                self.build_column(ui, cx);
                return true;
            }
            toolwindows::Side::Project | toolwindows::Side::Commit => {}
        }
        if self.git.sidebar {
            let projects: Vec<(PathBuf, String)> = self
                .projects
                .iter()
                .filter_map(|p| {
                    p.root.clone().map(|r| {
                        let name = r
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_else(|| r.to_string_lossy().to_string());
                        (r, name)
                    })
                })
                .collect();
            let actions = self.git.sidebar_ui(ui, s, &theme, &projects);
            self.apply_git(actions, ui, cx);
            return true;
        }
        let has_folder = !self.nodes.is_empty();
        // New Folder, New File and Refresh, labelled while the column is
        // wide enough and icons only when it is not; the title takes what
        // is left and truncates rather than running under the buttons
        // (CR-0035). Closing a project and opening another folder are the
        // project list's and the palette's, not this header's.
        let actions = [
            (ph::FOLDER_PLUS, s.t("editor-new-folder")),
            (ph::FILE_PLUS, s.t("editor-new-file")),
            (ph::ARROWS_OUT_LINE_VERTICAL, s.t("editor-expand-all")),
            (ph::ARROWS_IN_LINE_VERTICAL, s.t("editor-collapse-all")),
            (ph::ARROW_CLOCKWISE, s.t("editor-refresh")),
        ];
        let mut clicked: Option<usize> = None;
        hs_ui::form::header_bar(ui, &theme, |ui| {
            let title = s.t("editor-project");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if has_folder {
                    let labelled = column_header_buttons_fit(ui, &title, &actions);
                    if !labelled {
                        // Five icons and the title share a narrow column:
                        // the icons close up so the title is shown whole.
                        ui.spacing_mut().item_spacing.x = 0.0;
                    }
                    // Right to left: Refresh is drawn first and ends up last.
                    for (i, (icon, label)) in actions.iter().enumerate().rev() {
                        let r = if labelled {
                            hs_ui::toolbar::btn(ui, &theme, icon, label)
                        } else {
                            ui.add(|ui: &mut egui::Ui| {
                                hs_ui::form::icon_button(ui, &theme, icon, 16.0, false)
                            })
                            .tip(label)
                        };
                        if r.clicked() {
                            clicked = Some(i);
                        }
                    }
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add(
                        egui::Label::new(egui::RichText::new(title).strong().size(15.0)).truncate(),
                    );
                });
            });
        });
        match clicked {
            Some(2) => self.expand_all(s),
            Some(3) => self.collapse_all(),
            Some(4) => self.refresh_tree(),
            Some(i) => {
                let root = self.projects[self.active]
                    .root
                    .clone()
                    .or_else(|| self.projects.iter().find_map(|p| p.root.clone()));
                if let Some(root) = root {
                    // Inside the selected folder, or beside the selected
                    // file, or at the project's root.
                    let dir = self
                        .tree
                        .selected
                        .as_ref()
                        .map(PathBuf::from)
                        .map(|p| {
                            if p.is_dir() {
                                p
                            } else {
                                p.parent().map(Path::to_path_buf).unwrap_or(root.clone())
                            }
                        })
                        .unwrap_or(root);
                    let kind = if i == 0 {
                        PromptKind::NewFolder(dir)
                    } else {
                        PromptKind::NewFile(dir)
                    };
                    self.prompt = Some(Prompt {
                        kind,
                        text: String::new(),
                        focus: true,
                    });
                }
            }
            None => {}
        }
        ui.add_space(4.0);
        if !has_folder {
            ui.label(egui::RichText::new(s.t("editor-no-folder")).weak());
            return true;
        }
        self.git.decorate(&mut self.nodes, &theme);
        self.decorate_tree(&theme);
        // A file or folder dragged to an S3 listing or an SSH host's
        // folder uploads there (FEAT-0223).
        self.tree.draggable = true;
        let resp = egui::ScrollArea::both()
            .id_salt(self.id.with("tree"))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                hs_ui::tree::show(ui, &theme, &mut self.tree, &self.nodes)
            })
            .inner;
        if let Some(path) = resp.dragged.map(PathBuf::from) {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            hs_ui::drops::start(ui.ctx(), name, DragItem::Files(vec![path]));
        }
        for id in resp.load {
            let dir = PathBuf::from(&id);
            set_children(&mut self.nodes, &id, load_children(&dir, self.material));
        }
        if let Some(id) = resp.clicked.or(resp.double_clicked) {
            let p = PathBuf::from(&id);
            if p.is_file() {
                self.open_path(p, None, cx);
            }
        }
        if let Some(id) = resp.secondary
            && let Some(pos) = ui.input(|i| i.pointer.interact_pos())
        {
            self.menu = Some((PathBuf::from(id), pos));
        }
        self.context_menu(ui, cx);
        true
    }
}

impl Tool for EditorTool {
    fn descriptor(&self) -> &ToolDescriptor {
        &DESCRIPTOR
    }

    fn title(&self) -> Cow<'_, str> {
        if self.is_home {
            return Cow::Owned(self.ws_name.clone());
        }
        // The *project's* name, which the user chose, in preference to
        // the folder's - they are often not the same thing.
        if !self.proj_name.is_empty() {
            return Cow::Owned(self.proj_name.clone());
        }
        if let Some(r) = self.root() {
            return Cow::Owned(
                r.file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| r.to_string_lossy().to_string()),
            );
        }
        let n = self.doc().file_name();
        if n.is_empty() {
            Cow::Borrowed("Untitled")
        } else {
            Cow::Owned(n)
        }
    }

    /// Project name, what language it is and which toolchain is
    /// installed for it.
    /// What a program being debugged prints is taken as it comes, into the
    /// console's own limit, rather than kept until the tab is in front
    /// (BUG-0220).
    fn background(&mut self, cx: &mut ToolContext) {
        self.debug.poll(cx.services);
    }

    fn header(&self) -> Option<hs_core::tool::ToolHeader> {
        if self.is_home {
            return None;
        }
        let name = if self.proj_name.is_empty() {
            self.title().to_string()
        } else {
            self.proj_name.clone()
        };
        let language = langver::display_name(&self.proj_lang);
        // "Rust 1.89.0", or nothing at all while the probe is still out
        // or when the toolchain is not installed - an empty fact is left
        // out of the band rather than shown as "unknown".
        let version = match langver::cached(&self.proj_lang) {
            Some(v) if !language.is_empty() => format!("{language} {v}"),
            _ => String::new(),
        };
        // A tab with no language wears the activity's glyph, so the band
        // does too rather than `language_icon`'s folder fallback.
        let head = if self.proj_lang.is_empty() {
            hs_core::tool::ToolHeader::new(DESCRIPTOR.icon, name)
        } else {
            hs_ui::icons::language_conn_icon(&self.proj_lang).header(name)
        };
        // A repository of several projects names each one's language.
        let mut languages = vec![language];
        for id in &self.sub_langs {
            let name = hs_core::projects::language_name(id);
            if !languages.contains(&name) {
                languages.push(name);
            }
        }
        languages.retain(|n| !n.is_empty());
        Some(
            head.fact("Language", languages.join(", "))
                .fact("Version", version)
                // Where the project actually lives, last in the band
                // (owner's requirement, 2026-10-27). A tab with no root
                // - a loose file, or the workspace tab - leaves it out
                // rather than showing an empty fact.
                .fact(
                    "Path",
                    self.root()
                        .map(|r| r.display().to_string())
                        .unwrap_or_default(),
                ),
        )
    }

    /// The dashboard wears the workspace; a project tab wears its
    /// language.
    fn tab_icon(&self) -> Option<&'static str> {
        if self.is_home {
            return Some(hs_ui::icons::WORKSPACE);
        }
        if self.proj_lang.is_empty() {
            return None;
        }
        Some(hs_ui::icons::language_icon(&self.proj_lang))
    }

    /// The language's logo on a project tab (CR-0036).
    fn tab_icon_uri(&self) -> Option<String> {
        if self.is_home || self.proj_lang.is_empty() {
            return None;
        }
        hs_ui::icons::language_conn_icon(&self.proj_lang).uri()
    }

    /// The language's colour for the glyph where it has no logo, as the
    /// header band draws it.
    fn tab_icon_colour(&self) -> Option<egui::Color32> {
        if self.is_home || self.proj_lang.is_empty() {
            return None;
        }
        hs_ui::icons::language_conn_icon(&self.proj_lang).brand()
    }

    /// The dashboard is the workspace's front page, so it wears the
    /// workspace's logo when one is set, as the API Client's does
    /// (owner's report, CR-0043).
    fn tab_wears_workspace_logo(&self) -> bool {
        self.is_home
    }

    /// The dashboard has no file to save, no folder to close and no
    /// terminal to open, so the strip of editor verbs above it acted on
    /// nothing. The shell leaves the bar out entirely rather than
    /// reserving an empty one.
    /// The file tabs are in sight: not on the dashboard, and not while
    /// Source Control has the pane.
    fn inner_tabs(&self) -> bool {
        !self.is_home && !self.git.has_main()
    }

    fn draws_toolbar(&self) -> bool {
        !self.is_home
    }

    /// All three, or the activity opens a working tab with nothing in it
    /// and draws its "this has been deleted" empty state (CLAUDE.md).
    fn wants_home_tab(&self) -> bool {
        true
    }

    fn home_is_dashboard(&self) -> bool {
        true
    }

    fn wants_dashboard_home(&self) -> bool {
        true
    }

    fn set_home_tab(&mut self, home: bool, services: &Services) {
        self.is_home = home;
        // The workspace's name is read *here*, not in `ui`: a tab nobody
        // has drawn never runs `ui`, so the dashboard tab would sit in
        // the strip with no label until the first time it was opened
        // (CLAUDE.md - this is why the trait hands `set_home_tab` the
        // services at all).
        self.ws_name = services.workspace.read().meta.name.clone();
    }

    fn dirty(&self) -> bool {
        self.projects
            .iter()
            .any(|p| p.docs.iter().any(|d| d.buf.dirty()))
            || self.git.dirty()
    }

    fn project_roots(&self) -> Vec<PathBuf> {
        // The dashboard holds no project, so it is never "a tab under
        // this root" when one is removed from the list.
        if self.is_home {
            return Vec::new();
        }
        self.projects
            .iter()
            .filter_map(|p| p.root.clone())
            .collect()
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        let s = cx.services;
        let theme = Theme::from_settings(&s.settings.read().appearance);
        self.tab_id = cx.tab_id;
        // The column holding the file tree and Source Control: a toggle
        // rather than a fixture, because an editor on a narrow screen
        // wants all the width it can get.
        if hs_ui::toolbar::toggle(
            ui,
            &theme,
            &mut self.show_column,
            ph::SIDEBAR_SIMPLE,
            &s.t("editor-column"),
        )
        .tip(s.t("editor-column-tip"))
        .clicked()
        {
            // nothing more: the flag is the state.
        }
        // The other show/hide toggles follow it, before any action
        // (CR-0073).
        let mut open = self.terminal.open;
        if hs_ui::toolbar::toggle(
            ui,
            &theme,
            &mut open,
            ph::TERMINAL_WINDOW,
            &s.t("editor-terminal"),
        )
        .tip(s.t("editor-terminal-tip"))
        .clicked()
        {
            let cwd = self.terminal_cwd();
            self.terminal.toggle(s, cwd.as_deref());
        }
        if self.doc().view.language.is_markdown {
            let d = self.doc_mut();
            hs_ui::toolbar::toggle(ui, &theme, &mut d.preview, ph::EYE, &s.t("editor-preview"));
        }
        ui.separator();
        let read_only = self.doc().view.read_only;
        if ui
            .add_enabled(!read_only, |ui: &mut egui::Ui| {
                hs_ui::toolbar::btn(ui, &theme, ph::FLOPPY_DISK, &s.t("editor-save"))
            })
            .clicked()
        {
            self.save_by_hand(cx);
        }
        if hs_ui::toolbar::btn(ui, &theme, ph::FLOPPY_DISK_BACK, &s.t("editor-save-as")).clicked() {
            self.save_as();
        }
        ui.separator();
        if hs_ui::toolbar::btn(ui, &theme, ph::MAGNIFYING_GLASS, &s.t("editor-find")).clicked() {
            let d = self.doc_mut();
            let sel = hs_editor::view::selected_text(&d.buf, &d.cursors);
            d.view.open_find(false, Some(sel));
        }
        if hs_ui::toolbar::btn(ui, &theme, ph::SWAP, &s.t("editor-replace")).clicked() {
            let d = self.doc_mut();
            let sel = hs_editor::view::selected_text(&d.buf, &d.cursors);
            d.view.open_find(true, Some(sel));
        }
        if hs_ui::toolbar::btn(ui, &theme, ph::LIST_NUMBERS, &s.t("editor-goto")).clicked() {
            let d = self.doc_mut();
            d.view.goto_open = true;
            d.view.goto_text.clear();
        }
        // Run, Debug, Stop and Build are on the second row, beside the
        // configuration they act on (FEAT-0186).
        hs_ui::toolbar::row_break(ui, &theme);
        // The first row stops short of the AI Assistant's corner; this
        // one starts under it and has the toolbar's whole width.
        let right = hs_ui::toolbar::outer_rect(ui)
            .map(|o| o.right())
            .unwrap_or(ui.max_rect().right());
        let size = egui::vec2(
            (right - ui.max_rect().left()).max(1.0),
            ui.spacing().interact_size.y,
        );
        ui.allocate_ui_with_layout(
            size,
            egui::Layout::left_to_right(egui::Align::Center).with_main_wrap(true),
            |ui| self.run_bar(ui, cx),
        );
        hs_ui::toolbar::hard_right(ui, |ui| {
            // The assistant is the same control in every tool, so it sits in
            // the same place: hard right of the toolbar.
            let mut ai_open = self.ai.open;
            if hs_ui::toolbar::toggle(ui, &theme, &mut ai_open, ph::SPARKLE, &s.t("ai-assistant"))
                .tip(s.t("ai-toggle-tip"))
                .clicked()
            {
                self.ai.toggle();
            }
        });
    }

    /// The activity sidebar: every project saved in this workspace, in
    /// the order Settings -> Editor puts them in.
    ///
    /// Clicking one opens it, or focuses the tab it already has - a
    /// project is worth exactly one tab (owner's requirement,
    /// 2026-10-26), which the editor's `uri_affinity` already arranges
    /// by claiming any request for a folder it has open.
    fn sidebar(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) -> bool {
        let s = cx.services;
        let (theme, _) = Self::theme(s);
        if hs_ui::form::sidebar_head(
            ui,
            &theme,
            &s.t("editor-projects"),
            &[hs_ui::form::SideAction {
                icon: ph::FOLDER_PLUS,
                label: &s.t("editor-add-project"),
                tip: "",
            }],
        )
        .is_some()
        {
            // One place manages a project, as one place manages a
            // connection: the sidebar's + takes the user to the form in
            // Settings with the folder chooser already open (owner's
            // requirement, 2026-10-27).
            cx.actions.push(hs_core::tool::Action::RunCommand {
                id: "settings:project:new:pick".into(),
            });
        }
        // (id, name, path, icon, is open here) - read once, because the
        // store is behind a lock and this runs every frame.
        let open_root = self.root().map(hs_core::projects::normalise);
        let rows: Vec<(String, String, String, hs_ui::icons::ConnIcon, bool)> = s
            .projects
            .read()
            .all()
            .iter()
            .map(|p| {
                let mine =
                    open_root.as_deref() == Some(hs_core::projects::normalise(&p.root).as_str());
                (
                    p.id.clone(),
                    p.label(),
                    p.root.display().to_string(),
                    hs_ui::icons::language_conn_icon(&p.language),
                    mine,
                )
            })
            .collect();
        if rows.is_empty() {
            hs_ui::form::note(ui, &theme, ph::LIGHTBULB, &s.t("editor-no-projects"));
            return true;
        }
        let mut reorder = hs_ui::reorder::Reorder::new("editor-project-list");
        let mut open: Option<String> = None;
        let mut edit: Option<String> = None;
        let mut remove: Option<String> = None;
        egui::ScrollArea::vertical()
            .id_salt(self.id.with("projects"))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (i, (id, name, path, icon, mine)) in rows.iter().enumerate() {
                    reorder.row(ui, i, |ui| {
                        let row =
                            hs_ui::form::conn_list_row(ui, &theme, *mine, *icon, name, Some(path));
                        if row.clicked() {
                            open = Some(id.clone());
                        }
                        row.context_menu(|ui| {
                            if ui
                                .button(format!(
                                    "{} {}",
                                    hs_ui::icons::EDIT,
                                    s.t("editor-project-edit")
                                ))
                                .clicked()
                            {
                                edit = Some(id.clone());
                                ui.close();
                            }
                            ui.separator();
                            if ui
                                .button(format!(
                                    "{} {}",
                                    hs_ui::icons::TRASH,
                                    s.t("settings-project-remove")
                                ))
                                .clicked()
                            {
                                remove = Some(id.clone());
                                ui.close();
                            }
                        });
                    });
                    ui.add_space(2.0);
                }
            });
        if let Some((from, to)) = reorder.finish(ui, theme.accent)
            && let Err(e) = s.projects.write().reorder(from, to)
        {
            cx.toast(ToastLevel::Error, e.to_string());
        }
        if let Some(id) = open {
            let root = s.projects.read().by_id(&id).map(|p| p.root.clone());
            if let Some(root) = root {
                // `open` rather than `open_new_tab`: the shell matches the
                // folder against what every editor tab has open, so a
                // project that is already open is focused instead of
                // opened twice.
                cx.open(
                    "editor",
                    Some(OpenRequest::File {
                        uri: root.to_string_lossy().to_string(),
                        line: None,
                    }),
                );
            }
        }
        if let Some(id) = edit {
            cx.actions.push(hs_core::tool::Action::RunCommand {
                id: format!("settings:project:{id}"),
            });
        }
        if let Some(id) = remove {
            cx.actions.push(hs_core::tool::Action::RunCommand {
                id: format!("project:remove:{id}"),
            });
        }
        true
    }

    fn ui(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        let material = cx
            .services
            .settings
            .read()
            .appearance
            .material_icons("editor");
        if material != self.material {
            // The tree bakes an icon into every node as it loads, so a
            // switch in Settings has to re-resolve the ones already
            // built; without this the change only showed on folders
            // expanded afterwards (FEAT-0084).
            self.material = material;
            retheme_nodes(&mut self.nodes, material);
        }
        let zipped = self.zip_result.as_ref().and_then(|slot| slot.lock().take());
        if let Some(result) = zipped {
            self.zip_result = None;
            match result {
                Ok((path, n)) => cx.toast(
                    ToastLevel::Success,
                    cx.services.i18n.t_args(
                        "editor-download-zipped",
                        &[
                            ("count", &n.to_string()),
                            ("path", &path.display().to_string()),
                        ],
                    ),
                ),
                Err(e) => cx.toast(ToastLevel::Error, e),
            }
        }
        let s = cx.services;
        self.tab_id = cx.tab_id;
        let had_split = !self.split_off.is_empty();
        for ps in std::mem::take(&mut self.split_off) {
            let file = |p: &Path| {
                Some(OpenRequest::File {
                    uri: p.to_string_lossy().to_string(),
                    line: None,
                })
            };
            if let Some(r) = &ps.root {
                cx.open_new_tab("editor", file(r));
            }
            for f in &ps.files {
                cx.open("editor", file(&f.path));
            }
        }
        if had_split {
            // Opening those tabs focused them; this one was the active tab.
            cx.actions
                .push(hs_core::tool::Action::FocusTab { tab_id: cx.tab_id });
        }
        self.poll_watch(s);
        self.poll_files(cx);
        self.poll_formatting(ui.ctx(), cx);
        self.git.poll(s, ui.ctx());
        self.prompt_modal(ui, cx);
        self.delete_dialog(ui, cx);
        self.close_dialog(ui, s);
        self.unsaved_before_running(ui, cx);
        self.configs_dialog(ui, cx);
        self.debug_configs_dialog(ui, cx);
        {
            let (theme, _) = Self::theme(s);
            self.git.run_queued(ui, s, &theme);
        }
        for (level, text) in self.git.take_toasts() {
            cx.toast(level, text);
        }
        self.ensure_doc(s);
        self.lsp.poll(s);
        self.lsp_sync_docs();
        self.lsp_apply_actions(cx);
        self.poll_closed_edits(cx);
        self.debug.poll(s);
        self.debug_apply_actions(cx);
        self.sync_project(s);
        self.poll_modules(s);
        self.poll_expand(cx);
        self.track_recent();
        self.popups(ui, cx);
        // Asks the toolchain once per language, on the blocking pool;
        // every later frame reads the cached answer.
        langver::ensure(&s.runtime, &self.proj_lang);
        let (theme, ed_theme) = Self::theme(s);
        // The home tab is the dashboard, full stop. Letting a file or a
        // folder in it turn it back into an editor is what made the
        // Editor read as having no dashboard at all: open one file and
        // it was gone for the life of the workspace, with no way back
        // (owner's report, 2026-10-27). The file is not lost - with no
        // uri and no affinity below, the shell opens it in a tab beside
        // this one, which is what every other activity does.
        if self.is_home {
            self.dashboard(ui, cx);
            return;
        }
        // The work pane is two columns: the folder on the left, the
        // editor on the right. The left panel is declared first so the
        // tab strip, the path row and the editor lay out in what is
        // left - the toolbar above them spans both, because the shell
        // draws it outside this pane (owner's requirement, 2026-10-26).
        // Left of it, the stripe that picks the column's view and stays
        // when the column is collapsed (FEAT-0180).
        let min = 200.0_f32;
        // A maximized file tab has the window: the stripe, the column,
        // the path row and the panels at the foot and the side are left
        // out (FEAT-0198).
        let maximized = hs_ui::tabs::alone(ui.ctx());
        if self.show_column && !maximized {
            egui::Panel::left(self.id.with("stripe"))
                .exact_size(hs_ui::stripe::WIDTH)
                .resizable(false)
                .frame(egui::Frame::side_top_panel(ui.style()).inner_margin(0))
                .show(ui, |ui| self.stripe(ui, s, &theme));
        }
        let column = egui::Panel::left(self.id.with("workspace-column"))
            .default_size(260.0_f32.max(min))
            .size_range(min..=(ui.available_width() * 0.5).max(min))
            .resizable(true);
        let mut column_actions = Vec::new();
        if self.show_column && !self.tw.closed && !maximized {
            column.show(ui, |ui| {
                let mut inner = ToolContext {
                    services: cx.services,
                    tab_id: cx.tab_id,
                    env_id: cx.env_id,
                    actions: &mut column_actions,
                    is_home: cx.is_home,
                };
                self.workspace_column(ui, &mut inner);
            });
        }
        cx.actions.append(&mut column_actions);
        if self.file_tabs(ui, s, &theme) {
            cx.actions.push(hs_core::tool::Action::RunCommand {
                id: hs_ui::tabs::MAXIMIZE_COMMAND.into(),
            });
        }
        if self.git.has_main() {
            let size = self.doc().view.font_size;
            let actions = self.git.main_ui(ui, cx, &theme, size);
            self.apply_git(actions, ui, cx);
            return;
        }
        {
            let pa = self.active;
            let p = &mut self.projects[pa];
            let d = &mut p.docs[p.active];
            if let Some(m) =
                self.git
                    .update_marks(&mut d.git, d.path.as_deref(), &d.buf, s, ui.ctx())
            {
                d.view.line_marks = m;
            }
        }
        if !maximized {
            self.path_row(ui, s, &theme);
        }
        self.doc_mut().disk_banner(ui, s);
        let lsp_badge = {
            let pa = self.active;
            let p = &self.projects[pa];
            let d = &p.docs[p.active];
            self.lsp.status(s, d.path.as_deref(), d.view.language.name)
        };
        let counts = self.lsp.counts();
        let mut status = StatusRow::default();
        if !maximized {
            egui::Panel::bottom(self.id.with("status"))
                .exact_size(22.0 + hs_ui::form::PANE_GAP)
                .resizable(false)
                .show(ui, |ui| {
                    // Air between the code and the status bar (CR-0040).
                    ui.add_space(hs_ui::form::PANE_GAP);
                    status = self.doc_mut().status_row(ui, s, lsp_badge.as_ref(), counts);
                });
        }
        let encoding_error = status.encoding_error.take();
        if status.problems_clicked {
            self.lsp.toggle_problems();
        }
        if status.install_clicked
            && let Some(install) = lsp_badge.as_ref().and_then(|b| b.install.clone())
        {
            self.install_language_server(&install, ui, cx);
        }
        if let Some(error) = encoding_error {
            cx.toast(ToastLevel::Error, error);
        }
        if self.terminal.open && !maximized {
            let root = self.projects[self.active].root.clone();
            let mut out = terminal::PanelOut::default();
            egui::Panel::bottom(self.id.with("terminal"))
                .default_size(220.0)
                .size_range(80.0..=bottom_panel_max(ui))
                .resizable(true)
                .show(ui, |ui| {
                    out = self.terminal.panel_ui(ui, s, &theme, root.as_deref());
                });
            if let Some(link) = out.link {
                self.open_terminal_link(link, ui.ctx(), cx);
            }
            // A web application that has just said where it listens opens
            // in the Browser, as a page of its own.
            // Owner's requirement, 2026-10-17.
            if let Some(url) = out.url {
                cx.toast(
                    ToastLevel::Info,
                    s.i18n.t_args("editor-run-serving", &[("url", &url)]),
                );
                cx.open("browser", Some(OpenRequest::Url { url }));
            }
        }
        if self.debug.panel_open && !maximized {
            let root = self.projects[self.active].root.clone();
            egui::Panel::bottom(self.id.with("debug"))
                .default_size(200.0)
                .size_range(80.0..=bottom_panel_max(ui))
                .resizable(true)
                .show(ui, |ui| self.debug.panel_ui(ui, s, &theme, root.as_deref()));
        }
        self.tests.poll();
        if self.tests.open && !maximized {
            let mut failed = None;
            egui::Panel::bottom(self.id.with("tests"))
                .default_size(240.0)
                .size_range(80.0..=bottom_panel_max(ui))
                .resizable(true)
                .show(ui, |ui| failed = self.tests.panel_ui(ui, s, &theme));
            if let Some((path, line)) = failed {
                self.record_jump();
                self.open_path(path, Some(line), cx);
            }
            if self.tests.waiting.is_some() && self.confirm_unsaved.is_none() {
                let again = self.tests.waiting.take();
                self.want_tests(again, cx);
            }
        }
        if self.lsp.panel_open && !maximized {
            let root = self.projects[self.active].root.clone();
            egui::Panel::bottom(self.id.with("problems"))
                .default_size(170.0)
                .size_range(80.0..=bottom_panel_max(ui))
                .resizable(true)
                .show(ui, |ui| self.lsp.panel_ui(ui, s, &theme, root.as_deref()));
        }
        if self.ai.open && !maximized {
            let file_label = self.ai_file_label();
            let pa = self.active;
            let p = &mut self.projects[pa];
            let d = &mut p.docs[p.active];
            let mut ed = ai_panel::EditorCtx {
                read_only: d.view.read_only,
                file_label,
                language: d.view.language.name,
                buf: &mut d.buf,
                cursors: &mut d.cursors,
            };
            let ai = &mut self.ai;
            egui::Panel::right(self.id.with("ai"))
                .default_size(380.0)
                .size_range(260.0..=(ui.available_width() - 200.0).max(260.0))
                .resizable(true)
                .show(ui, |ui| ai.ui(ui, s, &theme, &mut ed));
        }
        let (pa, pd) = (self.active, self.projects[self.active].active);
        let d = &mut self.projects[pa].docs[pd];
        if d.loading.is_some() && d.buf.len_chars() == 0 {
            // A large file being read: nothing to show yet but that.
            let name = d.file_name();
            hs_ui::form::pane(ui, |ui| {
                hs_ui::form::centred_row(ui, |ui| {
                    ui.spinner();
                    ui.label(s.i18n.t_args("editor-loading", &[("name", &name)]));
                });
            });
            return;
        }
        if d.preview && d.view.language.is_markdown {
            let w = ui.available_width() / 2.0;
            egui::Panel::right(d.view.id.with("preview"))
                .default_size(w)
                .size_range(160.0..=(ui.available_width() - 160.0).max(160.0))
                .resizable(true)
                .show(ui, |ui| d.preview_ui(ui, ed_theme.dark, &theme));
        }
        match d.path.clone() {
            Some(path) => {
                d.view.squiggles = self.lsp.squiggles(&path, &d.buf);
                let (bps, exec) = self.debug.marks(&path);
                d.view.breakpoints = bps;
                d.view.exec_line = exec;
                d.view.impl_slot = self.lsp.can_mark_implementations(&path);
                d.view.impl_marks = self.lsp.impl_marks(&path, &d.buf);
                let has_tests = matches!(d.view.language.syntax_token, "rs" | "java");
                d.view.run_slot = has_tests;
                if has_tests {
                    let found = d.view.tests(&d.buf);
                    d.view.run_marks = self.tests.marks(&path, &found);
                }
                if d.view.run_mark_tip.is_empty() {
                    d.view.run_mark_tip = s.t("editor-tests-mark-tip");
                }
                if d.view.impl_mark_tip.is_empty() {
                    d.view.impl_mark_tip = s.t("editor-implementations-arrow-tip");
                }
            }
            None => {
                d.view.squiggles.clear();
                d.view.breakpoints.clear();
                d.view.exec_line = None;
                d.view.impl_slot = false;
                d.view.impl_marks.clear();
                d.view.run_slot = false;
                d.view.run_marks.clear();
            }
        }
        d.view.link_hover = d.path.as_deref().is_some_and(|p| self.lsp.can_follow(p));
        let r = d.view.show(ui, &mut d.buf, &mut d.cursors, &ed_theme);
        let path = d.path.clone();
        let mut to_run = None;
        if let Some(line) = r.gutter_clicked
            && let Some(p) = &path
        {
            self.debug.toggle_breakpoint(p, line as u32 + 1);
        }
        if let Some(line) = r.run_mark_clicked
            && let Some(p) = &path
        {
            let found = d.view.tests(&d.buf);
            let mark = found.iter().find(|m| m.line == line).cloned();
            to_run = mark.map(|m| testview::Wanted::Mark(p.clone(), m));
        }
        if let Some(line) = r.impl_mark_clicked
            && let Some(p) = &path
        {
            self.lsp.implementations_of_line(p, line);
        }
        self.lsp.after_show(
            ui,
            s,
            &theme,
            path.as_deref(),
            &mut d.buf,
            &mut d.cursors,
            &mut d.view,
            &r,
        );
        self.lsp_apply_actions(cx);
        self.poll_closed_edits(cx);
        if to_run.is_some() {
            self.want_tests(to_run, cx);
        }
        if r.save_requested {
            self.save_by_hand(cx);
        }
    }

    fn speakable(&self) -> Vec<hs_core::tool::Speakable> {
        let mut out = Vec::new();
        let d = self.doc();
        let sel = hs_editor::view::selected_text(&d.buf, &d.cursors);
        if !sel.trim().is_empty() {
            out.push(hs_core::tool::Speakable::new("Selection", sel));
        }
        let text = d.buf.text();
        if !text.trim().is_empty() {
            out.push(hs_core::tool::Speakable::new(
                format!("File: {}", d.file_name()),
                text,
            ));
        }
        if let Some(a) = self.ai.last_answer() {
            out.push(hs_core::tool::Speakable::new("Assistant's last answer", a));
        }
        out
    }

    fn printable(&self) -> Option<hs_core::tool::Printable> {
        let d = self.doc();
        let text = d.buf.text();
        let title = d.file_name();
        let subtitle = d
            .path
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        let html = if d.preview && d.view.language.is_markdown {
            hs_editor::markdown::to_html(&text)
        } else {
            hs_editor::highlight::to_html(&text, &d.view.language, false)
        };
        Some(hs_core::tool::Printable {
            title,
            subtitle,
            html,
        })
    }

    fn commands(&self) -> Vec<CommandDescriptor> {
        let c = |id: &str, title: &str, sc: Option<&str>| CommandDescriptor {
            id: id.into(),
            title: title.into(),
            shortcut_action: sc.map(str::to_string),
        };
        let mut commands = vec![
            c("file.open", "Editor: Open File", Some("file.open")),
            c("file.open_folder", "Editor: Open Folder as Project", None),
            c("file.new", "Editor: New File", Some("file.new")),
            c("file.save", "Editor: Save", Some("file.save")),
            c("file.save_as", "Editor: Save As", Some("file.save_as")),
            c(
                "editor.close_file",
                "Editor: Close File",
                Some("editor.close_file"),
            ),
            c(
                "editor.next_file",
                "Editor: Next Open File",
                Some("editor.next_file"),
            ),
            c(
                "editor.prev_file",
                "Editor: Previous Open File",
                Some("editor.prev_file"),
            ),
            c("editor.close_project", "Editor: Close Project", None),
            c("editor.reload", "Editor: Reload From Disk", None),
            c("editor.find", "Editor: Find", None),
            c("editor.replace", "Editor: Replace", None),
            c("editor.goto", "Editor: Go to Line", None),
            c("editor.fold", "Editor: Fold", Some("editor.fold")),
            c("editor.unfold", "Editor: Unfold", Some("editor.unfold")),
            c(
                "editor.fold_all",
                "Editor: Fold All",
                Some("editor.fold_all"),
            ),
            c(
                "editor.unfold_all",
                "Editor: Unfold All",
                Some("editor.unfold_all"),
            ),
            c(
                "editor.minimap",
                "Editor: Show or Hide Minimap",
                Some("editor.minimap"),
            ),
            c(
                "editor.preview",
                "Editor: Toggle Markdown Preview",
                Some("editor.preview"),
            ),
            c("editor.terminal_here", "Editor: Open Terminal Here", None),
            c("editor.run", "Editor: Run File or Project", Some("run.alt")),
            c(
                "editor.complete",
                "Editor: Show Completions",
                Some("editor.complete"),
            ),
            c("editor.hover", "Editor: Show Hover", Some("editor.hover")),
            c(
                "editor.definition",
                "Editor: Go to Definition",
                Some("editor.definition"),
            ),
            c(
                "editor.references",
                "Editor: Find References",
                Some("editor.references"),
            ),
            c(
                "editor.usages_popup",
                "Editor: Show Usages",
                Some("editor.usages_popup"),
            ),
            c(
                "editor.implementation",
                "Editor: Go to Implementation",
                Some("editor.implementation"),
            ),
            c(
                "editor.type_definition",
                "Editor: Go to Type Declaration",
                Some("editor.type_definition"),
            ),
            c("editor.back", "Editor: Navigate Back", Some("editor.back")),
            c(
                "editor.forward",
                "Editor: Navigate Forward",
                Some("editor.forward"),
            ),
            c(
                "editor.recent_files",
                "Editor: Recent Files",
                Some("editor.recent_files"),
            ),
            c(
                "editor.file_structure",
                "Editor: File Structure",
                Some("editor.file_structure"),
            ),
            c(
                "editor.tool.project",
                "Editor: Project Tool Window",
                Some("editor.tool.project"),
            ),
            c(
                "editor.tree.expand_all",
                "Editor: Expand All Folders in the Project Tree",
                Some("editor.tree.expand_all"),
            ),
            c(
                "editor.tree.collapse_all",
                "Editor: Collapse All Folders in the Project Tree",
                Some("editor.tree.collapse_all"),
            ),
            c(
                "editor.tool.commit",
                "Editor: Commit Tool Window",
                Some("editor.tool.commit"),
            ),
            c(
                "editor.tool.structure",
                "Editor: Structure Tool Window",
                Some("editor.tool.structure"),
            ),
            c(
                "editor.tool.build",
                "Editor: Maven or Gradle Tool Window",
                Some("editor.tool.build"),
            ),
            c(
                "editor.hide_tool_window",
                "Editor: Hide the Side Tool Window",
                Some("editor.hide_tool_window"),
            ),
            c(
                "editor.rename_symbol",
                "Editor: Rename Symbol",
                Some("editor.rename_symbol"),
            ),
            c(
                "editor.format",
                "Editor: Format Document",
                Some("editor.format"),
            ),
            c(
                "editor.problems",
                "Editor: Toggle Problems",
                Some("editor.problems"),
            ),
            c(
                "debug.start",
                "Debug: Start or Continue",
                Some("debug.start"),
            ),
            c("debug.stop", "Debug: Stop", Some("debug.stop")),
            c(
                "debug.step_over",
                "Debug: Step Over",
                Some("debug.step_over"),
            ),
            c(
                "debug.step_into",
                "Debug: Step Into",
                Some("debug.step_into"),
            ),
            c("debug.step_out", "Debug: Step Out", Some("debug.step_out")),
            c(
                "debug.toggle_breakpoint",
                "Debug: Toggle Breakpoint",
                Some("debug.toggle_breakpoint"),
            ),
            c(
                "debug.panel",
                "Debug: Toggle Debug Panel",
                Some("debug.panel"),
            ),
            c(
                "editor.terminal",
                "Editor: Toggle Terminal",
                Some("editor.terminal"),
            ),
            c(
                "editor.build",
                "Editor: Build the Project",
                Some("editor.build"),
            ),
            c(
                "editor.stop",
                "Editor: Stop the Running Program",
                Some("editor.stop"),
            ),
            c(
                "editor.configs",
                "Editor: Edit Run Configurations",
                Some("editor.configs"),
            ),
            c(
                "editor.debug_configs",
                "Editor: Edit Debug Configurations",
                Some("editor.debug_configs"),
            ),
            c("editor.ai", "AI: Toggle Assistant", Some("editor.ai")),
            c(
                "git.source_control",
                "Git: Toggle Source Control",
                Some("git.source_control"),
            ),
            c("git.history", "Git: Show History", Some("git.history")),
            c(
                "editor.run_test",
                "Editor: Run Test at Cursor",
                Some("editor.run_test"),
            ),
            c(
                "editor.run_file_tests",
                "Editor: Run Tests in File",
                Some("editor.run_file_tests"),
            ),
            c(
                "editor.rerun_tests",
                "Editor: Run Last Tests Again",
                Some("editor.rerun_tests"),
            ),
            c("editor.tests", "Editor: Tests Panel", Some("editor.tests")),
            c(
                "editor.local_history",
                "Editor: Local History",
                Some("editor.local_history"),
            ),
            c("git.refresh", "Git: Refresh Status", None),
            c("editor.ai_explain", "AI: Explain Selection or File", None),
            c("editor.ai_review", "AI: Review Selection or File", None),
            c("editor.ai_improve", "AI: Improve Selection or File", None),
        ];
        if self.git.is_merging() {
            let merge = hs_editor::merge::COMMANDS.map(|(id, title)| c(id, title, Some(id)));
            commands.extend(merge);
        }
        commands
    }

    fn run_command(&mut self, id: &str, cx: &mut ToolContext) -> bool {
        if let Some(merging) = self.git.merging()
            && merging.command(id, cx.services)
        {
            return true;
        }
        let s = cx.services;
        match id {
            "file.open" => self.open_file_dialog(),
            "file.open_folder" => self.open_folder_dialog(),
            "file.new" => self.new_file(s),
            "file.save" => self.save_by_hand(cx),
            "file.save_as" => {
                self.save_as();
            }
            "editor.close_file" => {
                let t = CloseTarget::File(self.active, self.projects[self.active].active);
                self.request_close(t, s);
            }
            "editor.next_file" => self.cycle(true),
            "editor.prev_file" => self.cycle(false),
            "editor.close_project" => self.request_close(CloseTarget::Project(self.active), s),
            "editor.reload" => self.doc_mut().reload(s),
            "editor.find" | "editor.replace" => {
                let d = self.doc_mut();
                let sel = hs_editor::view::selected_text(&d.buf, &d.cursors);
                d.view.open_find(id == "editor.replace", Some(sel));
            }
            "editor.goto" => {
                let d = self.doc_mut();
                d.view.goto_open = true;
                d.view.goto_text.clear();
            }
            "editor.fold" => {
                let d = self.doc_mut();
                d.view.fold_at_cursor(&mut d.buf, &mut d.cursors);
            }
            "editor.unfold" => {
                let d = self.doc_mut();
                d.view.unfold_at_cursor(&mut d.buf, &d.cursors);
            }
            "editor.fold_all" => {
                let d = self.doc_mut();
                d.view.fold_all(&mut d.buf, &mut d.cursors);
            }
            "editor.unfold_all" => {
                let d = self.doc_mut();
                d.view.unfold_all(&mut d.buf);
            }
            "editor.minimap" => {
                {
                    let mut st = s.settings.write();
                    st.editor.minimap = !st.editor.minimap;
                }
                if let Err(e) = s.save_settings() {
                    cx.toast(ToastLevel::Error, e.to_string());
                }
            }
            "editor.preview" => {
                let d = self.doc_mut();
                if d.view.language.is_markdown {
                    d.preview = !d.preview;
                }
            }
            "editor.ai" => self.ai.toggle(),
            "editor.complete" => {
                if let Some((path, d)) = Self::lsp_target(&self.projects, self.active) {
                    self.lsp.request_completion(&path, &d.buf, &d.cursors, None);
                }
            }
            "editor.hover" => {
                if let Some((path, d)) = Self::lsp_target(&self.projects, self.active) {
                    self.lsp
                        .request_hover_at_cursor(&path, &d.buf, &d.cursors, &d.view);
                }
            }
            "editor.definition" => {
                if let Some((path, d)) = Self::lsp_target(&self.projects, self.active) {
                    self.lsp
                        .request_definition(&path, &d.buf, d.cursors.primary().head);
                }
            }
            "editor.references" => {
                if let Some((path, d)) = Self::lsp_target(&self.projects, self.active) {
                    self.lsp
                        .request_references(&path, &d.buf, d.cursors.primary().head);
                }
            }
            "editor.usages_popup" => {
                let ok = match Self::lsp_target(&self.projects, self.active) {
                    Some((path, d)) => {
                        self.lsp
                            .request_usages_popup(&path, &d.buf, d.cursors.primary().head)
                    }
                    None => false,
                };
                if !ok {
                    cx.toast(ToastLevel::Info, s.t("editor-navigate-unsupported"));
                }
            }
            "editor.implementation" | "editor.type_definition" => {
                let what = if id == "editor.implementation" {
                    lsp::Target::Implementation
                } else {
                    lsp::Target::TypeDefinition
                };
                let ok = match Self::lsp_target(&self.projects, self.active) {
                    Some((path, d)) => {
                        self.lsp
                            .request_target(what, &path, &d.buf, d.cursors.primary().head)
                    }
                    None => false,
                };
                if !ok {
                    cx.toast(ToastLevel::Info, s.t("editor-navigate-unsupported"));
                }
            }
            "editor.back" => self.navigate(true, cx),
            "editor.forward" => self.navigate(false, cx),
            "editor.recent_files" => self.open_popup(toolwindows::PopupKind::RecentFiles, cx),
            "editor.file_structure" => self.open_popup(toolwindows::PopupKind::FileStructure, cx),
            "editor.tool.project" => self.toggle_side(toolwindows::Side::Project),
            "editor.tree.expand_all" => self.expand_all(s),
            "editor.tree.collapse_all" => self.collapse_all(),
            "editor.tool.commit" => self.toggle_side(toolwindows::Side::Commit),
            "editor.tool.structure" => self.toggle_side(toolwindows::Side::Structure),
            "editor.tool.build" => {
                if self.tw.has_build() {
                    self.toggle_side(toolwindows::Side::Build);
                } else {
                    cx.toast(ToastLevel::Info, s.t("editor-build-none"));
                }
            }
            "editor.hide_tool_window" => self.tw.closed = true,
            "editor.rename_symbol" => {
                let ok = match Self::lsp_target(&self.projects, self.active) {
                    Some((path, d)) => self.lsp.start_rename(&path, &d.buf, &d.cursors),
                    None => false,
                };
                if !ok {
                    cx.toast(ToastLevel::Info, s.t("editor-rename-none"));
                }
            }
            "editor.format" => self.format_document(false, cx),
            "editor.problems" => self.lsp.toggle_problems(),
            "debug.start" => self.debug_start(cx),
            "debug.stop" => self.debug.stop(),
            "debug.step_over" => self.debug.step_over(),
            "debug.step_into" => self.debug.step_into(),
            "debug.step_out" => self.debug.step_out(),
            "debug.toggle_breakpoint" => {
                let d = self.doc();
                if let Some(path) = d.path.clone() {
                    let line = d.buf.char_to_line_col(d.cursors.primary().head).0 as u32 + 1;
                    self.debug.toggle_breakpoint(&path, line);
                }
            }
            "debug.panel" => self.debug.panel_open = !self.debug.panel_open,
            "editor.terminal" => {
                let cwd = self.terminal_cwd();
                self.terminal.toggle(s, cwd.as_deref());
            }
            "editor.build" => self.build_now(cx),
            "editor.stop" => self.stop_run(),
            "editor.configs" => self.edit_configs(cx),
            "editor.debug_configs" => self.edit_debug_configs(cx),
            "git.source_control" => self.toggle_side(toolwindows::Side::Commit),
            "git.history" => {
                let path = self
                    .doc()
                    .path
                    .clone()
                    .or_else(|| self.projects[self.active].root.clone());
                if !self.git.open_history_for(path.as_deref(), s) {
                    cx.toast(ToastLevel::Info, s.t("git-no-repo-toast"));
                }
            }
            "git.refresh" => self.git.refresh_all(),
            "editor.local_history" => self.local_history(cx),
            "editor.run_test" | "editor.run_file_tests" | "editor.rerun_tests" => {
                self.test_command(id, cx);
            }
            "editor.tests" => self.tests.open = !self.tests.open,
            "editor.ai_explain" | "editor.ai_review" | "editor.ai_improve" => {
                let prompt = match id {
                    "editor.ai_explain" => "ai-explain",
                    "editor.ai_review" => "ai-review",
                    _ => "ai-improve",
                };
                let file_label = self.ai_file_label();
                let pa = self.active;
                let p = &mut self.projects[pa];
                let d = &mut p.docs[p.active];
                let mut ed = ai_panel::EditorCtx {
                    read_only: d.view.read_only,
                    file_label,
                    language: d.view.language.name,
                    buf: &mut d.buf,
                    cursors: &mut d.cursors,
                };
                self.ai.quick(s, &mut ed, prompt);
            }
            "editor.run" | "run.alt" => self.run_current(cx),
            "editor.terminal_here" => {
                let dir = self
                    .doc()
                    .path
                    .as_ref()
                    .and_then(|p| p.parent().map(Path::to_path_buf))
                    .or(self.projects[self.active].root.clone());
                match dir {
                    Some(d) => self.terminal.show_in(s, &d),
                    None => {
                        let cwd = self.terminal_cwd();
                        self.terminal.toggle(s, cwd.as_deref());
                    }
                }
            }
            _ => return false,
        }
        true
    }

    fn current_uri(&self) -> Option<String> {
        if self.is_home {
            return None;
        }
        self.doc()
            .path
            .as_ref()
            .map(|p| p.to_string_lossy().to_string())
    }

    fn uri_affinity(&self, uri: &str) -> Option<u8> {
        // The dashboard answers for nothing: a home tab that claims a
        // file is handed it, and stops being a dashboard.
        if self.is_home {
            return None;
        }
        let raw_path = PathBuf::from(uri.strip_prefix("file://").unwrap_or(uri));
        let path = normalize_path(std::fs::canonicalize(&raw_path).unwrap_or(raw_path.clone()));
        if self.find_doc(&path).is_some() {
            return Some(0);
        }
        match self.root() {
            Some(r) if same_path(&path, r) => Some(0),
            // The project holding the file; of nested projects the
            // innermost (fewest folders between it and the file).
            Some(r) if !path.is_dir() && (path.starts_with(r) || raw_path.starts_with(r)) => {
                let path = if raw_path.starts_with(r) {
                    &raw_path
                } else {
                    &path
                };
                let depth = path.strip_prefix(r).map_or(0, |p| p.components().count());
                Some((1 + depth).min(150) as u8)
            }
            Some(_) => None,
            None if path.is_dir() => self.is_empty_tab().then_some(200),
            // The Other Files tab (or an empty one) takes any other file.
            None if path.is_absolute() => Some(200),
            None => None,
        }
    }

    fn quick_open_items(&self) -> Vec<QuickOpenItem> {
        let roots = self.projects.iter().filter(|p| p.root.is_some()).count();
        let mut out = Vec::new();
        for p in &self.projects {
            let Ok(index) = p.index.lock() else {
                continue;
            };
            let name = p
                .root
                .as_ref()
                .and_then(|r| r.file_name())
                .map(|n| n.to_string_lossy().to_string());
            for f in index.iter() {
                let mut subtitle = f.parent().map(|d| p.relative(d)).unwrap_or_default();
                if roots > 1
                    && let Some(n) = &name
                {
                    subtitle = if subtitle.is_empty() {
                        n.clone()
                    } else {
                        format!("{n}/{subtitle}")
                    };
                }
                out.push(QuickOpenItem {
                    id: f.to_string_lossy().to_string(),
                    title: f
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default(),
                    subtitle,
                });
            }
        }
        out
    }

    fn save_state(&self) -> serde_json::Value {
        let projects: Vec<ProjectState> = self
            .projects
            .iter()
            .map(|p| {
                let mut active = 0;
                let mut files = Vec::new();
                for (di, d) in p.docs.iter().enumerate() {
                    if let Some(path) = &d.path {
                        if di == p.active {
                            active = files.len();
                        }
                        // A document still being read keeps the place
                        // it was restored with, not the empty buffer's.
                        let waiting = d.loading.as_ref();
                        files.push(FileState {
                            path: path.clone(),
                            cursor: waiting
                                .and_then(|l| l.cursor)
                                .unwrap_or_else(|| d.cursors.primary().head),
                            preview: waiting.and_then(|l| l.preview).unwrap_or(d.preview),
                            folded: waiting
                                .map_or_else(|| Folded::of(&d.buf), |l| l.folded.clone()),
                        });
                    }
                }
                ProjectState {
                    root: p.root.clone(),
                    expanded: p
                        .root
                        .as_ref()
                        .map(|r| self.expanded_dirs(r))
                        .unwrap_or_default(),
                    files,
                    active,
                }
            })
            .collect();
        let st = State {
            projects,
            active: self.active,
            source_control: self.git.sidebar,
            side: self.tw.side.id().into(),
            side_closed: self.tw.closed,
            column_hidden: !self.show_column,
            side_by_side: self.git.side_by_side,
            breakpoints: self.debug.saved_breakpoints(),
            ..Default::default()
        };
        serde_json::to_value(&st).unwrap_or_default()
    }

    /// A remote file: the tool it is dragged from opens it here, so a save
    /// goes back to where it came from.
    fn drop_hint(&self, item: &DragItem, services: &Services) -> Option<String> {
        matches!(item, DragItem::Remote { .. }).then(|| services.t("drop-editor-hint"))
    }

    fn open(&mut self, item: OpenRequest, cx: &mut ToolContext) -> bool {
        if self.is_home {
            return false;
        }
        match item {
            OpenRequest::File { uri, line } => {
                let path = PathBuf::from(uri.strip_prefix("file://").unwrap_or(&uri));
                // A picture asked of the editor from outside (the command
                // line, another tool) goes to the graphics tool, as one
                // opened from the tree does (`open_path`); it was shown as
                // bytes in a buffer (BUG-0057).
                if path.is_file() && hs_core::sniff::is_image_path(&path) {
                    cx.open("graphics", Some(OpenRequest::File { uri, line: None }));
                    return true;
                }
                self.take_path(path, line, cx);
                true
            }
            OpenRequest::Text { mime, body } => {
                let hint = match mime.as_str() {
                    m if m.contains("json") => Some("x.json"),
                    m if m.contains("yaml") => Some("x.yaml"),
                    m if m.contains("xml") => Some("x.xml"),
                    m if m.contains("html") => Some("x.html"),
                    m if m.contains("sql") => Some("x.sql"),
                    m if m.contains("markdown") => Some("x.md"),
                    _ => None,
                };
                if !self.doc().is_placeholder() {
                    self.new_file(cx.services);
                }
                self.doc_mut().set_text(&body, hint);
                true
            }
            _ => false,
        }
    }

    fn on_event(&mut self, ev: &Event, cx: &mut ToolContext) {
        if let Event::SettingsChanged = ev {
            let st = cx.services.settings.read();
            self.auto_reload = st.editor.auto_reload;
            self.trim_trailing = st.editor.trim_trailing_whitespace;
            self.final_newline = st.editor.insert_final_newline;
            drop(st);
            self.lsp.reconfigure(cx.services);
            self.debug.read_settings(cx.services);
            for p in &mut self.projects {
                for d in &mut p.docs {
                    d.apply_settings(cx.services);
                }
            }
        }
    }
}

/// Compare project paths after filesystem canonicalization where possible;
/// Windows paths are case-insensitive and may arrive with mixed separators.
fn same_path(a: &Path, b: &Path) -> bool {
    let a = normalize_path(std::fs::canonicalize(a).unwrap_or_else(|_| a.to_path_buf()));
    let b = normalize_path(std::fs::canonicalize(b).unwrap_or_else(|_| b.to_path_buf()));
    let a = a.to_string_lossy().replace('\\', "/");
    let b = b.to_string_lossy().replace('\\', "/");
    if cfg!(windows) {
        a.eq_ignore_ascii_case(&b)
    } else {
        a == b
    }
}

/// A language server's edits to one file that is not open.
struct ClosedEdits {
    path: PathBuf,
    edits: Vec<hs_lsp::types::TextEdit>,
    enc: hs_lsp::text::Encoding,
}

impl ClosedEdits {
    fn write(&self) -> Result<(), String> {
        let failed = |e: String| format!("{}: {e}", self.path.display());
        let old = std::fs::read_to_string(&self.path).map_err(|e| failed(e.to_string()))?;
        let new = hs_lsp::text::apply_edits(&old, &self.edits, self.enc);
        if new == old {
            return Ok(());
        }
        hs_core::storage::write_atomic(&self.path, new.as_bytes())
            .map_err(|e| failed(e.to_string()))
    }
}

fn normalize_path(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(path) = path.to_string_lossy().strip_prefix(r"\\?\") {
            return PathBuf::from(path);
        }
    }
    path
}

fn is_writable(meta: &std::fs::Metadata) -> bool {
    !meta.permissions().readonly()
}

fn human_size(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", UNITS[i])
    }
}

/// Re-resolve every loaded node's icon after the Material switch moved.
/// A node's label is its file or folder name and `leaf` says which, so
/// the tree can be re-iconed in place and keep what is expanded
/// (FEAT-0084).
fn retheme_nodes(nodes: &mut [TreeNode], material: bool) {
    for n in nodes.iter_mut() {
        n.icon = if n.leaf {
            fileicons::file_icon(material, &n.label, hs_ui::icons::ph::FILE)
        } else {
            fileicons::folder_icon(material, &n.label, hs_ui::icons::ph::FOLDER)
        };
        if let Some(kids) = n.children.as_mut() {
            retheme_nodes(kids, material);
        }
    }
}

/// Whether the folder column's header has room for its buttons with their
/// labels as well as the title (CR-0035). Measured, not guessed: the
/// labels are translated text.
fn column_header_buttons_fit(ui: &egui::Ui, title: &str, actions: &[(&str, String)]) -> bool {
    let width = |text: &str, size: f32| {
        ui.fonts_mut(|f| {
            f.layout_no_wrap(
                text.to_string(),
                egui::FontId::proportional(size),
                egui::Color32::WHITE,
            )
            .size()
            .x
        })
    };
    let pad = ui.spacing().button_padding.x * 2.0 + ui.spacing().item_spacing.x;
    let buttons: f32 = actions
        .iter()
        .map(|(icon, label)| width(&format!("{icon} {label}"), 14.0) + pad + 6.0)
        .sum();
    // The title keeps at least a few characters beside them.
    let title_room = width(title, 15.0).min(80.0);
    buttons + title_room <= ui.available_width()
}

/// What Expand All read: each folder with its rows, parents first, and
/// whether it stopped at the cap.
type ExpandRead = (Vec<(String, Vec<TreeNode>)>, bool);

/// The most folders Expand All opens at once.
const EXPAND_CAP: usize = 2000;

/// Folders Expand All leaves closed: what a build or a package manager
/// writes, thousands of folders nobody reads. Each opens by hand as before.
const EXPAND_SKIP: [&str; 9] = [
    "node_modules",
    "target",
    "build",
    "dist",
    "out",
    ".gradle",
    ".venv",
    "venv",
    "__pycache__",
];

/// Every folder under `root` with its rows, level by level so a parent
/// comes before its children, up to `cap` folders. Reads the disk:
/// blocking pool only.
fn expand_walk(root: &Path, material: bool, cap: usize) -> ExpandRead {
    let mut out = Vec::new();
    let mut queue = std::collections::VecDeque::from([root.to_path_buf()]);
    while let Some(dir) = queue.pop_front() {
        if out.len() >= cap {
            return (out, true);
        }
        let children = load_children(&dir, material);
        for c in children.iter().filter(|c| !c.leaf) {
            if !EXPAND_SKIP.contains(&c.label.as_str()) {
                queue.push_back(PathBuf::from(&c.id));
            }
        }
        out.push((dir.to_string_lossy().to_string(), children));
    }
    (out, false)
}

fn load_children(dir: &Path, material: bool) -> Vec<TreeNode> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut dirs = Vec::new();
    let mut files = Vec::new();
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
        let id = e.path().to_string_lossy().to_string();
        if is_dir {
            if name == ".git" {
                continue;
            }
            let icon = fileicons::folder_icon(material, &name, hs_ui::icons::ph::FOLDER);
            let mut n = TreeNode::leaf(id, name.clone(), icon);
            n.leaf = false;
            n.children = None;
            dirs.push(n);
        } else {
            let icon = fileicons::file_icon(material, &name, hs_ui::icons::ph::FILE);
            files.push(TreeNode::leaf(id, name.clone(), icon));
        }
    }
    dirs.sort_by_key(|n| n.label.to_lowercase());
    files.sort_by_key(|n| n.label.to_lowercase());
    dirs.extend(files);
    dirs
}

fn set_children(nodes: &mut [TreeNode], id: &str, children: Vec<TreeNode>) -> bool {
    let mut slot = Some(children);
    set_children_inner(nodes, id, &mut slot)
}

fn set_children_inner(nodes: &mut [TreeNode], id: &str, slot: &mut Option<Vec<TreeNode>>) -> bool {
    for n in nodes.iter_mut() {
        if n.id == id {
            // Keep what was already loaded below each surviving child, so a
            // refresh (or a file saved in the folder) never collapses an
            // expanded subfolder.
            let mut old: std::collections::HashMap<String, Vec<TreeNode>> = n
                .children
                .take()
                .unwrap_or_default()
                .into_iter()
                .filter_map(|c| c.children.map(|ch| (c.id, ch)))
                .collect();
            let mut new = slot.take();
            if let Some(new) = new.as_mut() {
                for c in new.iter_mut() {
                    if !c.leaf
                        && c.children.is_none()
                        && let Some(ch) = old.remove(&c.id)
                    {
                        c.children = Some(ch);
                    }
                }
            }
            n.children = new;
            return true;
        }
        if let Some(c) = n.children.as_mut()
            && set_children_inner(c, id, slot)
        {
            return true;
        }
    }
    false
}

fn node_has_children(nodes: &[TreeNode], id: &str) -> bool {
    for n in nodes {
        if n.id == id {
            return n.children.is_some();
        }
        if let Some(c) = &n.children
            && node_has_children(c, id)
        {
            return true;
        }
    }
    false
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>, cap: usize) {
    if out.len() >= cap {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        if out.len() >= cap {
            return;
        }
        let name = e.file_name().to_string_lossy().to_string();
        let ft = e.file_type();
        if ft.as_ref().map(|t| t.is_dir()).unwrap_or(false) {
            if SKIP_DIRS.contains(&name.as_str()) {
                continue;
            }
            walk(&e.path(), out, cap);
        } else if ft.map(|t| t.is_file()).unwrap_or(false) {
            out.push(e.path());
        }
    }
}

fn reveal(path: &Path) {
    #[cfg(windows)]
    {
        let arg = if path.is_dir() {
            path.to_string_lossy().to_string()
        } else {
            format!("/select,{}", path.display())
        };
        let _ = std::process::Command::new("explorer").arg(arg).spawn();
    }
    #[cfg(not(windows))]
    {
        let target = if path.is_dir() {
            path.to_path_buf()
        } else {
            path.parent().map(Path::to_path_buf).unwrap_or_default()
        };
        let _ = std::process::Command::new("xdg-open").arg(target).spawn();
    }
}

/// Write `dir` (recursively, `.git` skipped) as a deflate ZIP at `target`.
/// Returns the number of files stored.
pub fn zip_dir(dir: &Path, target: &Path) -> Result<usize, String> {
    use std::io::Write;
    let file = std::fs::File::create(target).map_err(|e| format!("{}: {e}", target.display()))?;
    let mut zip = zip::ZipWriter::new(std::io::BufWriter::new(file));
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .unix_permissions(0o644);
    let base = dir
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "folder".into());
    let mut count = 0usize;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let mut entries: Vec<_> = std::fs::read_dir(&d)
            .map_err(|e| format!("{}: {e}", d.display()))?
            .flatten()
            .collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let p = e.path();
            let rel = p.strip_prefix(dir).unwrap_or(&p);
            let name = format!("{base}/{}", rel.to_string_lossy().replace('\\', "/"));
            if p.is_dir() {
                if p.file_name().is_some_and(|n| n == ".git") {
                    continue;
                }
                zip.add_directory(format!("{name}/"), opts)
                    .map_err(|e| e.to_string())?;
                stack.push(p);
            } else if p.is_file() {
                zip.start_file(name, opts).map_err(|e| e.to_string())?;
                let bytes = std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))?;
                zip.write_all(&bytes).map_err(|e| e.to_string())?;
                count += 1;
            }
        }
    }
    zip.finish().map_err(|e| e.to_string())?;
    Ok(count)
}

impl EditorTool {
    /// Tell the language servers about every open file: new ones are
    /// opened, closed ones closed, edited ones synced (debounced).
    fn lsp_sync_docs(&mut self) {
        let mut open: Vec<PathBuf> = Vec::new();
        for p in &self.projects {
            for d in &p.docs {
                let Some(path) = &d.path else { continue };
                open.push(path.clone());
                if !d.view.read_only && !self.lsp.knows(path) {
                    self.lsp
                        .open_doc(path, d.view.language.name, &d.buf.text(), p.root.as_deref());
                }
                self.lsp.sync(path, &d.buf);
            }
        }
        self.lsp.retain_open(&open);
    }

    /// Carry out what the language server asked for.
    fn lsp_apply_actions(&mut self, cx: &mut ToolContext) {
        for a in self.lsp.take_actions() {
            match a {
                lsp::LspAction::GoTo {
                    path,
                    line,
                    col,
                    enc,
                } => {
                    self.record_jump();
                    self.open_path(path.clone(), Some(line + 1), cx);
                    if let Some((pi, di)) = self.find_doc(&path) {
                        let d = &mut self.projects[pi].docs[di];
                        let text = d.buf.line_text(line as usize);
                        let c = hs_lsp::text::col_from_lsp(
                            text.trim_end_matches(['\r', '\n']),
                            col,
                            enc,
                        );
                        let pos = d.buf.line_col_to_char(line as usize, c);
                        d.cursors.set_single(Cursor::at(pos));
                        d.view.scroll_to_cursor();
                    }
                }
                lsp::LspAction::ApplyEdits { path, edits, enc } => {
                    if let Some((pi, di)) = self.find_doc(&path) {
                        let d = &mut self.projects[pi].docs[di];
                        let chars =
                            hs_lsp::text::edits_to_chars(&lsp::BufLines(&d.buf), &edits, enc);
                        d.view.apply_edits(&mut d.buf, &mut d.cursors, &chars, None);
                    } else {
                        self.closed_edits.push(ClosedEdits { path, edits, enc });
                    }
                }
                lsp::LspAction::Formatted { path, enc, result } => {
                    if let Some((pi, di)) = self.find_doc(&path)
                        && let Some(f) = &self.projects[pi].docs[di].formatting
                        && f.command.is_none()
                    {
                        let d = &self.projects[pi].docs[di];
                        let done = result
                            .map(|edits| {
                                let lines = lsp::BufLines(&d.buf);
                                hs_lsp::text::edits_to_chars(&lines, &edits, enc)
                            })
                            .map_err(formatter::Failure::Refused);
                        self.formatted(pi, di, done, cx);
                    }
                }
                lsp::LspAction::Toast(level, text) => cx.toast(level, text),
                lsp::LspAction::Starting(server) => cx.toast(
                    ToastLevel::Info,
                    cx.services
                        .i18n
                        .t_args("editor-lsp-wait", &[("server", &server)]),
                ),
                lsp::LspAction::JavaDebug(result) => self
                    .debug
                    .java_session(cx.services, result.map(|l| (l.port, l.arguments))),
            }
        }
    }

    /// Install a missing language server: run its command in a new
    /// terminal tab, or open its download page when no single command
    /// works on every platform.
    fn install_language_server(
        &mut self,
        install: &lsp::Install,
        ui: &egui::Ui,
        cx: &mut ToolContext,
    ) {
        if !install.command.is_empty() {
            let cwd = self.projects[self.active]
                .root
                .clone()
                .map(|r| r.to_string_lossy().to_string());
            cx.open_new_tab(
                "terminal",
                Some(OpenRequest::Terminal {
                    cwd,
                    host: None,
                    profile: None,
                    command: Some(install.command.clone()),
                }),
            );
            let msg = cx.services.i18n.t_args(
                "editor-lsp-installing",
                &[("server", &install.server), ("command", &install.command)],
            );
            cx.toast(ToastLevel::Info, msg);
        } else if !install.url.is_empty() {
            ui.ctx()
                .open_url(egui::OpenUrl::new_tab(install.url.clone()));
        }
    }

    /// Carry out what the debugger asked for.
    fn debug_apply_actions(&mut self, cx: &mut ToolContext) {
        for a in self.debug.take_actions() {
            match a {
                debug::DebugAction::GoTo { path, line } => {
                    self.open_path(path, Some(line), cx);
                }
                debug::DebugAction::Open(path) => self.open_path(path, None, cx),
                debug::DebugAction::Toast(level, text) => cx.toast(level, text),
                debug::DebugAction::EditConfigs => self.edit_debug_configs(cx),
                debug::DebugAction::JavaSession { main_class, dir } => {
                    let s = cx.services;
                    let root = self.projects[self.active]
                        .root
                        .clone()
                        .unwrap_or_else(|| dir.clone());
                    if let Err(e) = self.lsp.start_java_debug(&root, main_class, dir) {
                        let why = s.t(match e {
                            lsp::JavaDebugError::NoServer => "debug-java-no-server",
                            lsp::JavaDebugError::NoPlugin => "debug-java-no-plugin",
                        });
                        self.debug.java_session(s, Err(why));
                    }
                }
            }
        }
    }

    /// The active file for a language-server request (borrows only the
    /// projects, so `self.lsp` stays free).
    fn lsp_target(projects: &[Project], active: usize) -> Option<(PathBuf, &Doc)> {
        let p = &projects[active];
        let d = &p.docs[p.active];
        Some((d.path.clone()?, d))
    }
}

/// What Format Document does to a document, before a language server is
/// asked: a JSON document is laid out by the built-in formatter, so it
/// needs no server (`hs_core::fmt::pretty_json`: key order kept, only
/// whitespace changes).
#[derive(Debug, PartialEq, Eq)]
enum JsonFormat {
    /// Not a JSON document: leave it to the language server.
    NotJson,
    /// JSON that does not parse.
    Invalid,
    /// Already laid out.
    Unchanged,
    /// The laid-out text, with the document's final line break kept.
    To(String),
}

fn json_format(is_json: bool, text: &str) -> JsonFormat {
    if !is_json {
        return JsonFormat::NotJson;
    }
    match hs_core::fmt::pretty_json(text) {
        None => JsonFormat::Invalid,
        Some(p) if p.trim_end() == text.trim_end() => JsonFormat::Unchanged,
        Some(mut p) => {
            if text.ends_with('\n') {
                p.push('\n');
            }
            JsonFormat::To(p)
        }
    }
}

/// The tallest a bottom panel (terminal, debug, problems) may grow: the
/// space below the toolbar less 200 px, so the editor keeps room for its
/// text whatever a panel's content does (BUG-0051).
fn bottom_panel_max(ui: &egui::Ui) -> f32 {
    (ui.available_height() - 200.0).clamp(120.0, 600.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// BUG-0220: a tab that is not in front still takes what its debugged
    /// program prints, so it is cut to the console's limit as it comes
    /// (`debug::tests::the_console_keeps_no_more_than_its_limit`). Read
    /// from the source: a session that prints needs a debug adapter.
    #[test]
    fn a_debugged_programs_output_is_taken_behind_another_tab() {
        let code = include_str!("lib.rs");
        let body = code
            .split("    fn background(&mut self, cx: &mut ToolContext) {")
            .nth(1)
            .and_then(|b| b.split("\n    }\n").next())
            .expect("the function");
        assert!(body.contains("self.debug.poll(cx.services)"));
    }

    /// BUG-0220: a rename's edits to a file that is not open are written,
    /// and one that cannot be is named.
    #[test]
    fn a_renames_edits_to_a_closed_file_are_written() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.rs");
        std::fs::write(&path, "let old = 1;\n").unwrap();
        let at = |c| hs_lsp::types::Position::new(0, c);
        let mut edits = ClosedEdits {
            path: path.clone(),
            edits: vec![hs_lsp::types::TextEdit {
                range: hs_lsp::types::Range {
                    start: at(4),
                    end: at(7),
                },
                new_text: "new".into(),
            }],
            enc: Default::default(),
        };
        assert_eq!(edits.write(), Ok(()));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "let new = 1;\n");
        edits.path = dir.path().join("gone.rs");
        assert!(edits.write().unwrap_err().contains("gone.rs"));
    }

    /// Expand All reads every folder, a parent before its children, leaves
    /// what a build writes closed, and stops at the cap (FEAT-0190).
    #[test]
    fn expand_all_reads_the_hierarchy_parents_first() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for d in ["a/b/c", "a/d", "e", "node_modules/x/y", "target/debug"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        std::fs::write(root.join("a/b/c/f.txt"), "").unwrap();
        let (folders, capped) = expand_walk(root, false, 100);
        assert!(!capped);
        let ids: Vec<String> = folders
            .iter()
            .map(|(id, _)| {
                Path::new(id)
                    .strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect();
        assert_eq!(ids, ["", "a", "e", "a/b", "a/d", "a/b/c"]);
        // The skipped folders are still rows of their parent.
        let top: Vec<&str> = folders[0].1.iter().map(|n| n.label.as_str()).collect();
        assert_eq!(top, ["a", "e", "node_modules", "target"]);
        assert_eq!(folders[5].1[0].label, "f.txt");
        let (some, capped) = expand_walk(root, false, 2);
        assert!(capped);
        assert_eq!(some.len(), 2);
    }

    #[test]
    fn tree_children_sort_folders_first_and_nested_set_works() {
        let tmp = std::env::temp_dir().join(format!("hs-editor-test-{}", hs_core::new_id()));
        std::fs::create_dir_all(tmp.join("src")).unwrap();
        std::fs::create_dir_all(tmp.join(".git")).unwrap();
        std::fs::write(tmp.join("b.txt"), "b").unwrap();
        std::fs::write(tmp.join("a.rs"), "a").unwrap();
        std::fs::write(tmp.join("src/main.rs"), "fn main() {}").unwrap();
        let children = load_children(&tmp, true);
        let labels: Vec<&str> = children.iter().map(|n| n.label.as_str()).collect();
        assert_eq!(labels, vec!["src", "a.rs", "b.txt"]);
        let root_id = tmp.to_string_lossy().to_string();
        let mut nodes = vec![TreeNode::branch(
            root_id,
            "root",
            fileicons::for_folder("root"),
            children,
        )];
        let src_id = tmp.join("src").to_string_lossy().to_string();
        assert!(!node_has_children(&nodes, &src_id));
        assert!(set_children(
            &mut nodes,
            &src_id,
            load_children(&tmp.join("src"), true)
        ));
        assert!(node_has_children(&nodes, &src_id));
        // Reloading the parent (a refresh, a file saved there) keeps the
        // expanded subfolder's children instead of collapsing it.
        let root_id = tmp.to_string_lossy().to_string();
        std::fs::write(tmp.join("c.txt"), "c").unwrap();
        assert!(set_children(
            &mut nodes,
            &root_id,
            load_children(&tmp, true)
        ));
        assert!(node_has_children(&nodes, &src_id));
        std::fs::remove_file(tmp.join("c.txt")).unwrap();
        let mut index = Vec::new();
        walk(&tmp, &mut index, 100);
        assert_eq!(index.len(), 3);
        std::fs::remove_dir_all(&tmp).unwrap();
    }

    #[test]
    fn one_file_layouts_become_projects() {
        let st: State = serde_json::from_value(serde_json::json!({
            "root": "/p", "path": "/p/a.rs", "cursor": 5, "expanded": ["/p/src"]
        }))
        .unwrap();
        let (projects, active) = st.into_projects();
        assert_eq!(active, 0);
        assert_eq!(projects.len(), 1);
        assert_eq!(projects[0].root.as_deref(), Some(Path::new("/p")));
        assert_eq!(projects[0].expanded, vec![PathBuf::from("/p/src")]);
        assert_eq!(projects[0].files[0].cursor, 5);
        // A file outside its folder goes to "Other Files", which is active.
        let st: State =
            serde_json::from_value(serde_json::json!({ "root": "/p", "path": "/q/b.rs" })).unwrap();
        let (projects, active) = st.into_projects();
        assert_eq!(projects.len(), 2);
        assert!(projects[0].files.is_empty());
        assert_eq!(projects[1].root, None);
        assert_eq!(active, 1);
        // Nothing saved: nothing to restore.
        assert!(State::default().into_projects().0.is_empty());
    }

    #[test]
    fn sizes() {
        assert_eq!(human_size(512), "512 B");
        assert_eq!(human_size(3 * 1024 * 1024), "3.0 MB");
    }
}

#[cfg(test)]
mod run_plan_tests {
    use super::run_plan;
    use std::path::Path;

    fn settings() -> hs_core::settings::Editor {
        hs_core::settings::Editor::default()
    }

    #[test]
    fn project_runner_wins_over_file_interpreter() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("Cargo.toml"), "[package]").unwrap();
        let src = tmp.path().join("src").join("main.rs");
        let (cwd, cmd) = run_plan(&src, Some(tmp.path()), &settings()).unwrap();
        assert_eq!(cwd, tmp.path());
        assert_eq!(cmd, "cargo run");
        let (cwd, cmd) = run_plan(Path::new("C:/x/tool.py"), None, &settings()).unwrap();
        assert_eq!(cwd, Path::new("C:/x"));
        assert_eq!(cmd, "python C:/x/tool.py");
        assert!(run_plan(Path::new("C:/x/notes.txt"), None, &settings()).is_none());
    }

    #[test]
    fn the_projects_build_file_runs_the_project() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("pom.xml"), "<project/>").unwrap();
        let (cwd, cmd) = run_plan(&tmp.path().join("pom.xml"), Some(tmp.path()), &settings())
            .expect("pom.xml is runnable: it is the project");
        assert_eq!(cwd, tmp.path());
        assert_eq!(cmd, "mvn -q compile exec:java");
    }

    #[test]
    fn a_spring_boot_project_runs_its_goal_and_a_script_in_it_still_runs_itself() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join("pom.xml"),
            "<project><artifactId>spring-boot-starter-web</artifactId></project>",
        )
        .unwrap();
        let java = tmp.path().join("src/main/java/App.java");
        let (cwd, cmd) = run_plan(&java, Some(tmp.path()), &settings()).unwrap();
        assert_eq!(cwd, tmp.path());
        assert_eq!(cmd, "mvn spring-boot:run");
        // A helper script inside the same project is still a script.
        let py = tmp.path().join("tools/gen.py");
        let (_, cmd) = run_plan(&py, Some(tmp.path()), &settings()).unwrap();
        assert!(cmd.starts_with("python "), "{cmd}");
    }
}

#[cfg(test)]
mod zip_tests {
    use super::zip_dir;

    #[test]
    fn a_folder_zips_recursively_without_its_git_dir() {
        let dir = std::env::temp_dir().join(format!("hs-zip-{}", hs_core::new_id()));
        std::fs::create_dir_all(dir.join("proj/src")).unwrap();
        std::fs::create_dir_all(dir.join("proj/.git")).unwrap();
        std::fs::write(dir.join("proj/README.md"), "# hi\n").unwrap();
        std::fs::write(dir.join("proj/src/main.rs"), "fn main() {}\n").unwrap();
        std::fs::write(dir.join("proj/.git/HEAD"), "ref: refs/heads/main\n").unwrap();
        let target = dir.join("proj.zip");
        let n = zip_dir(&dir.join("proj"), &target).unwrap();
        assert_eq!(n, 2);
        let file = std::fs::File::open(&target).unwrap();
        let mut archive = zip::ZipArchive::new(file).unwrap();
        let names: Vec<String> = (0..archive.len())
            // zip 9 returns the name as a Result: a mangled entry name is an
            // error rather than lossy text.
            .map(|i| archive.by_index(i).unwrap().name().unwrap().to_string())
            .collect();
        assert!(names.contains(&"proj/README.md".to_string()));
        assert!(names.contains(&"proj/src/main.rs".to_string()));
        assert!(names.iter().all(|n| !n.contains(".git")));
        let mut body = String::new();
        std::io::Read::read_to_string(&mut archive.by_name("proj/src/main.rs").unwrap(), &mut body)
            .unwrap();
        assert_eq!(body, "fn main() {}\n");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod file_tests {
    use super::{LoadError, OFF_THREAD_BYTES, WriteMark, is_being_written, off_thread, read_file};

    /// A file is written by one writer at a time, whichever tab asks: a
    /// second mark for the same path is refused until the first is gone,
    /// and another path is its own.
    #[test]
    fn a_file_has_one_writer_at_a_time() {
        let dir = tempfile::tempdir().unwrap();
        let (one, other) = (dir.path().join("one.txt"), dir.path().join("other.txt"));
        assert!(!is_being_written(&one));
        let first = WriteMark::take(&one).expect("nobody is writing it");
        assert!(is_being_written(&one));
        assert!(
            WriteMark::take(&one).is_none(),
            "a second writer is refused"
        );
        let elsewhere = WriteMark::take(&other).expect("another file is free");
        drop(first);
        assert!(!is_being_written(&one), "free again when the write ends");
        assert!(WriteMark::take(&one).is_some());
        drop(elsewhere);
    }

    /// BUG-0085: a megabyte and more goes to the blocking pool, less is
    /// read where it is asked for.
    #[test]
    fn a_megabyte_and_more_is_handled_off_the_ui_thread() {
        assert!(!off_thread(0));
        assert!(!off_thread(OFF_THREAD_BYTES - 1));
        assert!(off_thread(OFF_THREAD_BYTES));
        assert!(off_thread(200 * 1024 * 1024));
    }

    /// BUG-0163: Save As of a document of `off_thread` size writes it on
    /// the blocking pool, as Save does, and Run or Debug waiting for it
    /// goes on once it has landed; a smaller one is written where it is,
    /// as BUG-0085 decided.
    #[test]
    fn a_large_save_as_is_written_off_the_ui_thread() {
        let src = include_str!("lib.rs");
        let start = src.find("fn save_active_as(").expect("save_active_as");
        let end = start + src[start..].find("fn open_file_dialog(").expect("next fn");
        let body = &src[start..end];
        assert!(
            body.contains("off_thread(d.buf.len_chars() as u64)"),
            "the size decides"
        );
        assert!(
            body.contains("self.save_soon(cx)"),
            "a large one goes to the pool"
        );
        let poll = &src[src.find("fn poll_files(").expect("poll_files")..];
        let poll = &poll[..poll.find("fn drop_placeholder(").expect("next fn")];
        assert!(
            poll.contains("self.save_all_then(what, cx)"),
            "Run or Debug goes on when the write lands"
        );
    }

    /// What the blocking pool runs: the file read whole into a buffer,
    /// with its size, its time and whether it can be written; a file that
    /// is not there is an error, not a panic.
    #[test]
    fn a_file_is_read_into_a_buffer_with_what_the_document_needs() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("notes.txt");
        std::fs::write(
            &file,
            "first
second
",
        )
        .unwrap();
        let loaded = read_file(&file).expect("read");
        assert_eq!(
            loaded.buf.text(),
            "first
second
"
        );
        assert_eq!(loaded.len, 13);
        assert!(loaded.writable);
        assert!(loaded.modified.is_some());
        assert!(matches!(
            read_file(&dir.path().join("missing.txt")),
            Err(LoadError::Io(_))
        ));
    }
}

#[cfg(test)]
mod minified_tests {
    use hs_editor::Buffer;

    /// What `Doc::lay_out_minified` decides, without a `Services`: a JSON
    /// file on one line is laid out, a tidy one is left alone.
    fn is_minified(text: &str) -> bool {
        let mut buf = Buffer::from_text(text);
        buf.len_lines() <= 2 || buf.max_line_chars() > 400
    }

    #[test]
    fn only_a_minified_json_file_is_laid_out_on_open() {
        let map = r#"{"version":3,"sources":["a.ts"],"mappings":"AAAA,SAAS"}"#;
        assert!(is_minified(map));
        assert!(hs_core::fmt::pretty_json(map).is_some());

        let tidy = "{\n  \"a\": 1,\n  \"b\": [\n    1\n  ]\n}\n";
        assert!(!is_minified(tidy), "an already laid-out file is left alone");

        let long_line = format!("{{\"k\":\"{}\"}}\n\n\n", "x".repeat(500));
        assert!(is_minified(&long_line), "one very long line counts too");
    }

    #[test]
    fn format_document_lays_out_json_without_a_language_server() {
        use super::{JsonFormat, json_format};
        assert_eq!(
            json_format(true, "{\"a\":1}\n"),
            JsonFormat::To("{\n  \"a\": 1\n}\n".into())
        );
        assert_eq!(
            json_format(true, "{\"a\":[1,2]}"),
            JsonFormat::To("{\n  \"a\": [\n    1,\n    2\n  ]\n}".into())
        );
        assert_eq!(
            json_format(true, "{\n  \"a\": 1\n}\n"),
            JsonFormat::Unchanged
        );
        assert_eq!(json_format(true, "{\"a\":"), JsonFormat::Invalid);
        assert_eq!(json_format(false, "{\"a\":1}"), JsonFormat::NotJson);
    }

    #[test]
    fn source_maps_are_json_for_the_highlighter() {
        assert_eq!(hs_editor::languages::detect("bundle.js.map").name, "JSON");
        assert_eq!(hs_editor::languages::detect("app.json").name, "JSON");
    }
}

#[cfg(test)]
mod button_label_tests {
    /// CR-0063: every button and menu item names its action with a glyph
    /// before its label - no bare translated label is left in a button.
    #[test]
    fn no_button_is_a_bare_label() {
        let sources = [
            ("ai_panel.rs", include_str!("ai_panel.rs")),
            ("debug.rs", include_str!("debug.rs")),
            ("git_ops.rs", include_str!("git_ops.rs")),
            ("git_view.rs", include_str!("git_view.rs")),
            ("lib.rs", include_str!("lib.rs")),
            ("lsp.rs", include_str!("lsp.rs")),
            ("terminal.rs", include_str!("terminal.rs")),
        ];
        let needles = [
            concat!(".button(", "s.t("),
            concat!(".small_button(", "s.t("),
            concat!("Button::new(", "s.t("),
            concat!("menu_button(", "s.t("),
        ];
        for (file, text) in sources {
            // Whitespace is dropped, so a call split over lines counts too.
            let joined: String = text.split_whitespace().collect();
            for needle in needles {
                assert!(
                    !joined.contains(needle),
                    "{file} still has a bare `{needle}`"
                );
            }
        }
    }
}
