//! Database tool (docs/tools/database.md): one tab = one SQL editor bound to
//! one `kind = "db"` connection (and so to its environment), with its own
//! server session owned by a task on the runtime ([`runner`]). The sidebar
//! lists DB profiles and the selected one's schema tree, history and saved
//! queries; the main area is the editor over the result tabs.
//!
//! Safety (docs/06-security.md §3–4): every statement is classified before it
//! runs. Read-only profiles, and protected environments until writes are
//! allowed for the tab, refuse anything that writes; UPDATE/DELETE without
//! WHERE, DROP/TRUNCATE and admin statements ask first, and on a protected
//! environment ask for the object's name to be typed.

pub mod chart;
pub mod compare;
pub mod complete;
pub mod dbeaver;
pub mod ddlgen;
pub mod designer;
pub mod driver;
pub mod edit;
pub mod erd;
pub mod export;
pub mod grid;
pub mod history;
pub mod import;
pub mod pin;
pub mod plan;
pub mod profile;
pub mod runbook;
pub mod runner;
pub mod schema;
pub mod searcher;
pub mod sql;

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use hs_core::Services;
use hs_core::events::Event;
use hs_core::tool::{
    Accept, Action, CloseDecision, CommandDescriptor, DragItem, GRAPHICS_MIME, OpenRequest,
    SavedItem, SavedReader, ToastLevel, Tool, ToolCategory, ToolContext, ToolDescriptor,
    ToolFactory,
};
use hs_editor::buffer::EditKind;
use hs_editor::view::EditorTheme;
use hs_editor::{Buffer, Cursor, Cursors, EditorView, languages};
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::theme::Theme;
use hs_ui::tip::TipExt;
use hs_ui::tree::{self, TreeNode, TreeState};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

use crate::driver::{ConnectConfig, Engine, ObjectKind, Scope, Value};
use crate::edit::Edits;
use crate::export::Format;
use crate::grid::{GridDrag, GridMenu, GridState};
use crate::profile::{DbFields, ProfileError};
use crate::runner::{Cmd, Load, ResultSet, RunStmt, Shared, Status};
use crate::sql::Class;

pub static DESCRIPTOR: ToolDescriptor = ToolDescriptor {
    id: "db",
    title_key: "tool-db",
    icon: ph::DATABASE,
    category: ToolCategory::Data,
    accepts: &[Accept::Connection, Accept::LocalFile],
};

/// Separator inside tree node ids (never part of an identifier).
const SEP: char = '\u{1f}';
const LIMITS: &[usize] = &[100, 500, 1000, 5000, 0];
const TIMEOUTS: &[u64] = &[30, 300, 0];
/// Rows added by Fetch More.
const MORE: usize = 500;

/// A connection config that may still be waiting on an SSH tunnel.
type CfgFuture =
    std::pin::Pin<Box<dyn std::future::Future<Output = Result<ConnectConfig, String>> + Send>>;

pub struct DbFactory;

impl ToolFactory for DbFactory {
    fn descriptor(&self) -> &ToolDescriptor {
        &DESCRIPTOR
    }
    fn create(&self, services: &Services, restore: Option<serde_json::Value>) -> Box<dyn Tool> {
        let state: State = restore
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        Box::new(DbTool::new(services, state))
    }
    /// The saved queries of every connection.
    fn saved_items(&self, s: &Services) -> Option<SavedReader> {
        let root = s.workspace.read().root().to_path_buf();
        let names: std::collections::HashMap<String, String> = s
            .connections
            .read()
            .all()
            .iter()
            .map(|c| (c.id.clone(), c.name.clone()))
            .collect();
        let tool = s.t(DESCRIPTOR.title_key);
        Some(Box::new(move || {
            read_saved_queries(&root.join("queries"), None)
                .into_iter()
                .map(|q| SavedItem {
                    title: format!("# {}", q.name),
                    subtitle: names.get(&q.connection).unwrap_or(&tool).clone(),
                    icon: ph::FILE_SQL,
                    like: "query.sql",
                    request: OpenRequest::File {
                        uri: format!("{QUERY_URI}{}", relative_to(&root, &q.path)),
                        line: None,
                    },
                })
                .collect()
        }))
    }
}

/// The address of a saved query: this, and its path under the workspace.
const QUERY_URI: &str = "db-query://";

fn relative_to(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

/// The most of one query tab's unsaved text the layout keeps, in bytes.
pub const KEPT_TEXT_MAX: usize = 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
struct State {
    conn_id: Option<String>,
    /// The editor text (restored with the tab; never holds secrets the user
    /// did not type).
    sql: String,
    /// Saved query file, relative to the workspace root. The active tab's,
    /// kept for the paths that still ask about "the" query.
    query_file: Option<String>,
    /// One entry per query tab: the saved query it holds, or `None` for a
    /// tab that has never been saved. Restoring a tab reopens them.
    queries: Vec<Option<String>>,
    /// One entry per query tab: its text where the file would not give it
    /// back - a tab never saved, or a saved one with changes - and `None`
    /// otherwise or past [`KEPT_TEXT_MAX`] (BUG-0224).
    texts: Vec<Option<String>>,
    /// Which query tab is in front.
    active_query: usize,
    /// Row limit; 0 = none.
    limit: usize,
    /// Statement timeout in seconds; 0 = none.
    timeout_secs: u64,
    manual_tx: bool,
    /// Editor share of the main area's height.
    editor_frac: f32,
}

impl Default for State {
    fn default() -> Self {
        Self {
            conn_id: None,
            sql: String::new(),
            query_file: None,
            queries: Vec::new(),
            texts: Vec::new(),
            active_query: 0,
            limit: 500,
            timeout_secs: 30,
            manual_tx: false,
            editor_frac: 0.42,
        }
    }
}

/// A saved query: `.sql` with a one-line JSON header (docs/05 §2.6).
#[derive(Debug, Clone, PartialEq)]
struct SavedQuery {
    path: PathBuf,
    name: String,
    connection: String,
}

/// Whether the schema tree built from `built` still stands for these
/// three: the loaded nodes' number, the filter and the icon setting.
fn schema_tree_is_current(
    built: &Option<(u64, String, bool)>,
    rev: u64,
    filter: &str,
    material: bool,
) -> bool {
    built
        .as_ref()
        .is_some_and(|(r, f, m)| *r == rev && f == filter && *m == material)
}

/// The saved queries of `conn` (and those tied to no connection) under
/// `dir`, by name; every one when `conn` is `None`.
fn read_saved_queries(dir: &Path, conn: Option<&str>) -> Vec<SavedQuery> {
    let mut out = Vec::new();
    if let Ok(folders) = std::fs::read_dir(dir) {
        for folder in folders.flatten().filter(|e| e.path().is_dir()) {
            let Ok(files) = std::fs::read_dir(folder.path()) else {
                continue;
            };
            for f in files.flatten() {
                let p = f.path();
                if p.extension().is_some_and(|e| e == "sql")
                    && let Some((h, _)) = read_saved(&p)
                    && (h.connection.is_empty() || conn.is_none_or(|c| h.connection == c))
                {
                    let name = if h.name.is_empty() {
                        p.file_stem()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_default()
                    } else {
                        h.name
                    };
                    out.push(SavedQuery {
                        path: p,
                        name,
                        connection: h.connection,
                    });
                }
            }
        }
    }
    out.sort_by_key(|q| q.name.to_lowercase());
    out
}

/// A list action waiting for its confirmation (CR-0067).
#[derive(Debug, Clone, PartialEq)]
enum ListConfirm {
    DeleteQuery { path: PathBuf, name: String },
    RemoveHistory(i64),
    ClearHistory,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct QueryHeader {
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    connection: String,
}

const HEADER_PREFIX: &str = "-- hyperstack: ";

fn read_saved(path: &Path) -> Option<(QueryHeader, String)> {
    let text = std::fs::read_to_string(path).ok()?;
    let (first, rest) = text.split_once('\n').unwrap_or((&text, ""));
    let header = first
        .trim_end_matches('\r')
        .strip_prefix(HEADER_PREFIX)
        .and_then(|j| serde_json::from_str::<QueryHeader>(j).ok());
    match header {
        Some(h) => Some((h, rest.to_string())),
        None => Some((QueryHeader::default(), text)),
    }
}

/// A queries-section row with the Material picture in front of it when
/// there is one; without, the row draws its own glyph as before.
fn with_row_image(
    ui: &mut egui::Ui,
    image: Option<&egui::ImageSource<'static>>,
    add: impl FnOnce(&mut egui::Ui) -> egui::Response,
) -> egui::Response {
    match image {
        None => add(ui),
        Some(src) => {
            // The row is the name button's height before it opens, so the
            // picture shares its middle line (owner, 2026-11-07).
            let row_h =
                ui.text_style_height(&egui::TextStyle::Body) + 2.0 * ui.spacing().button_padding.y;
            let saved_h = ui.spacing().interact_size.y;
            ui.spacing_mut().interact_size.y = row_h;
            let r = ui
                .horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui.add(
                        egui::Image::new(src.clone()).fit_to_exact_size(egui::Vec2::splat(16.0)),
                    );
                    add(ui)
                })
                .inner;
            ui.spacing_mut().interact_size.y = saved_h;
            r
        }
    }
}

/// Delete a saved query's file (Delete Query, CR-0067).
fn delete_saved_file(path: &Path) -> std::io::Result<()> {
    std::fs::remove_file(path)
}

/// The display name of a saved query: its header name, else the file stem.
fn saved_name(path: &Path, header: Option<QueryHeader>) -> String {
    header
        .map(|h| h.name)
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| {
            path.file_stem()
                .map(|x| x.to_string_lossy().to_string())
                .unwrap_or_default()
        })
}

/// Run what: the statement at the cursor (or the selection), the whole
/// script, or the current statement's plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RunMode {
    Current,
    Script,
    Explain,
    /// EXPLAIN ANALYZE: runs the statement (reads only).
    ExplainAnalyze,
}

enum Dialog {
    /// Dangerous statements waiting for a yes (and the typed name on a
    /// protected environment).
    Confirm {
        stmts: Vec<RunStmt>,
        dangerous: Vec<(String, Class, Option<String>)>,
        need: Option<String>,
        typed: String,
        limit: Option<usize>,
    },
    AllowWrites,
    Cell {
        title: String,
        text: String,
        /// The raw value of a binary cell, for the picture/document preview
        /// and Save As. `None` for text cells.
        bytes: Option<Vec<u8>>,
        sniffed: Option<hs_core::sniff::Sniffed>,
        /// Image size when the bytes decode as a picture.
        image_size: Option<(u32, u32)>,
    },
    SaveQuery {
        name: String,
    },
    /// One cell of an editable result (docs/tools/database.md §8).
    EditCell {
        result: usize,
        row: usize,
        col: usize,
        text: String,
        null: bool,
    },
    /// The pending edits as SQL, before they run.
    Review {
        result: usize,
        sql: String,
    },
    Import(ImportState),
    /// The generated DDL for a schema (depth programme phase H).
    Ddl {
        snap: Box<crate::schema::Snapshot>,
        /// The dialect written out, which need not be the source's.
        dialect: Engine,
        opts: ddlgen::Options,
        /// Cached script: regenerating it every frame would re-walk the whole
        /// schema on each repaint.
        sql: String,
        skipped: usize,
    },
    /// Which connection (and schema) to compare against.
    ComparePick {
        /// The table, for a data compare; `None` for a schema compare.
        table: Option<String>,
        schema: String,
        /// The chosen target connection, empty until one is picked.
        conn_id: String,
        other_schema: String,
        /// The row bound for a data compare, as typed.
        limit: String,
        error: Option<String>,
    },
    /// A finished schema compare.
    Compare {
        out: Box<runner::CompareOut>,
        diffs: Vec<compare::Diff>,
        /// The migration script, once asked for.
        migration: Option<String>,
    },
    /// A finished data compare of one table.
    DataCompare {
        out: Box<runner::DataOut>,
        diffs: Vec<compare::RowDiff>,
        migration: Option<String>,
    },
    /// Create, rename or drop a schema or a database (FEAT-0104).
    Container {
        level: ddlgen::Level,
        kind: ContainerKind,
        /// The schema or database acted on; empty for Create.
        target: String,
        /// The name typed: the new one for Create and Rename, the
        /// confirmation for Drop.
        name: String,
        cascade: bool,
        /// Made again when the name or the option changes, not per frame.
        script: ddlgen::Script,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ContainerKind {
    Create,
    Rename,
    Drop,
}

/// The tree node that lists the server's databases (FEAT-0104).
const DATABASES_NODE: &str = "dbs";

/// The change a schema or database dialog describes.
fn container_op(
    kind: ContainerKind,
    target: &str,
    name: &str,
    cascade: bool,
) -> ddlgen::ContainerOp {
    match kind {
        ContainerKind::Create => ddlgen::ContainerOp::Create { name: name.into() },
        ContainerKind::Rename => ddlgen::ContainerOp::Rename {
            from: target.into(),
            to: name.into(),
        },
        ContainerKind::Drop => ddlgen::ContainerOp::Drop {
            name: target.into(),
            cascade,
        },
    }
}

/// The Fluent key of a schema or database action's menu item and title.
fn container_key(level: ddlgen::Level, kind: ContainerKind) -> &'static str {
    use ddlgen::Level;
    match (level, kind) {
        (Level::Schema, ContainerKind::Create) => "db-new-schema",
        (Level::Schema, ContainerKind::Rename) => "db-rename-schema",
        (Level::Schema, ContainerKind::Drop) => "db-drop-schema",
        (Level::Database, ContainerKind::Create) => "db-new-database",
        (Level::Database, ContainerKind::Rename) => "db-rename-database",
        (Level::Database, ContainerKind::Drop) => "db-drop-database",
    }
}

fn container_glyph(kind: ContainerKind) -> &'static str {
    match kind {
        ContainerKind::Create => ph::PLUS,
        ContainerKind::Rename => ph::PENCIL_SIMPLE,
        ContainerKind::Drop => ph::TRASH,
    }
}

/// What a pending [`Cmd::Snapshot`] was asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SnapshotUse {
    Erd,
    /// The same diagram, written straight to an SVG file instead of being
    /// opened in the Diagram Editor.
    ErdExport,
    Ddl,
    /// One table of it feeds the designer with this uid (FEAT-0103).
    Designer(u64),
}

/// How many tables one snapshot reads. A schema with more than this is read
/// up to the cap and the UI says how many it left out, so the ER diagram
/// cannot turn into thousands of round trips.
const SNAPSHOT_CAP: usize = 300;

/// The default row bound of a data compare.
const DATA_COMPARE_LIMIT: usize = 1000;

/// What a native file dialog was asked for.
enum DbAsk {
    /// Where to write a result's export.
    Export {
        format: Format,
        sql: String,
        cfg: std::pin::Pin<
            Box<dyn std::future::Future<Output = Result<ConnectConfig, String>> + Send>,
        >,
    },
    /// Where to write the ER diagram.
    Erd { svg: String },
    /// The CSV file to import into this table.
    Import { schema: String, name: String },
}

/// The CSV import dialog's state.
#[derive(Clone)]
struct ImportState {
    /// Quoted, qualified target.
    table: String,
    /// `schema.table` as shown.
    label: String,
    /// The introspection node the table's columns arrive under.
    node: String,
    path: PathBuf,
    opts: import::Options,
    preview: Result<import::Preview, String>,
    /// The table's column names, once introspected.
    columns: Option<Vec<String>>,
    /// Per table column: the file column feeding it.
    mapping: Vec<Option<usize>>,
}

struct Popup {
    completion: complete::Completion,
    /// Byte offset of the statement the completion was computed in.
    base: usize,
    selected: usize,
}

pub struct DbTool {
    state: State,
    /// Tool-level id for the popups and combos that belong to the tab
    /// rather than to one query, so they keep working across query tabs.
    id: egui::Id,
    /// The query tabs, in strip order.
    docs: Vec<QueryDoc>,
    shared: Arc<Mutex<Shared>>,
    /// The file dialog asked for and what it was for (BUG-0098).
    file_ask: hs_core::file_dialog::FileAsk<DbAsk>,
    cmd: Option<mpsc::Sender<Cmd>>,
    conn_error: Option<String>,
    waiting_for_vault: bool,
    conn_name: String,
    /// The window tab this is, as the shell last said.
    tab_id: u64,
    engine: Engine,
    /// `user@host:port` for the header band, or the file for SQLite.
    /// Kept here because `header()` runs every frame with no services.
    session_label: String,
    read_only_profile: bool,
    env_id: Option<String>,
    env_name: String,
    protected: bool,
    writes_unlocked: bool,
    /// Whether the session was opened read-only. The driver refuses on
    /// it, so when the guard changes the session reconnects (BUG-0108).
    session_read_only: bool,
    /// A reconnect that had to wait for a running statement or an open
    /// transaction; `ui` makes it once it is safe (BUG-0108).
    reconnect_due: bool,
    /// The schema column beside the editor is showing: a toolbar toggle
    /// hides it, as the Editor's project column (CR-0069).
    show_schema: bool,
    /// Resolved config for exports on a second connection (memory only).
    export_cfg: Option<ConnectConfig>,
    tree: TreeState,
    tree_filter: String,
    /// The schema tree as last built, and what it was built from: the
    /// loaded nodes' number, the filter and the icon setting.
    schema_tree: (Option<(u64, String, bool)>, Vec<TreeNode>),
    /// The saved queries being read from disk, off the UI thread.
    saved_reading: Option<hs_core::runtime::Offload<Vec<SavedQuery>>>,
    /// The cell viewer's Save, written off the UI thread (BUG-0158):
    /// the path written, or why not; toasted by `drain`.
    cell_saving: Option<hs_core::runtime::Offload<Result<PathBuf, String>>>,
    /// The ERD's Export SVG, written off the UI thread the same way
    /// (BUG-0160).
    erd_saving: Option<hs_core::runtime::Offload<Result<PathBuf, String>>>,
    menu: Option<(String, egui::Pos2)>,
    active_result: usize,
    grids: Vec<GridState>,
    seen_run: u64,
    /// The results shown as a chart, by their place (FEAT-0240).
    charts: std::collections::HashMap<usize, chart::ResultChart>,
    /// Each query tab's pinned result, by the tab's uid (FEAT-0243).
    pins: HashMap<u64, pin::Pinned>,
    popup: Option<Popup>,
    dialog: Option<Dialog>,
    history: Arc<history::History>,
    history_rows: Arc<Mutex<Vec<history::Entry>>>,
    history_search: String,
    saved: Vec<SavedQuery>,
    list_confirm: Option<ListConfirm>,
    catalog_cached: bool,
    /// The saved query's name (from its header), for the tab title.
    query_name: Option<String>,
    assistant: hs_ui::ai_assistant::AssistantPanel,
    /// Pending inline edits per result (docs/tools/database.md §8), and the
    /// Fluent key of why a result cannot be edited.
    edits: HashMap<usize, Edits>,
    not_editable: HashMap<usize, &'static str>,
    /// Parsed plans by (run, result); `None` when the rows were not a plan.
    plans: HashMap<(u64, usize), Option<plan::Plan>>,
    /// What the snapshot now being read is for (depth programme phase H).
    snapshot_for: Option<SnapshotUse>,
    /// Show an EXPLAIN result as its raw rows rather than the tree.
    plan_raw: bool,
    /// Each query tab's last results while another tab is in front, by
    /// the tab's uid (FEAT-0096). `shared.results` is always the front
    /// tab's - or the running tab's, until its run ends.
    stashes: HashMap<u64, Stash>,
    /// The tab whose results `shared.results` holds now.
    results_doc: u64,
    /// Table designers open in this connection's tab, beside the query
    /// tabs (FEAT-0103), and which of them is in front, if one is.
    designers: Vec<designer::Designer>,
    active_designer: Option<u64>,
}

/// What a query tab keeps of its last run while another tab is in front
/// (FEAT-0096): the result sets and everything the panel holds about
/// them - which tab is open, sort and selection, pending edits.
#[derive(Default)]
struct Stash {
    results: Vec<ResultSet>,
    active: usize,
    grids: Vec<GridState>,
    edits: HashMap<usize, Edits>,
    not_editable: HashMap<usize, &'static str>,
    plan_raw: bool,
}

/// Move the live results from the tab that owns them to the one coming
/// to the front: `live` (owned by `from`) is put away and `to`'s own come
/// back, empty if it never ran anything. Pure, so it can be checked.
fn switch_stash(stashes: &mut HashMap<u64, Stash>, live: Stash, from: u64, to: u64) -> Stash {
    if from == to {
        return live;
    }
    stashes.insert(from, live);
    stashes.remove(&to).unwrap_or_default()
}

fn char_to_byte(text: &str, ci: usize) -> usize {
    text.char_indices()
        .nth(ci)
        .map(|(b, _)| b)
        .unwrap_or(text.len())
}

fn byte_to_char(text: &str, bi: usize) -> usize {
    text[..bi.min(text.len())].chars().count()
}

fn class_key(c: Class) -> &'static str {
    match c {
        Class::Read => "db-class-read",
        Class::Session => "db-class-session",
        Class::Write => "db-class-write",
        Class::WriteUnbounded => "db-class-write-unbounded",
        Class::Ddl => "db-class-ddl",
        Class::DdlDestructive => "db-class-ddl-destructive",
        Class::Admin => "db-class-admin",
    }
}

fn kind_key(k: ObjectKind) -> &'static str {
    match k {
        ObjectKind::Schema => "db-kind-schemas",
        ObjectKind::Table => "db-kind-tables",
        ObjectKind::View => "db-kind-views",
        ObjectKind::Function => "db-kind-functions",
        ObjectKind::Sequence => "db-kind-sequences",
        ObjectKind::Column => "db-kind-columns",
        ObjectKind::Index => "db-kind-indexes",
    }
}

fn kind_id(k: ObjectKind) -> &'static str {
    match k {
        ObjectKind::Schema => "schema",
        ObjectKind::Table => "table",
        ObjectKind::View => "view",
        ObjectKind::Function => "function",
        ObjectKind::Sequence => "sequence",
        ObjectKind::Column => "column",
        ObjectKind::Index => "index",
    }
}

fn kind_from(s: &str) -> Option<ObjectKind> {
    Some(match s {
        "schema" => ObjectKind::Schema,
        "table" => ObjectKind::Table,
        "view" => ObjectKind::View,
        "function" => ObjectKind::Function,
        "sequence" => ObjectKind::Sequence,
        "column" => ObjectKind::Column,
        "index" => ObjectKind::Index,
        _ => return None,
    })
}

fn node_id(parts: &[&str]) -> String {
    parts.join(&SEP.to_string())
}

/// The colour a compare verdict is drawn in (depth programme phase H).
fn side_colour(side: compare::Side, theme: &Theme) -> egui::Color32 {
    match side {
        compare::Side::New => theme.success,
        compare::Side::Missing => theme.warning,
        compare::Side::Differs => theme.text_muted,
    }
}

/// A composite primary key as the report shows it: the separator
/// [`compare::row_key`] joins with is not printable.
fn show_key(key: &str) -> String {
    key.replace('\u{1f}', " · ").replace('\u{0}', "NULL")
}

fn short_sql(s: &str) -> String {
    let one: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() > 90 {
        format!("{}…", one.chars().take(90).collect::<String>())
    } else {
        one
    }
}

/// Query tab identities, unique for the life of the process so a strip
/// never confuses two of them.
static NEXT_QUERY: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// One query tab inside a connection's tab: its own buffer, cursors and
/// view, so moving between them keeps each caret and scroll where it was.
/// A connection's tab holds as many as the user opens; the shell's tab
/// holds exactly one connection. Owner's requirement, 2026-10-17.
struct QueryDoc {
    /// Identity for the tab strip, stable across reorders.
    uid: u64,
    buf: Buffer,
    cursors: Cursors,
    view: EditorView,
    /// The saved query this came from, relative to the workspace root.
    file: Option<String>,
    /// What the tab says: the saved query's name, or nothing for one that
    /// has never been saved.
    name: Option<String>,
}

impl QueryDoc {
    fn new(services: &Services, text: &str) -> Self {
        let st = services.settings.read();
        let dark = Theme::from_settings(&st.appearance).dark;
        let mut view = EditorView::new(
            egui::Id::new(("hs-db-editor", hs_core::new_id())),
            languages::detect("query.sql"),
            dark,
            st.editor.font_size,
        );
        view.right_click_copy_paste = st.editor.right_click_copy_paste;
        drop(st);
        let mut buf = Buffer::from_text(text);
        buf.mark_saved();
        Self {
            uid: NEXT_QUERY.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            buf,
            cursors: Cursors::single(0),
            view,
            file: None,
            name: None,
        }
    }

    /// What the tab says.
    fn label(&self, untitled: &str) -> String {
        self.name.clone().unwrap_or_else(|| untitled.to_string())
    }
}

/// Statements the tool writes for the user end in a semicolon. It is what
/// they would have typed, it survives being pasted into another client,
/// and the query tab is a script — Run Script and Prettify both read the
/// buffer as a sequence of statements, so an unterminated one is the odd
/// case rather than the normal one. Owner's requirement, 2026-10-17.
fn terminated(sql: &str) -> String {
    let sql = sql.trim_end();
    if sql.ends_with(';') {
        sql.to_string()
    } else {
        format!("{sql};")
    }
}

/// Which query tab a statement generated from the schema tree should land
/// in: the first tab that is unsaved *and* empty, so Open Data fills the
/// blank tab in front of the user rather than stacking another beside it.
/// A tab holding anything typed is never reused, saved or not — losing
/// someone's half-written query to a context-menu click would be worse
/// than an extra tab.
fn reusable_tab(tabs: impl Iterator<Item = (bool, String)>) -> Option<usize> {
    tabs.enumerate()
        .find(|(_, (unsaved, text))| *unsaved && text.trim().is_empty())
        .map(|(i, _)| i)
}

/// Lay a statement out again: one clause to a line, indented, keywords
/// as they were typed - this lays a statement out, it does not have
/// opinions about case. The formatter is `hs_core::fmt::pretty_sql`,
/// shared with the devtools Format page. Owner's requirement, 2026-10-17.
fn prettify_sql(sql: &str, indent: u8) -> String {
    hs_core::fmt::pretty_sql(sql, &" ".repeat(usize::from(indent)), None)
}

impl DbTool {
    fn doc(&self) -> &QueryDoc {
        let i = self
            .state
            .active_query
            .min(self.docs.len().saturating_sub(1));
        &self.docs[i]
    }

    fn doc_mut(&mut self) -> &mut QueryDoc {
        let i = self
            .state
            .active_query
            .min(self.docs.len().saturating_sub(1));
        &mut self.docs[i]
    }

    fn new(services: &Services, state: State) -> Self {
        let first = QueryDoc::new(services, "");
        let mut t = Self {
            id: egui::Id::new(("hs-db", hs_core::new_id())),
            stashes: HashMap::new(),
            results_doc: first.uid,
            designers: Vec::new(),
            active_designer: None,
            docs: vec![first],
            shared: Arc::new(Mutex::new(Shared::default())),
            file_ask: Default::default(),
            cmd: None,
            conn_error: None,
            waiting_for_vault: false,
            conn_name: String::new(),
            tab_id: 0,
            session_label: String::new(),
            engine: Engine::Postgres,
            read_only_profile: false,
            env_id: None,
            env_name: String::new(),
            protected: false,
            writes_unlocked: false,
            session_read_only: false,
            reconnect_due: false,
            show_schema: true,
            export_cfg: None,
            tree: TreeState::default(),
            tree_filter: String::new(),
            schema_tree: (None, Vec::new()),
            saved_reading: None,
            cell_saving: None,
            erd_saving: None,
            menu: None,
            active_result: 0,
            grids: Vec::new(),
            seen_run: 0,
            charts: Default::default(),
            pins: HashMap::new(),
            popup: None,
            dialog: None,
            history: Arc::new(history::History::new(services.paths.history_db())),
            history_rows: Arc::new(Mutex::new(Vec::new())),
            history_search: String::new(),
            saved: Vec::new(),
            list_confirm: None,
            catalog_cached: false,
            query_name: None,
            assistant: hs_ui::ai_assistant::AssistantPanel::default(),
            edits: HashMap::new(),
            not_editable: HashMap::new(),
            plans: HashMap::new(),
            snapshot_for: None,
            plan_raw: false,
            state,
        };
        // Reopen the query tabs this tab had. A saved one comes back with
        // the file's text, and every tab with the text the layout kept
        // for it (BUG-0224); a layout from before kept one, the front
        // tab's, which is put back afterwards.
        let restored: Vec<Option<String>> = t.state.queries.clone();
        for (i, file) in restored.iter().enumerate() {
            if i > 0 {
                t.docs.push(QueryDoc::new(services, ""));
            }
            let Some(rel) = file.clone() else { continue };
            let path = services.workspace.read().root().join(&rel);
            let name = saved_name(&path, read_saved(&path).map(|h| h.0));
            if let Some((_, body)) = read_saved(&path) {
                t.docs[i].buf = Buffer::from_text(&body);
            }
            let d = &mut t.docs[i];
            d.buf.mark_saved();
            d.file = Some(rel);
            d.name = Some(name);
        }
        if t.state.queries.is_empty()
            && let Some(rel) = t.state.query_file.clone()
        {
            let path = services.workspace.read().root().join(&rel);
            let name = saved_name(&path, read_saved(&path).map(|h| h.0));
            let d = t.doc_mut();
            d.file = Some(rel);
            d.name = Some(name);
        }
        t.state.active_query = t.state.active_query.min(t.docs.len() - 1);
        let kept = std::mem::take(&mut t.state.texts);
        if kept.len() == t.docs.len() {
            for (d, text) in t.docs.iter_mut().zip(kept) {
                let Some(text) = text else { continue };
                d.buf = Buffer::from_text(&text);
                if d.file.is_some() {
                    // It differs from its file, so it still asks on close.
                    d.buf.mark_modified_externally();
                }
            }
        } else {
            // The one buffer an older layout kept is the front tab's, so
            // it goes back there rather than into the first tab.
            if !t.state.sql.is_empty() {
                let sql = t.state.sql.clone();
                t.doc_mut().buf = Buffer::from_text(&sql);
            }
            t.doc_mut().buf.mark_saved();
        }
        t.query_name = t.doc().name.clone();
        if t.state.conn_id.is_some() {
            t.connect(services);
        }
        t
    }

    // ---- connection ---------------------------------------------------------

    fn catalog_cache_file(&self, s: &Services) -> Option<PathBuf> {
        let id = self.state.conn_id.as_ref()?;
        Some(
            s.paths
                .cache_dir()
                .join("db-catalog")
                .join(format!("{id}.json")),
        )
    }

    /// Before anything is offered or sent: follow the connection's
    /// environment as it is on this frame (BUG-0108). `protected` and
    /// `env_name` are kept from the connect, but the environment can
    /// become protected afterwards: the active one is switched, it is
    /// ticked Protected in Settings, or it is only known after a restored
    /// tab has connected. A change locks the tab at once and takes Allow
    /// Writes back - it was given for the environment it named. The
    /// session, opened read-only or not, reconnects to match, but never
    /// under a running statement or an open transaction: then it waits,
    /// and is asked again on every frame until it can.
    fn follow_environment(&mut self, s: &Services) {
        if self.state.conn_id.is_none() {
            return;
        }
        if let Some((name, protected)) = s.env_change(
            self.state.conn_id.as_deref(),
            &self.env_name,
            self.protected,
        ) {
            self.env_name = name;
            self.protected = protected;
            self.writes_unlocked = false;
            // An Allow Writes dialog names the environment it was asked for.
            if matches!(self.dialog, Some(Dialog::AllowWrites)) {
                self.dialog = None;
            }
        }
        let read_only = self.read_only_profile || (self.protected && !self.writes_unlocked);
        let stale =
            self.reconnect_due || (self.cmd.is_some() && self.session_read_only != read_only);
        if stale && !self.busy() {
            self.connect(s);
        }
    }

    /// A statement is running or a transaction is open: not the moment
    /// to drop the session.
    fn busy(&self) -> bool {
        let sh = self.shared.lock();
        sh.running || sh.in_tx
    }

    fn connect(&mut self, s: &Services) {
        self.cmd = None; // closes the old session
        self.reconnect_due = false;
        self.shared = Arc::new(Mutex::new(Shared::default()));
        self.conn_error = None;
        self.waiting_for_vault = false;
        self.popup = None;
        self.grids.clear();
        self.seen_run = 0;
        self.tree = TreeState::default();
        let Some(id) = self.state.conn_id.clone() else {
            return;
        };
        let (fields, read_only, env_id, name) = {
            let conns = s.connections.read();
            let Some(c) = conns.by_id(&id) else {
                self.conn_error = Some(s.t("db-no-profile"));
                return;
            };
            (
                DbFields::from_table(&c.fields),
                c.read_only,
                c.environment.clone(),
                c.name.clone(),
            )
        };
        self.conn_name = name;
        // What the header band calls the session: a server is
        // user@host:port, a SQLite or DuckDB database is simply its file.
        self.session_label = if fields.engine().is_some_and(Engine::is_file) {
            fields.path.clone()
        } else if fields.user.is_empty() {
            format!("{}:{}", fields.host, fields.port)
        } else {
            format!("{}@{}:{}", fields.user, fields.host, fields.port)
        };
        self.read_only_profile = read_only;
        self.env_id = env_id.clone();
        {
            // A profile without an environment follows the active one, as
            // the banner does (guards and {{variables}} alike).
            let envs = s.environments.read();
            let env = env_id
                .as_deref()
                .or(envs.active.as_deref())
                .and_then(|e| envs.by_id(e));
            self.protected = env.is_some_and(|e| e.protected);
            self.env_name = env.map(|e| e.name.clone()).unwrap_or_default();
        }
        let Some(engine) = fields.engine() else {
            self.conn_error = Some(
                s.i18n
                    .t_args("db-unknown-engine", &[("engine", &fields.engine)]),
            );
            return;
        };
        self.engine = engine;
        self.doc_mut().view.error_ranges.clear();
        let session_read_only = read_only || (self.protected && !self.writes_unlocked);
        self.session_read_only = session_read_only;
        let lookup = {
            let envs = s.environments.read().clone();
            let env_id = env_id.clone();
            move |v: &str| envs.substitute(v, env_id.as_deref(), &[])
        };
        let cfg = match fields.resolve(session_read_only, s.secrets.as_ref(), &lookup) {
            Ok(c) => c,
            Err(e) => {
                self.waiting_for_vault = e == ProfileError::VaultLocked;
                self.conn_error = Some(match e {
                    ProfileError::VaultLocked => s.t("db-vault-locked"),
                    ProfileError::UnknownEngine(x) => {
                        s.i18n.t_args("db-unknown-engine", &[("engine", &x)])
                    }
                    ProfileError::MissingVariables(v) => s
                        .i18n
                        .t_args("db-missing-vars", &[("names", &v.join(", "))]),
                    ProfileError::Secret(e) => e,
                });
                return;
            }
        };
        let secrets: Vec<String> = cfg.password.iter().cloned().collect();
        // Cached catalog: completion works before the server answers.
        // Read and parsed off the UI thread (a large schema's file is
        // megabytes); the server's own answer wins if it comes first.
        if let Some(f) = self.catalog_cache_file(s) {
            let shared = self.shared.clone();
            s.runtime.spawn_blocking(move || {
                if let Ok(text) = std::fs::read_to_string(&f)
                    && let Ok(c) = serde_json::from_str::<driver::Catalog>(&text)
                {
                    let mut sh = shared.lock();
                    if sh.catalog.is_none() {
                        sh.catalog = Some(Arc::new(c));
                    }
                }
            });
        }
        self.catalog_cached = false;
        // SSH tunnel: ask the Tunnels service for a local port first.
        let tunnel = (!fields.tunnel_ssh.is_empty() && !engine.is_file()).then(|| {
            s.tunnels
                .ensure_local_forward(&fields.tunnel_ssh, &cfg.host, cfg.port)
        });
        let mut cfg_for_export = cfg.clone();
        let future = async move {
            let mut cfg = cfg;
            if let Some(rx) = tunnel {
                let port = rx
                    .await
                    .map_err(|_| "the SSH tunnel stopped".to_string())?
                    .map_err(|e| format!("SSH tunnel: {e}"))?;
                cfg.host = "127.0.0.1".into();
                cfg.port = port;
            }
            Ok(cfg)
        };
        if !fields.tunnel_ssh.is_empty() {
            // Exports reuse the same tunnel; it is shared per host and port.
            cfg_for_export.host = String::new();
        }
        self.export_cfg = Some(cfg_for_export);
        let ws_id = s.workspace.read().meta.id.clone();
        let ctx = runner::HistoryCtx {
            history: self.history.clone(),
            workspace_id: ws_id,
            connection_id: id,
            environment_id: env_id,
            secrets,
        };
        let tx = runner::spawn(&s.runtime, future, self.shared.clone(), ctx);
        let _ = tx.try_send(Cmd::Introspect {
            node: "root".into(),
            scope: Scope::Schemas,
        });
        let _ = tx.try_send(Cmd::Catalog);
        self.cmd = Some(tx);
        self.reload_history(s);
        self.reload_saved(s);
    }

    fn send(&mut self, cmd: Cmd, s: &Services) -> bool {
        match &self.cmd {
            Some(tx) => match tx.try_send(cmd) {
                Ok(()) => true,
                Err(_) => {
                    self.shared.lock().messages.push((false, s.t("db-busy")));
                    false
                }
            },
            None => false,
        }
    }

    fn ready(&self) -> bool {
        matches!(self.shared.lock().status, Some(Status::Ready(_)))
    }

    fn reload_history(&self, s: &Services) {
        let Some(id) = self.state.conn_id.clone() else {
            return;
        };
        let h = self.history.clone();
        let out = self.history_rows.clone();
        let search = self.history_search.clone();
        let waker = s.runtime.waker();
        s.runtime.spawn_blocking(move || {
            let _ = h.prune();
            if let Ok(rows) = h.recent(&id, &search, 100) {
                *out.lock() = rows;
                waker.request_repaint();
            }
        });
    }

    fn queries_dir(&self, s: &Services) -> PathBuf {
        let slug = hs_core::storage::slug(if self.conn_name.is_empty() {
            "queries"
        } else {
            &self.conn_name
        });
        s.workspace.read().root().join("queries").join(slug)
    }

    /// Read the saved queries again, off the UI thread: every `.sql`
    /// under the workspace's `queries/` is opened for its header, which
    /// was done in the frame of a connect, a save and a delete (BUG-0088).
    /// The list on screen stays until the new one is there (`drain`).
    fn reload_saved(&mut self, s: &Services) {
        let dir = s.workspace.read().root().join("queries");
        let conn = self.state.conn_id.clone().unwrap_or_default();
        self.saved_reading = Some(
            s.runtime
                .offload(move || read_saved_queries(&dir, Some(&conn))),
        );
    }

    fn open_saved(&mut self, s: &Services, path: &Path) -> bool {
        let Some((h, body)) = read_saved(path) else {
            return false;
        };
        let name = saved_name(path, Some(h.clone()));
        self.query_name = Some(name.clone());
        let root = s.workspace.read().root().to_path_buf();
        let rel = relative_to(&root, path);
        // The saved query opens in front of any Design tab (BUG-0047).
        self.active_designer = None;
        let d = self.doc_mut();
        d.buf = Buffer::from_text(&body);
        d.buf.mark_saved();
        d.cursors = Cursors::single(0);
        d.file = Some(rel.clone());
        d.name = Some(name);
        self.state.query_file = Some(rel);
        if !h.connection.is_empty() && self.state.conn_id.as_deref() != Some(&h.connection) {
            self.state.conn_id = Some(h.connection);
            // Allow Writes was given for the connection it was asked on
            // (BUG-0108).
            self.writes_unlocked = false;
            self.connect(s);
        }
        true
    }

    fn save_query(&mut self, s: &Services, name: Option<String>) -> Result<(), String> {
        let root = s.workspace.read().root().to_path_buf();
        let (path, name, id) = match (&self.state.query_file, name) {
            (Some(rel), None) => {
                let p = root.join(rel);
                let h = read_saved(&p).map(|(h, _)| h).unwrap_or_default();
                let n = if h.name.is_empty() {
                    p.file_stem()
                        .map(|x| x.to_string_lossy().to_string())
                        .unwrap_or_default()
                } else {
                    h.name
                };
                let id = if h.id.is_empty() {
                    hs_core::new_id()
                } else {
                    h.id
                };
                (p, n, id)
            }
            (_, Some(n)) => {
                let dir = self.queries_dir(s);
                (
                    dir.join(format!("{}.sql", hs_core::storage::slug(&n))),
                    n,
                    hs_core::new_id(),
                )
            }
            (None, None) => return Err(s.t("db-save-needs-name")),
        };
        let header = QueryHeader {
            id,
            name,
            connection: self.state.conn_id.clone().unwrap_or_default(),
        };
        let text = format!(
            "{HEADER_PREFIX}{}\n{}",
            serde_json::to_string(&header).map_err(|e| e.to_string())?,
            self.doc().buf.text()
        );
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        std::fs::write(&path, text).map_err(|e| e.to_string())?;
        self.query_name = Some(header.name.clone());
        let rel = path
            .strip_prefix(&root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let name = header.name.clone();
        let d = self.doc_mut();
        d.buf.mark_saved();
        d.file = Some(rel.clone());
        d.name = Some(name);
        self.state.query_file = Some(rel);
        self.reload_saved(s);
        Ok(())
    }

    // ---- running ------------------------------------------------------------

    /// The text to run for `mode`: (text, its byte offset in the editor).
    fn pick_text(&self, mode: RunMode) -> Option<(String, usize)> {
        let text = self.doc().buf.text();
        let c = self.doc().cursors.primary();
        if c.has_selection() {
            let (a, b) = c.range();
            let (ba, bb) = (char_to_byte(&text, a), char_to_byte(&text, b));
            return Some((text[ba..bb].to_string(), ba));
        }
        if mode == RunMode::Script {
            return Some((text, 0));
        }
        let stmts = sql::split(&text, self.engine);
        let cursor = char_to_byte(&text, c.head);
        sql::statement_at(&stmts, cursor).map(|s| (s.text.clone(), s.start))
    }

    fn run(&mut self, mode: RunMode, s: &Services) {
        if self.shared.lock().running {
            self.shared
                .lock()
                .messages
                .push((false, s.t("db-still-running")));
            return;
        }
        if !self.ready() {
            return;
        }
        let Some((text, base)) = self.pick_text(mode) else {
            return;
        };
        let explain = match mode {
            RunMode::Explain => Some(false),
            RunMode::ExplainAnalyze => Some(true),
            _ => None,
        };
        self.run_text(&text, base, explain, None, s);
    }

    /// Classify, guard and send. `base` is the text's byte offset in the
    /// editor (for error marks); `usize::MAX` for statements not from it.
    fn run_text(
        &mut self,
        text: &str,
        base: usize,
        explain: Option<bool>,
        limit: Option<usize>,
        s: &Services,
    ) {
        let substituted = match s
            .environments
            .read()
            .substitute(text, self.env_id.as_deref(), &[])
        {
            Ok(t) => t,
            Err(missing) => {
                self.shared.lock().messages.push((
                    false,
                    s.i18n
                        .t_args("db-missing-vars", &[("names", &missing.join(", "))]),
                ));
                return;
            }
        };
        // Offsets are only meaningful while no variable changed the text.
        let base = if substituted == text {
            base
        } else {
            usize::MAX
        };
        if explain.is_some() && plan::explain_sql("", self.engine, false).is_none() {
            self.shared.lock().messages.push((
                false,
                s.i18n
                    .t_args("db-explain-unsupported", &[("engine", self.engine.label())]),
            ));
            return;
        }
        let stmts: Vec<RunStmt> = sql::split(&substituted, self.engine)
            .into_iter()
            .map(|st| {
                // ANALYZE runs the statement, so only a read gets it.
                let sql = match explain {
                    Some(analyze) => {
                        let read = sql::classify(&st.text, self.engine).class == Class::Read;
                        plan::explain_sql(&st.text, self.engine, analyze && read)
                            .unwrap_or_else(|| st.text.clone())
                    }
                    None => st.text.clone(),
                };
                RunStmt {
                    class: sql::classify(&sql, self.engine).class,
                    sql,
                    offset: base.saturating_add(st.start),
                }
            })
            .collect();
        self.popup = None;
        if stmts.is_empty() {
            return;
        }
        if self.refused(&stmts, s) {
            return;
        }
        let dangerous: Vec<(String, Class, Option<String>)> = stmts
            .iter()
            .filter(|st| st.class.is_dangerous() || (self.protected && st.class == Class::Ddl))
            .map(|st| {
                (
                    short_sql(&st.sql),
                    st.class,
                    sql::classify(&st.sql, self.engine).target,
                )
            })
            .collect();
        if !dangerous.is_empty() {
            let need = self.protected.then(|| {
                dangerous
                    .iter()
                    .find_map(|d| d.2.clone())
                    .unwrap_or_else(|| self.conn_name.clone())
            });
            self.dialog = Some(Dialog::Confirm {
                stmts,
                dangerous,
                need,
                typed: String::new(),
                limit,
            });
            return;
        }
        self.start_run(stmts, limit, s);
    }

    /// Refuse `stmts` when one of them writes and the tab is read-only
    /// now; `true` when they were refused. Asked when a run is asked for,
    /// and again when its question is answered: the environment can become
    /// protected while the question is open (BUG-0206).
    fn refused(&mut self, stmts: &[RunStmt], s: &Services) -> bool {
        let read_only = self.read_only_profile || (self.protected && !self.writes_unlocked);
        if read_only && let Some(bad) = stmts.iter().find(|st| !st.class.is_read_only()) {
            let why = if self.read_only_profile {
                "db-refused-read-only"
            } else {
                "db-refused-protected"
            };
            let msg = s.i18n.t_args(
                why,
                &[
                    ("class", &s.t(class_key(bad.class))),
                    ("env", &self.env_name),
                ],
            );
            let audit = self.audit(s);
            for st in stmts.iter().filter(|st| !st.class.is_read_only()) {
                let target = sql::classify(&st.sql, self.engine).target;
                audit.statement_refused(
                    &st.sql,
                    self.engine.quotes_names(),
                    &target.unwrap_or_default(),
                    &msg,
                );
            }
            let mut sh = self.shared.lock();
            sh.run_id += 1;
            sh.results = vec![ResultSet {
                sql: bad.sql.clone(),
                class: Some(bad.class),
                offset: bad.offset,
                error: Some(driver::DbError::msg(msg)),
                ..Default::default()
            }];
            return true;
        }
        false
    }

    /// The result panel shows the front tab's own results (FEAT-0096): when
    /// the front tab changes, the live results are put away with the tab
    /// that ran them and the new front tab's last results come back. A
    /// run still writing keeps the panel until it ends, so the user sees
    /// it finish wherever they are; the swap happens on the next frame.
    fn follow_front_tab(&mut self) {
        let front = self.doc().uid;
        if front == self.results_doc || self.shared.lock().running {
            return;
        }
        let live = Stash {
            results: std::mem::take(&mut self.shared.lock().results),
            active: self.active_result,
            grids: std::mem::take(&mut self.grids),
            edits: std::mem::take(&mut self.edits),
            not_editable: std::mem::take(&mut self.not_editable),
            plan_raw: self.plan_raw,
        };
        let back = switch_stash(&mut self.stashes, live, self.results_doc, front);
        {
            let mut sh = self.shared.lock();
            sh.results = back.results;
            // A fresh run id, so the grids' egui ids and the plan cache
            // never collide with the run that was just put away; and
            // seen, so the frame does not reset what was just restored.
            sh.run_id += 1;
            self.seen_run = sh.run_id;
        }
        self.active_result = back.active;
        self.grids = back.grids;
        self.edits = back.edits;
        self.not_editable = back.not_editable;
        self.plan_raw = back.plan_raw;
        self.plans.clear();
        self.results_doc = front;
    }

    /// What this tab's writes are recorded with (docs/06, the audit log).
    fn audit(&self, s: &Services) -> hs_core::audit::Scope {
        s.audit_scope("db", self.state.conn_id.as_deref().unwrap_or_default())
    }

    fn start_run(&mut self, stmts: Vec<RunStmt>, limit: Option<usize>, s: &Services) {
        // The run belongs to the tab it was started from (FEAT-0096);
        // whatever the panel held before is that tab's old run, replaced.
        self.results_doc = self.doc().uid;
        self.stashes.remove(&self.results_doc);
        let limit = limit.or((self.state.limit > 0).then_some(self.state.limit));
        let timeout =
            (self.state.timeout_secs > 0).then(|| Duration::from_secs(self.state.timeout_secs));
        {
            let mut sh = self.shared.lock();
            sh.run_id += 1;
            sh.running = true;
            sh.results = stmts
                .iter()
                .map(|st| ResultSet {
                    sql: st.sql.clone(),
                    class: Some(st.class),
                    offset: st.offset,
                    limit,
                    ..Default::default()
                })
                .collect();
        }
        self.doc_mut().view.error_ranges.clear();
        let begin_first = self.state.manual_tx;
        let ended = runner::Ended {
            jobs: s.jobs.clone(),
            tab: self.tab_id,
            title: s
                .i18n
                .t_args("db-run-title", &[("conn", self.conn_name.as_str())]),
        };
        if !self.send(
            Cmd::Run {
                stmts,
                limit,
                timeout,
                begin_first,
                audit: self.audit(s),
                ended,
            },
            s,
        ) {
            self.shared.lock().running = false;
        }
    }

    fn cancel(&self) {
        let c = self.shared.lock().canceller.clone();
        if let Some(c) = c {
            c();
        }
    }

    fn control(&mut self, sql: &str, s: &Services) {
        if self.shared.lock().running {
            return;
        }
        self.shared.lock().running = true;
        if !self.send(Cmd::Control(sql.into(), self.audit(s)), s) {
            self.shared.lock().running = false;
        }
    }

    fn fetch_more(&mut self, index: usize, s: &Services) {
        let (sql, class, offset, have) = {
            let sh = self.shared.lock();
            let Some(r) = sh.results.get(index) else {
                return;
            };
            (r.sql.clone(), r.class, r.offset, r.rows.len())
        };
        if class != Some(Class::Read) {
            return;
        }
        self.start_run(
            vec![RunStmt {
                sql,
                class: Class::Read,
                offset,
            }],
            Some(have + MORE),
            s,
        );
    }

    /// Qualified, quoted name of a tree object.
    fn qualified(&self, schema: &str, name: &str) -> String {
        let q = |x: &str| sql::quote_ident(x, self.engine);
        let default = self
            .engine
            .fixed_default_schema()
            .is_some_and(|d| d == schema);
        if default || schema.is_empty() {
            q(name)
        } else {
            format!("{}.{}", q(schema), q(name))
        }
    }

    fn insert_text(&mut self, text: &str) {
        // Text lands in the query tab, so that tab comes to the front -
        // history, templates and snippets alike (BUG-0047).
        self.active_designer = None;
        let at = self.doc().buf.len_chars();
        let prefix = if self.doc().buf.text().trim().is_empty() {
            ""
        } else {
            "\n\n"
        };
        let d = self.doc_mut();
        d.cursors.set_single(Cursor::at(at));
        d.view.insert_at_cursors(
            &mut d.buf,
            &mut d.cursors,
            &format!("{prefix}{text}"),
            EditKind::Other,
        );
        d.view.scroll_to_cursor();
    }

    fn export(&mut self, index: usize, format: Format, s: &Services) {
        let (sql, columns) = {
            let sh = self.shared.lock();
            let Some(r) = sh.results.get(index) else {
                return;
            };
            (r.sql.clone(), r.columns.clone())
        };
        let _ = columns;
        let Some(cfg) = self.resolved_cfg(s) else {
            return;
        };
        let name = format!("result.{}", format.extension());
        self.file_ask.ask(
            DbAsk::Export {
                format,
                sql,
                cfg: Box::pin(cfg),
            },
            || {
                hs_core::file_dialog::Dialog::new()
                    .set_file_name(name)
                    .save_file()
            },
        );
    }

    /// What a native file dialog answered, with what it was asked for
    /// (BUG-0098): taken at the start of a frame.
    fn take_file_answer(&mut self, cx: &mut ToolContext) {
        let Some((ask, path)) = self.file_ask.take_one() else {
            return;
        };
        let s = cx.services;
        match ask {
            DbAsk::Export { format, sql, cfg } => {
                let table =
                    export::source_table(&sql, self.engine).unwrap_or_else(|| "exported".into());
                self.export_job(s, path, format, sql, table, cfg);
            }
            DbAsk::Erd { svg } => {
                self.erd_saving = Some(write_cell(&s.runtime, path, svg.into_bytes()));
            }
            DbAsk::Import { schema, name } => self.import_from(&schema, &name, path, s),
        }
    }

    fn export_job(
        &self,
        s: &Services,
        path: PathBuf,
        format: Format,
        sql: String,
        table: String,
        cfg: impl std::future::Future<Output = Result<ConnectConfig, String>> + Send + 'static,
    ) {
        let engine = self.engine;
        let shared = self.shared.clone();
        let done_msg = s
            .i18n
            .t_args("db-exported", &[("path", &path.to_string_lossy())]);
        let title = format!(
            "Export {}",
            path.file_name().unwrap_or_default().to_string_lossy()
        );
        s.jobs.spawn(title, "db", move |h| async move {
            let cfg = cfg.await?;
            if format == Format::Xlsx {
                let h2 = h.clone();
                let mut sink = export::XlsxSink::new(Box::new(move |n| {
                    h2.set_message(format!("{n} rows"));
                    !h2.is_cancelled()
                }));
                let r = runner::export_all(cfg, sql, &mut sink).await;
                r.map_err(|e| e.to_string())?;
                let n = sink.finish(&path)?;
                shared
                    .lock()
                    .messages
                    .push((true, format!("{done_msg} ({n} rows)")));
                return Ok(());
            }
            let file = std::fs::File::create(&path).map_err(|e| e.to_string())?;
            let h2 = h.clone();
            let mut sink = export::FileSink {
                out: std::io::BufWriter::new(file),
                format,
                engine,
                table,
                columns: Vec::new(),
                written: 0,
                error: None,
                progress: Box::new(move |n| {
                    h2.set_message(format!("{n} rows"));
                    !h2.is_cancelled()
                }),
            };
            let r = runner::export_all(cfg, sql, &mut sink).await;
            let n = sink.finish().map_err(|e| e.to_string())?;
            r.map_err(|e| e.to_string())?;
            shared
                .lock()
                .messages
                .push((true, format!("{done_msg} ({n} rows)")));
            Ok(())
        });
    }

    // ---- completion ---------------------------------------------------------

    fn update_completion(&mut self, force: bool) {
        let text = self.doc().buf.text();
        let cursor = char_to_byte(&text, self.doc().cursors.primary().head);
        let before = &text[..cursor];
        let last = before.chars().last();
        let word_len = before
            .chars()
            .rev()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .count();
        if !force && last != Some('.') && word_len < 2 {
            self.popup = None;
            return;
        }
        let catalog = self.shared.lock().catalog.clone().unwrap_or_default();
        let stmts = sql::split(&text, self.engine);
        let (stmt_text, base) = match stmts.iter().find(|s| cursor >= s.start && cursor <= s.end) {
            Some(s) => (s.text.as_str(), s.start),
            None => {
                // Between statements: complete against the text since the
                // last statement ended.
                let start = stmts
                    .iter()
                    .rev()
                    .find(|s| s.end <= cursor)
                    .map(|s| s.end)
                    .unwrap_or(0);
                (&text[start..cursor], start)
            }
        };
        let c = complete::complete(stmt_text, cursor - base, self.engine, &catalog);
        if c.items.is_empty() {
            self.popup = None;
        } else {
            let selected = self
                .popup
                .as_ref()
                .map(|p| p.selected.min(c.items.len() - 1))
                .unwrap_or(0);
            self.popup = Some(Popup {
                completion: c,
                base,
                selected,
            });
        }
    }

    fn accept_completion(&mut self) {
        let Some(p) = self.popup.take() else { return };
        let Some(item) = p.completion.items.get(p.selected) else {
            return;
        };
        let text = self.doc().buf.text();
        let a = byte_to_char(&text, p.base + p.completion.start);
        let b = byte_to_char(&text, p.base + p.completion.end);
        let d = self.doc_mut();
        d.cursors.set_single(Cursor {
            head: b,
            anchor: a,
            goal_col: None,
        });
        d.view
            .insert_at_cursors(&mut d.buf, &mut d.cursors, &item.insert, EditKind::Other);
    }

    /// Keys the open completion popup takes before the editor sees them.
    fn completion_keys(&mut self, ui: &mut egui::Ui) {
        if self.popup.is_none() {
            return;
        }
        let n = self
            .popup
            .as_ref()
            .map(|p| p.completion.items.len())
            .unwrap_or(0);
        let (down, up, accept, close) = ui.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
                i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)
                    || i.consume_key(egui::Modifiers::NONE, egui::Key::Tab),
                i.consume_key(egui::Modifiers::NONE, egui::Key::Escape),
            )
        });
        if let Some(p) = &mut self.popup {
            if down {
                p.selected = (p.selected + 1) % n.max(1);
            }
            if up {
                p.selected = (p.selected + n.max(1) - 1) % n.max(1);
            }
        }
        if accept {
            self.accept_completion();
        }
        if close {
            self.popup = None;
            // egui drops focus on Escape before the tool sees the key; the
            // Escape only meant "close the list", so keep typing here.
            ui.memory_mut(|m| m.request_focus(self.doc().view.id));
        }
    }

    fn completion_popup(&mut self, ui: &mut egui::Ui, theme: &Theme, material: bool) {
        let (Some(p), Some(rect)) = (&self.popup, self.doc().view.cursor_rect) else {
            return;
        };
        let mut clicked = None;
        egui::Area::new(self.doc().view.id.with("completion"))
            .order(egui::Order::Foreground)
            .fixed_pos(rect.left_bottom() + egui::vec2(0.0, 2.0))
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_min_width(260.0);
                    egui::ScrollArea::vertical()
                        .max_height(220.0)
                        .show(ui, |ui| {
                            for (i, it) in p.completion.items.iter().enumerate() {
                                let (icon, kind) = match it.kind {
                                    complete::Kind::Column => (ph::COLUMNS, Some("column")),
                                    complete::Kind::Table => (ph::TABLE, Some("table")),
                                    complete::Kind::Keyword => (ph::TEXT_AA, None),
                                };
                                // Material icons on: the column / table picture
                                // the schema tree wears; keywords keep the glyph.
                                let picture = kind
                                    .filter(|_| material)
                                    .and_then(hs_ui::fileicons::for_kind);
                                let r = ui.horizontal(|ui| {
                                    let r = match picture {
                                        Some(src) => hs_ui::form::add_selectable(
                                            ui,
                                            egui::Button::selectable(
                                                i == p.selected,
                                                (
                                                    egui::Image::new(src)
                                                        .fit_to_exact_size(egui::Vec2::splat(14.0)),
                                                    it.label.as_str(),
                                                ),
                                            ),
                                        ),
                                        None => hs_ui::form::selectable_label(
                                            ui,
                                            i == p.selected,
                                            format!("{icon} {}", it.label),
                                        ),
                                    };
                                    if !it.detail.is_empty() {
                                        ui.label(
                                            egui::RichText::new(&it.detail)
                                                .small()
                                                .color(theme.text_muted),
                                        );
                                    }
                                    r
                                });
                                if i == p.selected {
                                    r.inner.scroll_to_me(None);
                                }
                                if r.inner.clicked() {
                                    clicked = Some(i);
                                }
                            }
                        });
                });
            });
        if let Some(i) = clicked {
            if let Some(p) = &mut self.popup {
                p.selected = i;
            }
            self.accept_completion();
        }
    }

    // ---- frame pieces ---------------------------------------------------------

    fn drain(&mut self, cx: &mut ToolContext) {
        let s = cx.services;
        self.follow_front_tab();
        if let Some(saved) = self.saved_reading.as_ref().and_then(|r| r.take()) {
            self.saved = saved;
            self.saved_reading = None;
        }
        if let Some(written) = self.cell_saving.as_ref().and_then(|w| w.take()) {
            self.cell_saving = None;
            match written {
                Ok(path) => cx.toast(
                    ToastLevel::Success,
                    s.i18n
                        .t_args("db-cell-saved", &[("path", &path.display().to_string())]),
                ),
                Err(e) => cx.toast(ToastLevel::Error, e),
            }
        }
        if let Some(written) = self.erd_saving.as_ref().and_then(|w| w.take()) {
            self.erd_saving = None;
            match written {
                Ok(path) => cx.toast(
                    ToastLevel::Success,
                    s.i18n
                        .t_args("db-erd-exported", &[("path", &path.to_string_lossy())]),
                ),
                Err(e) => cx.toast(ToastLevel::Error, e),
            }
        }
        let (messages, history_changed, run_id, catalog) = {
            let mut sh = self.shared.lock();
            (
                std::mem::take(&mut sh.messages),
                std::mem::take(&mut sh.history_changed),
                sh.run_id,
                (!self.catalog_cached).then(|| sh.catalog.clone()).flatten(),
            )
        };
        for (ok, m) in messages {
            let text = match (ok, m.as_str()) {
                (true, "COMMIT") => s.t("db-committed"),
                (true, "ROLLBACK") => s.t("db-rolled-back"),
                _ => m,
            };
            cx.toast(
                if ok {
                    ToastLevel::Success
                } else {
                    ToastLevel::Error
                },
                text,
            );
        }
        if run_id != self.seen_run {
            self.seen_run = run_id;
            self.active_result = 0;
            self.grids.clear();
            self.charts.clear();
            if let Some(p) = self.pins.get_mut(&self.results_doc) {
                p.here = None;
            }
            self.edits.clear();
            self.not_editable.clear();
            self.plans.retain(|(run, _), _| *run == run_id);
            self.plan_raw = false;
        }
        if history_changed {
            // A run that created, dropped or altered something refreshes
            // the schema list and completion, so the new table is there
            // without pressing Refresh (FEAT-0068).
            let engine = self.engine;
            let changed = self.shared.lock().results.iter().any(|r| {
                !r.running
                    && !r.skipped
                    && r.error.is_none()
                    && sql::changes_catalog(&r.sql, engine)
            });
            if changed && self.ready() {
                self.refresh_schema(s);
            }
            self.reload_history(s);
            self.mark_errors();
            // A finished run shows the statement that failed, if one did.
            if let Some(i) = self
                .shared
                .lock()
                .results
                .iter()
                .position(|r| r.error.is_some())
            {
                self.active_result = i;
            }
        }
        if let Some(c) = catalog
            && self.ready()
            && let Some(f) = self.catalog_cache_file(s)
        {
            self.catalog_cached = true;
            s.runtime.spawn_blocking(move || {
                if let Some(d) = f.parent() {
                    let _ = std::fs::create_dir_all(d);
                }
                let _ = std::fs::write(f, serde_json::to_string(&*c).unwrap_or_default());
            });
        }
    }

    /// Underline the failing statement's error position in the editor.
    fn mark_errors(&mut self) {
        let text = self.doc().buf.text();
        // Worked out first and written after: the results are behind a lock
        // and the editor is behind `self`, and holding both at once is a
        // borrow the compiler is right to refuse.
        let mut ranges = Vec::new();
        let sh = self.shared.lock();
        for r in &sh.results {
            // Only where the server says where (a cancel or a lost
            // connection is not the text's fault).
            let Some(e) = r.error.as_ref().filter(|e| e.position.is_some()) else {
                continue;
            };
            if r.offset == usize::MAX || r.offset >= text.len() {
                continue;
            }
            let start = r.offset + e.position.unwrap_or(0);
            let end = match e.position {
                Some(_) => text[start.min(text.len())..]
                    .char_indices()
                    .find(|(_, c)| c.is_whitespace() || *c == ',' || *c == ';' || *c == ')')
                    .map(|(i, _)| start + i.max(1))
                    .unwrap_or(text.len()),
                None => r.offset + r.sql.len(),
            };
            ranges.push((
                byte_to_char(&text, start),
                byte_to_char(&text, end.min(text.len())),
            ));
        }
        drop(sh);
        self.doc_mut().view.error_ranges = ranges;
    }

    fn results_panel(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext, theme: &Theme) {
        let s = cx.services;
        let (count, running) = {
            let sh = self.shared.lock();
            (sh.results.len(), sh.running)
        };
        if count == 0 {
            ui.add_space(8.0);
            let hint = if self.ready() {
                s.t("db-results-empty")
            } else {
                String::new()
            };
            if !hint.is_empty() {
                form::note(ui, theme, ph::LIGHTBULB, &hint);
            }
            return;
        }
        if self.grids.len() != count {
            self.grids.resize_with(count, GridState::default);
        }
        // Tabs: one per statement, then Messages.
        let messages_tab = count;
        ui.horizontal_wrapped(|ui| {
            // Air before the first tab, and a rule between the results
            // and Messages (CR-0032).
            ui.add_space(form::PANE_GAP);
            let sh = self.shared.lock();
            for (i, r) in sh.results.iter().enumerate() {
                let (icon, color) = if r.running {
                    (ph::SPINNER_GAP, theme.accent)
                } else if r.error.is_some() {
                    (ph::X_CIRCLE, theme.error)
                } else if r.skipped || r.summary.is_none() {
                    (ph::MINUS_CIRCLE, theme.text_muted)
                } else {
                    (ph::CHECK_CIRCLE, theme.success)
                };
                let detail = match &r.summary {
                    Some(sm) if sm.has_result => s.i18n.t_args(
                        "db-tab-rows",
                        &[
                            ("rows", &r.rows.len().to_string()),
                            ("ms", &sm.elapsed.as_millis().to_string()),
                        ],
                    ),
                    Some(sm) => s.i18n.t_args(
                        "db-tab-affected",
                        &[
                            ("rows", &sm.rows_affected.unwrap_or(0).to_string()),
                            ("ms", &sm.elapsed.as_millis().to_string()),
                        ],
                    ),
                    None if r.running && !r.rows.is_empty() => format!("{} …", r.rows.len()),
                    None if r.running => "…".into(),
                    None => String::new(),
                };
                let name = s.i18n.t_args("db-result-n", &[("n", &(i + 1).to_string())]);
                let label = egui::RichText::new(if detail.is_empty() {
                    format!("{icon} {name}")
                } else {
                    format!("{icon} {name} · {detail}")
                })
                .color(if i == self.active_result {
                    theme.text
                } else {
                    color
                });
                // Framed in every state: a frameless tab is invisible
                // until hovered and then sprouts a box, which reads as the
                // button growing (CR-0026).
                let r = form::selectable_button(ui, i == self.active_result, label)
                    .tip(short_sql(&r.sql));
                if r.clicked() {
                    self.active_result = i;
                }
            }
            ui.add_space(form::PANE_GAP);
            ui.separator();
            ui.add_space(form::PANE_GAP);
            if form::selectable_button(
                ui,
                self.active_result == messages_tab,
                format!("{} {}", ph::CHAT_TEXT, s.t("db-messages")),
            )
            .clicked()
            {
                self.active_result = messages_tab;
            }
            if running {
                ui.add_space(8.0);
                ui.spinner();
            }
        });
        ui.separator();
        if self.active_result >= count {
            self.messages(ui, s, theme);
            return;
        }
        let i = self.active_result;
        let (error, has_result, skipped, running_this) = {
            let sh = self.shared.lock();
            let r = &sh.results[i];
            (
                r.error.clone(),
                r.summary.as_ref().is_some_and(|x| x.has_result) || !r.columns.is_empty(),
                r.skipped,
                r.running,
            )
        };
        if let Some(e) = error {
            ui.add_space(4.0);
            ui.colored_label(theme.error, format!("{} {}", ph::X_CIRCLE, e));
            ui.add_space(4.0);
            let sql = self.shared.lock().results[i].sql.clone();
            ui.label(
                egui::RichText::new(short_sql(&sql))
                    .monospace()
                    .color(theme.text_muted),
            );
            return;
        }
        if skipped {
            form::note(ui, theme, ph::INFO, &s.t("db-skipped"));
            return;
        }
        if !has_result {
            let sh = self.shared.lock();
            let r = &sh.results[i];
            match &r.summary {
                Some(sm) => {
                    ui.add_space(6.0);
                    ui.label(s.i18n.t_args(
                        "db-affected",
                        &[
                            ("rows", &sm.rows_affected.unwrap_or(0).to_string()),
                            ("ms", &sm.elapsed.as_millis().to_string()),
                        ],
                    ));
                    if let Some(m) = &sm.message {
                        ui.label(egui::RichText::new(m).color(theme.text_muted));
                    }
                }
                None if running_this => {
                    ui.spinner();
                }
                None => {}
            }
            return;
        }
        // An EXPLAIN result is a plan tree (docs/tools/database.md §10),
        // the raw rows a toggle away.
        let is_plan = plan::is_explain(&self.shared.lock().results[i].sql);
        if is_plan {
            self.plan_toggle(ui, s);
            if !self.plan_raw && self.plan_view(ui, i, s, theme) {
                return;
            }
        }
        self.ensure_editable(i, s);
        let pending = self.edits.get(&i).map_or(0, |e| e.len());
        // Footer first (bottom-up) so the grid takes the rest.
        let footer_h = if pending > 0 { 58.0 } else { 30.0 } + form::PANE_GAP;
        let grid_h = (ui.available_height() - footer_h).max(60.0);
        let labels = grid::Labels {
            null: "NULL",
            copy_cell: &s.t("db-copy-cell"),
            copy_row: &s.t("db-copy-row"),
            view_cell: &s.t("db-view-cell"),
            filter_value: &s.t("db-filter-value"),
            edit_cell: &s.t("db-edit-cell"),
            set_null: &s.t("db-edit-set-null"),
            delete_row: &s.t("db-edit-delete-row"),
            revert_row: &s.t("db-edit-revert-row"),
            empty: &s.t("db-results-no-rows"),
        };
        let mut menu = None;
        let mut open_cell = None;
        let mut edit_cell = None;
        let mut dragged = None;
        let mut pin_ask = None;
        let shown;
        let total;
        {
            let sh = self.shared.lock();
            let r = &sh.results[i];
            let state = &mut self.grids[i];
            let edits = self.edits.get(&i);
            let order = grid::order(&r.rows, state);
            shown = order.len();
            total = r.rows.len();
            ui.allocate_ui(egui::vec2(ui.available_width(), grid_h), |ui| {
                let pin = self.pins.get_mut(&self.results_doc);
                if let Some(pin) = pin.filter(|p| p.comparing && p.here != Some(i)) {
                    ui.set_min_height(grid_h);
                    let known = edits.map(|e| e.target.key_cols.as_slice());
                    pin_ask =
                        form::pane(ui, |ui| pin.show(ui, s, theme, self.seen_run, i, r, known));
                    return;
                }
                if let Some(chart) = self.charts.get_mut(&i).filter(|c| c.on) {
                    ui.set_min_height(grid_h);
                    let (filter, sort) = (&state.filter, state.sort);
                    chart.show(ui, s, theme, &r.columns, &r.rows, &order, filter, sort);
                    return;
                }
                let resp = grid::show(
                    ui,
                    egui::Id::new(("db-grid", self.seen_run, i)),
                    theme,
                    &r.columns,
                    &r.rows,
                    state,
                    &labels,
                    &order,
                    edits,
                );
                menu = resp.menu;
                open_cell = resp.open_cell;
                edit_cell = resp.edit_cell;
                dragged = resp.dragged;
            });
        }
        match pin_ask {
            Some(pin::Ask::Unpin) => {
                self.pins.remove(&self.results_doc);
            }
            Some(pin::Ask::PinThis) => self.pin_result(i, cx),
            None => {}
        }
        if let Some((label, item)) = dragged.and_then(|d| self.drag_item(i, d, s)) {
            hs_ui::drops::start(ui.ctx(), label, item);
        }
        if let Some((row, col)) = open_cell {
            // A double-click on an editable result opens the cell for
            // editing, as Edit Cell in the menu does (FEAT-0096); on a
            // result that cannot be edited it opens the viewer as before.
            if self.edits.contains_key(&i) {
                self.begin_edit(i, row, col);
            } else {
                self.open_cell(i, row, col, s);
            }
        }
        if let Some((row, col)) = edit_cell {
            self.begin_edit(i, row, col);
        }
        if pending > 0 {
            self.edit_bar(ui, i, s, theme);
        }
        if let Some((what, row, col)) = menu {
            self.grid_menu(ui, what, i, row, col, s);
        }
        // Footer. Laid out from the right, so a pane too narrow for the
        // whole row gives up the row count — which the grid also shows —
        // rather than slicing Export in half against the clip edge, which
        // is what a plain left-to-right row did once the AI assistant took
        // its 390 px. Wrapping is not the answer either: `footer_h` below
        // reserves one row, so a wrapped second row falls off the bottom.
        // Owner's report, 2026-10-17.
        let (limited, class) = {
            let sh = self.shared.lock();
            let r = &sh.results[i];
            (r.summary.as_ref().is_some_and(|x| x.limited), r.class)
        };
        ui.add_space(form::PANE_GAP);
        hs_ui::form::centred_row(ui, |ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // Air at both ends of the footer (CR-0032).
                ui.add_space(form::PANE_GAP);
                ui.menu_button(format!("{} {}", ph::EXPORT, s.t("db-export")), |ui| {
                    for f in [
                        Format::Csv,
                        Format::Xlsx,
                        Format::Json,
                        Format::Insert,
                        Format::Markdown,
                        Format::Tsv,
                    ] {
                        if ui
                            .button(format!("{} {}", f.glyph(), s.t(f.label_key())))
                            .clicked()
                        {
                            ui.close();
                            self.export(i, f, s);
                        }
                    }
                });
                ui.menu_button(format!("{} {}", ph::COPY, s.t("db-copy-as")), |ui| {
                    for f in Format::ALL {
                        if ui
                            .button(format!("{} {}", f.glyph(), s.t(f.label_key())))
                            .clicked()
                        {
                            let text = self.render_result(i, f);
                            ui.ctx().copy_text(text);
                            ui.close();
                        }
                    }
                });
                let text = format!("{} {}", ph::CHART_BAR, s.t("db-chart"));
                form::toggle_button(ui, &mut self.charts.entry(i).or_default().on, &text)
                    .tip(s.t("db-chart-tip"));
                self.pin_button(ui, i, running, cx);
                ui.separator();
                // The filter gives up its width before anything else,
                // down to a box still worth typing in.
                let filter_w = (ui.available_width() - 140.0).clamp(70.0, 160.0);
                ui.add(
                    hs_ui::form::line_edit(&mut self.grids[i].filter)
                        .hint_text(s.t("db-grid-filter"))
                        .desired_width(filter_w),
                );
                ui.label(hs_ui::icons::SEARCH);
                ui.separator();
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add_space(form::PANE_GAP);
                    let mut text = s
                        .i18n
                        .t_args("db-rows-count", &[("rows", &total.to_string())]);
                    if shown != total {
                        text = s.i18n.t_args(
                            "db-rows-filtered",
                            &[("shown", &shown.to_string()), ("rows", &total.to_string())],
                        );
                    }
                    if limited {
                        text.push_str(&format!(" · {}", s.t("db-limited")));
                    }
                    if self.edits.contains_key(&i) {
                        text.push_str(&format!(" · {}", s.t("db-edit-editable")));
                    }
                    ui.add(
                        egui::Label::new(egui::RichText::new(text).color(theme.text_muted))
                            .truncate(),
                    );
                    if limited
                        && class == Some(Class::Read)
                        && !running
                        && ui
                            .button(format!("{} {}", ph::ARROW_DOWN, s.t("db-fetch-more")))
                            .clicked()
                    {
                        self.fetch_more(i, s);
                    }
                });
            });
        });
    }

    /// Pin, or against a pinned result Compare to Pinned (FEAT-0243).
    fn pin_button(&mut self, ui: &mut egui::Ui, i: usize, running: bool, cx: &mut ToolContext) {
        let s = cx.services;
        let (icon, label, tip, on) = match self.pins.get(&self.results_doc) {
            None => (ph::PUSH_PIN, "db-pin", "db-pin-tip", false),
            Some(p) if p.here == Some(i) => (ph::PUSH_PIN, "db-pinned", "db-pinned-tip", true),
            Some(p) => (
                ph::GIT_DIFF,
                "db-compare-pinned",
                "db-compare-pinned-tip",
                p.comparing,
            ),
        };
        let text = egui::RichText::new(format!("{icon} {}", s.t(label)));
        let r = ui.add_enabled(!running, |ui: &mut egui::Ui| {
            form::selectable_button(ui, on, text)
        });
        if !r.tip(s.t(tip)).clicked() {
            return;
        }
        match self.pins.get_mut(&self.results_doc) {
            None => self.pin_result(i, cx),
            Some(p) if p.here == Some(i) => {
                self.pins.remove(&self.results_doc);
            }
            Some(p) => p.comparing = !p.comparing,
        }
    }

    /// Keep result `i` beside this query tab's later runs, in place of any
    /// pinned before it.
    fn pin_result(&mut self, i: usize, cx: &mut ToolContext) {
        let pinned = match self.shared.lock().results.get(i) {
            Some(r) if !r.running && r.error.is_none() && !r.columns.is_empty() => {
                pin::Pinned::new(r, i)
            }
            _ => return,
        };
        match pinned {
            Some(p) => {
                self.pins.insert(self.results_doc, p);
            }
            None => cx.toast(
                ToastLevel::Error,
                cx.services
                    .i18n
                    .t_args("db-pin-too-large", &[("most", &pin::MOST.to_string())]),
            ),
        }
    }

    fn render_result(&self, i: usize, f: Format) -> String {
        let sh = self.shared.lock();
        let r = &sh.results[i];
        let mut st = self.grids.get(i).cloned().unwrap_or_default();
        let order = grid::order(&r.rows, &mut st);
        let rows: Vec<&driver::Row> = order.iter().map(|&k| &r.rows[k]).collect();
        let table = export::source_table(&r.sql, self.engine).unwrap_or_else(|| "exported".into());
        export::render(f, &r.columns, &rows, self.engine, &table)
    }

    /// What a drag out of result `i` carries, and its name: a cell's
    /// value, a row as a JSON object, or the rows shown as a JSON list.
    fn drag_item(&self, i: usize, what: GridDrag, s: &Services) -> Option<(String, DragItem)> {
        if what == GridDrag::All {
            let body = self.render_result(i, Format::Json);
            return Some((s.t("db-drag-rows"), DragItem::Text { body, json: true }));
        }
        let sh = self.shared.lock();
        let r = sh.results.get(i)?;
        match what {
            GridDrag::Cell(row, col) => {
                let body = match r.rows.get(row)?.get(col)? {
                    Value::Null => String::new(),
                    v => v.display(),
                };
                let json = body.trim_start().starts_with(['{', '['])
                    && serde_json::from_str::<serde_json::Value>(&body).is_ok();
                let label = r.columns.get(col)?.name.clone();
                Some((label, DragItem::Text { body, json }))
            }
            GridDrag::Row(row) => {
                let list = export::render(
                    Format::Json,
                    &r.columns,
                    &[r.rows.get(row)?],
                    self.engine,
                    "",
                );
                // One row is an object, not a list of one.
                let body = list
                    .trim()
                    .strip_prefix('[')
                    .and_then(|x| x.strip_suffix(']'))
                    .map(|x| x.trim().to_string())?;
                let label = s
                    .i18n
                    .t_args("db-drag-row", &[("n", &(row + 1).to_string())]);
                Some((label, DragItem::Text { body, json: true }))
            }
            GridDrag::All => None,
        }
    }

    fn open_cell(&mut self, i: usize, row: usize, col: usize, s: &Services) {
        let sh = self.shared.lock();
        let r = &sh.results[i];
        let (Some(v), Some(c)) = (r.rows.get(row).and_then(|x| x.get(col)), r.columns.get(col))
        else {
            return;
        };
        let mut bytes = None;
        let mut sniffed = None;
        let mut image_size = None;
        let text = match v {
            Value::Null => "NULL".to_string(),
            // A JSON or XML column is laid out to be read. The text is
            // re-indented, never re-serialised, so the column's key order
            // and its numbers survive.
            Value::Text(t) => hs_core::fmt::pretty_auto(t).unwrap_or_else(|| t.clone()),
            Value::Bytes(b) => {
                // A picture is shown as a picture, text as text, a document
                // is named and offered as a file; the rest is a hex dump.
                let sn = hs_core::sniff::sniff(b);
                let shown = match sn.kind {
                    hs_core::sniff::Kind::Text => {
                        let text = String::from_utf8_lossy(b).into_owned();
                        hs_core::fmt::pretty_auto(&text).unwrap_or(text)
                    }
                    _ => hs_core::sniff::hex_dump(b, 4096),
                };
                if sn.kind == hs_core::sniff::Kind::Image && b.len() <= 64 * 1024 * 1024 {
                    image_size = image::load_from_memory(b)
                        .ok()
                        .map(|img| (img.width(), img.height()));
                }
                sniffed = Some(sn);
                bytes = Some(b.clone());
                shown
            }
            other => other.display(),
        };
        let title = if c.type_name.is_empty() {
            c.name.clone()
        } else {
            format!("{} · {}", c.name, c.type_name)
        };
        let _ = s;
        drop(sh);
        self.dialog = Some(Dialog::Cell {
            title,
            text,
            bytes,
            sniffed,
            image_size,
        });
    }

    fn grid_menu(
        &mut self,
        ui: &mut egui::Ui,
        what: GridMenu,
        i: usize,
        row: usize,
        col: usize,
        s: &Services,
    ) {
        match what {
            GridMenu::CopyCell => {
                let sh = self.shared.lock();
                if let Some(v) = sh.results[i].rows.get(row).and_then(|x| x.get(col)) {
                    ui.ctx().copy_text(match v {
                        Value::Null => String::new(),
                        other => other.display(),
                    });
                }
            }
            GridMenu::CopyRow => {
                let sh = self.shared.lock();
                let r = &sh.results[i];
                if let Some(x) = r.rows.get(row) {
                    let text = export::render(Format::Tsv, &r.columns, &[x], self.engine, "");
                    // Without the header line.
                    ui.ctx()
                        .copy_text(text.split_once('\n').map(|x| x.1).unwrap_or("").to_string());
                }
            }
            GridMenu::ViewCell => self.open_cell(i, row, col, s),
            GridMenu::EditCell => self.begin_edit(i, row, col),
            GridMenu::SetNull => self.apply_cell_edit(i, row, col, "", true),
            GridMenu::DeleteRow => {
                if let Some(e) = self.edits.get_mut(&i) {
                    e.delete(row);
                }
            }
            GridMenu::RevertRow => {
                if let Some(e) = self.edits.get_mut(&i) {
                    e.discard_row(row);
                }
            }
            GridMenu::FilterByValue => {
                let v = self.shared.lock().results[i]
                    .rows
                    .get(row)
                    .and_then(|x| x.get(col))
                    .map(|v| {
                        if v.is_null() {
                            "null".into()
                        } else {
                            v.display()
                        }
                    });
                if let Some(v) = v
                    && let Some(g) = self.grids.get_mut(i)
                {
                    g.filter = v;
                }
            }
        }
    }

    /// One card per statement: the statement, a rule, then what became
    /// of it; the list keeps air from the pane's edge (CR-0032).
    fn messages(&self, ui: &mut egui::Ui, s: &Services, theme: &Theme) {
        let sh = self.shared.lock();
        ui.add_space(form::PANE_GAP);
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (i, r) in sh.results.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.add_space(form::PANE_GAP);
                        egui::Frame::new()
                            .fill(theme.panel_bg)
                            .stroke(egui::Stroke::new(1.0, theme.border))
                            .corner_radius(egui::CornerRadius::same(6))
                            .inner_margin(egui::Margin::symmetric(10, 8))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width() - form::PANE_GAP);
                                self.message_card(ui, s, theme, i, r);
                            });
                    });
                    ui.add_space(form::PANE_GAP);
                }
            });
    }

    /// The inside of one Messages card.
    fn message_card(
        &self,
        ui: &mut egui::Ui,
        s: &Services,
        theme: &Theme,
        i: usize,
        r: &runner::ResultSet,
    ) {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(format!("{}.", i + 1)).color(theme.text_muted));
            ui.label(egui::RichText::new(short_sql(&r.sql)).monospace());
        });
        ui.add_space(6.0);
        ui.separator();
        ui.add_space(6.0);
        let line = if let Some(e) = &r.error {
            egui::RichText::new(e.to_string()).color(theme.error)
        } else if r.skipped {
            egui::RichText::new(s.t("db-skipped")).color(theme.text_muted)
        } else if let Some(sm) = &r.summary {
            let mut t = if sm.has_result {
                s.i18n.t_args(
                    "db-tab-rows",
                    &[
                        ("rows", &r.rows.len().to_string()),
                        ("ms", &sm.elapsed.as_millis().to_string()),
                    ],
                )
            } else {
                s.i18n.t_args(
                    "db-affected",
                    &[
                        ("rows", &sm.rows_affected.unwrap_or(0).to_string()),
                        ("ms", &sm.elapsed.as_millis().to_string()),
                    ],
                )
            };
            if let Some(m) = &sm.message {
                t.push_str(&format!("\n{m}"));
            }
            egui::RichText::new(t).color(theme.text_muted)
        } else {
            egui::RichText::new("…").color(theme.text_muted)
        };
        ui.label(line);
    }

    fn dialogs(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext, theme: &Theme) {
        let s = cx.services;
        let Some(dialog) = &mut self.dialog else {
            return;
        };
        let mut close = false;
        type Then = Box<dyn FnOnce(&mut DbTool, &Services)>;
        let mut then: Option<Then> = None;
        let conn = self.conn_name.clone();
        let env = if self.env_name.is_empty() {
            "—".to_string()
        } else {
            self.env_name.clone()
        };
        let protected = self.protected;
        let shared = self.shared.clone();
        // Captured here because `dialog` holds the only borrow of `self`
        // inside the modal's closure.
        let current_conn = self.state.conn_id.clone();
        let data_engine = self.engine;
        // For the schema and database dialog (FEAT-0104).
        let connected_db = match &shared.lock().status {
            Some(Status::Ready(info)) => info.database.clone(),
            _ => String::new(),
        };
        let manual_tx = self.state.manual_tx;
        let read_only = self.read_only_profile || (self.protected && !self.writes_unlocked);
        // A modal keeps the size it had: the schema and database dialogs
        // differ in height, so each kind is a modal of its own - and so is
        // every other dialog, which shared one and opened at the tallest
        // one's size (BUG-0140).
        let salt: u8 = match dialog {
            Dialog::Container { kind, .. } => 1 + *kind as u8,
            _ => 0,
        };
        let kind = std::mem::discriminant(&*dialog);
        let modal = egui::Modal::new(egui::Id::new(("db-dialog", self.id, kind, salt))).show(
            ui.ctx(),
            |ui| {
                ui.set_width(520.0);
                match dialog {
                    Dialog::Confirm {
                        stmts,
                        dangerous,
                        need,
                        typed,
                        limit,
                    } => {
                        ui.heading(s.t("db-confirm-title"));
                        ui.add_space(4.0);
                        ui.label(
                            s.i18n
                                .t_args("db-confirm-body", &[("conn", &conn), ("env", &env)]),
                        );
                        if protected {
                            ui.colored_label(
                                theme.env_prod,
                                format!(
                                    "{} {}",
                                    ph::WARNING,
                                    s.i18n.t_args("db-confirm-protected", &[("env", &env)])
                                ),
                            );
                        }
                        ui.add_space(6.0);
                        for (sql, class, _) in dangerous.iter() {
                            ui.horizontal(|ui| {
                                ui.colored_label(theme.warning, s.t(class_key(*class)));
                                ui.label(egui::RichText::new(sql.as_str()).monospace());
                            });
                        }
                        if let Some(name) = need.as_ref() {
                            ui.add_space(6.0);
                            ui.label(s.i18n.t_args("db-type-name", &[("name", name)]));
                            ui.add(
                                hs_ui::form::line_edit(typed)
                                    .hint_text(name.as_str())
                                    .desired_width(f32::INFINITY),
                            );
                        }
                        ui.add_space(10.0);
                        let allowed = need.as_ref().is_none_or(|n| typed.trim() == n);
                        hs_ui::dialog::button_row(ui, |ui| {
                            if ui
                                .add_enabled(
                                    allowed,
                                    egui::Button::new(
                                        egui::RichText::new(format!(
                                            "{} {}",
                                            ph::PLAY,
                                            s.t("db-run-anyway")
                                        ))
                                        .color(egui::Color32::WHITE),
                                    )
                                    .fill(theme.error),
                                )
                                .clicked()
                            {
                                let stmts = std::mem::take(stmts);
                                let limit = *limit;
                                then = Some(Box::new(move |t: &mut DbTool, s: &Services| {
                                    if !t.refused(&stmts, s) {
                                        t.start_run(stmts, limit, s);
                                    }
                                }));
                            }
                            if ui.button(format!("{} {}", ph::X, s.t("cancel"))).clicked() {
                                close = true;
                            }
                        });
                    }
                    Dialog::AllowWrites => {
                        ui.heading(s.t("db-allow-writes-title"));
                        ui.add_space(4.0);
                        ui.label(
                            s.i18n
                                .t_args("db-allow-writes-body", &[("conn", &conn), ("env", &env)]),
                        );
                        ui.add_space(10.0);
                        hs_ui::dialog::button_row(ui, |ui| {
                            if form::danger_button(
                                ui,
                                theme,
                                &format!("{} {}", ph::LOCK_OPEN, s.t("db-allow-writes")),
                            )
                            .clicked()
                            {
                                then = Some(Box::new(|t, s| {
                                    t.writes_unlocked = true;
                                    t.connect(s);
                                }));
                            }
                            if ui.button(format!("{} {}", ph::X, s.t("cancel"))).clicked() {
                                close = true;
                            }
                        });
                    }
                    Dialog::Cell {
                        title,
                        text,
                        bytes,
                        sniffed,
                        image_size,
                    } => {
                        ui.heading(title.as_str());
                        ui.add_space(4.0);
                        if let (Some(b), Some(sn)) = (bytes.as_ref(), sniffed.as_ref()) {
                            let size = match image_size {
                                Some((w, h)) => format!(" · {w} × {h}"),
                                None => String::new(),
                            };
                            ui.label(
                                egui::RichText::new(format!(
                                    "{} · {}{size}",
                                    sn.label,
                                    human_bytes(b.len())
                                ))
                                .color(theme.text_muted),
                            );
                            ui.add_space(4.0);
                        }
                        let picture = matches!(
                            sniffed.as_ref().map(|sn| sn.kind),
                            Some(hs_core::sniff::Kind::Image | hs_core::sniff::Kind::Svg)
                        );
                        egui::ScrollArea::vertical()
                            .max_height(420.0)
                            .show(ui, |ui| {
                                if picture && let Some(b) = bytes.as_ref() {
                                    let ext = sniffed.as_ref().map(|sn| sn.ext).unwrap_or("bin");
                                    let digest = {
                                        use std::hash::{Hash, Hasher};
                                        let mut h =
                                            std::collections::hash_map::DefaultHasher::new();
                                        b.hash(&mut h);
                                        h.finish()
                                    };
                                    let uri = format!("bytes://db-cell-{digest:x}.{ext}");
                                    ui.add(
                                        egui::Image::from_bytes(uri, b.clone())
                                            .max_size(egui::vec2(620.0, 400.0))
                                            .corner_radius(4.0),
                                    );
                                    ui.add_space(6.0);
                                    egui::CollapsingHeader::new(s.t("db-cell-hex"))
                                        .default_open(false)
                                        .show(ui, |ui| {
                                            let mut shown = text.clone();
                                            ui.add(
                                                egui::TextEdit::multiline(&mut shown)
                                                    .font(egui::TextStyle::Monospace)
                                                    .desired_width(f32::INFINITY)
                                                    .desired_rows(8),
                                            );
                                        });
                                } else {
                                    let mut shown = text.clone();
                                    ui.add(
                                        egui::TextEdit::multiline(&mut shown)
                                            .font(egui::TextStyle::Monospace)
                                            .desired_width(f32::INFINITY)
                                            .desired_rows(12),
                                    );
                                }
                            });
                        ui.add_space(6.0);
                        hs_ui::dialog::button_row(ui, |ui| {
                            if ui
                                .button(format!("{} {}", ph::COPY, s.t("db-copy")))
                                .clicked()
                            {
                                ui.ctx().copy_text(text.clone());
                            }
                            if let (Some(b), Some(sn)) = (bytes.as_ref(), sniffed.as_ref())
                                && let Some(path) = hs_core::file_dialog::one(
                                    ("db-cell-save", self.id),
                                    ui.button(format!(
                                        "{} {}",
                                        ph::FLOPPY_DISK,
                                        s.t("db-cell-save")
                                    ))
                                    .tip(s.t("db-cell-save-tip"))
                                    .clicked(),
                                    || {
                                        hs_core::file_dialog::Dialog::new()
                                            .set_file_name(format!("cell.{}", sn.ext))
                                            .add_filter(sn.label, &[sn.ext])
                                            .save_file()
                                    },
                                )
                            {
                                self.cell_saving = Some(write_cell(&s.runtime, path, b.clone()));
                            }
                            if ui.button(format!("{} {}", ph::X, s.t("close"))).clicked() {
                                close = true;
                            }
                        });
                    }
                    Dialog::Import(imp) => {
                        ui.heading(s.i18n.t_args("db-import-title", &[("table", &imp.label)]));
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new(s.t("db-import-file")).color(theme.text_muted),
                            );
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(imp.path.to_string_lossy()).monospace(),
                                )
                                .truncate(),
                            );
                        });
                        // The table's columns arrive from the runner; the first
                        // mapping is guessed from the header.
                        if imp.columns.is_none()
                            && let Some(load) = shared.lock().nodes.get(&imp.node).cloned()
                        {
                            match load {
                                Load::Ready(cols) => {
                                    let names: Vec<String> =
                                        cols.into_iter().map(|c| c.name).collect();
                                    let headers = imp
                                        .preview
                                        .as_ref()
                                        .map(|p| p.headers.clone())
                                        .unwrap_or_default();
                                    imp.mapping =
                                        import::guess_mapping(&names, &headers, imp.opts.header);
                                    imp.columns = Some(names);
                                }
                                Load::Failed(e) => {
                                    imp.columns = Some(Vec::new());
                                    imp.preview = Err(e);
                                }
                                _ => {}
                            }
                        }
                        let before = imp.opts.clone();
                        ui.horizontal(|ui| {
                            ui.checkbox(&mut imp.opts.header, s.t("db-import-header"));
                            ui.separator();
                            ui.label(s.t("db-import-delimiter"));
                            for (d, label) in
                                [(b',', ","), (b';', ";"), (b'\t', "Tab"), (b'|', "|")]
                            {
                                if hs_ui::form::add_selectable(
                                    ui,
                                    egui::Button::selectable(imp.opts.delimiter == d, label),
                                )
                                .clicked()
                                {
                                    imp.opts.delimiter = d;
                                }
                            }
                        });
                        hs_ui::form::centred_row(ui, |ui| {
                            ui.checkbox(&mut imp.opts.empty_as_null, s.t("db-import-empty-null"));
                            ui.separator();
                            ui.label(s.t("db-import-batch"));
                            ui.add(hs_ui::scroll::Wheel(
                                egui::DragValue::new(&mut imp.opts.batch).range(1..=5000),
                            ));
                        });
                        if imp.opts != before {
                            imp.preview = import::preview(&imp.path, &imp.opts, 5);
                            if let (Some(cols), Ok(p)) = (&imp.columns, &imp.preview)
                                && imp.opts.header != before.header
                            {
                                imp.mapping =
                                    import::guess_mapping(cols, &p.headers, imp.opts.header);
                            }
                        }
                        ui.add_space(6.0);
                        match (&imp.columns, &imp.preview) {
                            (None, _) => {
                                hs_ui::form::centred_row(ui, |ui| {
                                    ui.spinner();
                                    ui.label(s.t("db-import-loading"));
                                });
                            }
                            (_, Err(e)) => {
                                ui.colored_label(theme.error, e);
                            }
                            (Some(cols), Ok(p)) => {
                                ui.label(egui::RichText::new(s.t("db-import-mapping")).strong());
                                egui::ScrollArea::vertical()
                                    .id_salt("db-import-mapping")
                                    .max_height(220.0)
                                    .show(ui, |ui| {
                                        egui::Grid::new("db-import-map-grid")
                                            .num_columns(2)
                                            .spacing([12.0, 4.0])
                                            .show(ui, |ui| {
                                                for (ci, c) in cols.iter().enumerate() {
                                                    ui.label(egui::RichText::new(c).monospace());
                                                    let m = imp.mapping.get(ci).copied().flatten();
                                                    let shown = m
                                                        .and_then(|fi| p.headers.get(fi).cloned())
                                                        .unwrap_or_else(|| s.t("db-import-skip"));
                                                    hs_ui::form::growing_combo(
                                                        ui,
                                                        egui::Id::new(("db-import-map", ci)),
                                                    )
                                                    .selected_text(shown)
                                                    .width(220.0)
                                                    .show_ui(ui, |ui| {
                                                        if hs_ui::form::selectable_label(
                                                            ui,
                                                            m.is_none(),
                                                            s.t("db-import-skip"),
                                                        )
                                                        .clicked()
                                                            && let Some(slot) =
                                                                imp.mapping.get_mut(ci)
                                                        {
                                                            *slot = None;
                                                        }
                                                        for (fi, h) in p.headers.iter().enumerate()
                                                        {
                                                            if hs_ui::form::selectable_label(
                                                                ui,
                                                                m == Some(fi),
                                                                h,
                                                            )
                                                            .clicked()
                                                                && let Some(slot) =
                                                                    imp.mapping.get_mut(ci)
                                                            {
                                                                *slot = Some(fi);
                                                            }
                                                        }
                                                    });
                                                    ui.end_row();
                                                }
                                            });
                                    });
                                ui.add_space(6.0);
                                ui.label(egui::RichText::new(s.t("db-import-preview")).strong());
                                egui::ScrollArea::horizontal()
                                    .id_salt("db-import-preview")
                                    .show(ui, |ui| {
                                        egui::Grid::new("db-import-preview-grid")
                                            .striped(true)
                                            .spacing([12.0, 2.0])
                                            .show(ui, |ui| {
                                                for h in &p.headers {
                                                    ui.label(
                                                        egui::RichText::new(h).strong().small(),
                                                    );
                                                }
                                                ui.end_row();
                                                for r in &p.rows {
                                                    for v in r {
                                                        ui.label(
                                                            egui::RichText::new(v)
                                                                .small()
                                                                .monospace(),
                                                        );
                                                    }
                                                    ui.end_row();
                                                }
                                            });
                                    });
                            }
                        }
                        ui.add_space(12.0);
                        let can = imp.columns.is_some()
                            && imp.preview.is_ok()
                            && imp.mapping.iter().any(Option::is_some);
                        hs_ui::dialog::button_row(ui, |ui| {
                            if ui
                                .add_enabled(
                                    can,
                                    egui::Button::new(format!(
                                        "{} {}",
                                        ph::DOWNLOAD_SIMPLE,
                                        s.t("db-import-run")
                                    )),
                                )
                                .clicked()
                            {
                                let st = imp.clone();
                                then = Some(Box::new(move |t: &mut DbTool, s: &Services| {
                                    t.import_job(st, s);
                                }));
                            }
                            if ui.button(format!("{} {}", ph::X, s.t("cancel"))).clicked() {
                                close = true;
                            }
                            if imp.columns.is_some() && !can && imp.preview.is_ok() {
                                ui.label(
                                    egui::RichText::new(s.t("db-import-nothing"))
                                        .color(theme.text_muted),
                                );
                            }
                        });
                    }
                    Dialog::EditCell {
                        result,
                        row,
                        col,
                        text,
                        null,
                    } => {
                        ui.heading(s.t("db-edit-title"));
                        ui.add_space(6.0);
                        ui.add_enabled(
                            !*null,
                            egui::TextEdit::multiline(text)
                                .code_editor()
                                .desired_rows(4)
                                .desired_width(f32::INFINITY),
                        );
                        ui.checkbox(null, s.t("db-edit-null"));
                        ui.add_space(12.0);
                        hs_ui::dialog::button_row(ui, |ui| {
                            if form::primary_button(
                                ui,
                                theme,
                                &format!("{} {}", ph::FLOPPY_DISK, s.t("save")),
                            )
                            .clicked()
                            {
                                let (i, r, c, t, n) = (*result, *row, *col, text.clone(), *null);
                                then = Some(Box::new(move |tool: &mut DbTool, _s: &Services| {
                                    tool.apply_cell_edit(i, r, c, &t, n);
                                }));
                            }
                            if ui.button(format!("{} {}", ph::X, s.t("cancel"))).clicked() {
                                close = true;
                            }
                        });
                    }
                    Dialog::Review { result, sql } => {
                        ui.heading(s.t("db-edit-review-title"));
                        ui.add_space(4.0);
                        ui.label(
                            s.i18n
                                .t_args("db-edit-review-body", &[("conn", &conn), ("env", &env)]),
                        );
                        ui.add_space(4.0);
                        egui::ScrollArea::vertical()
                            .id_salt("db-edit-review")
                            .max_height(260.0)
                            .show(ui, |ui| {
                                ui.add(
                                    egui::TextEdit::multiline(sql)
                                        .code_editor()
                                        .desired_width(f32::INFINITY)
                                        .interactive(false),
                                );
                            });
                        ui.add_space(12.0);
                        hs_ui::dialog::button_row(ui, |ui| {
                            if form::primary_button(
                                ui,
                                theme,
                                &format!("{} {}", ph::CHECK, s.t("db-edit-apply")),
                            )
                            .clicked()
                            {
                                let (i, text) = (*result, sql.clone());
                                then = Some(Box::new(move |tool: &mut DbTool, s: &Services| {
                                    tool.apply_edits(i, &text, s);
                                }));
                            }
                            if ui
                                .button(format!("{} {}", ph::COPY, s.t("db-edit-copy-sql")))
                                .clicked()
                            {
                                ui.ctx().copy_text(sql.clone());
                            }
                            if ui.button(format!("{} {}", ph::X, s.t("cancel"))).clicked() {
                                close = true;
                            }
                        });
                    }
                    Dialog::Container {
                        level,
                        kind,
                        target,
                        name,
                        cascade,
                        script,
                    } => {
                        let (level, kind) = (*level, *kind);
                        ui.heading(s.t(container_key(level, kind)).trim_end_matches('…'));
                        ui.add_space(4.0);
                        ui.label(
                            s.i18n
                                .t_args("db-confirm-body", &[("conn", &conn), ("env", &env)]),
                        );
                        ui.add_space(form::ROW_GAP);
                        let mut changed = false;
                        form::field_grid(ui, "db-container", |ui| {
                            if kind != ContainerKind::Create {
                                form::label(ui, &s.t("db-container-name"));
                                ui.label(egui::RichText::new(target.as_str()).strong());
                                ui.end_row();
                            }
                            if kind != ContainerKind::Drop {
                                form::label(
                                    ui,
                                    &s.t(if kind == ContainerKind::Create {
                                        "db-container-name"
                                    } else {
                                        "db-container-new-name"
                                    }),
                                );
                                let r = ui.add(
                                    form::line_edit(name).desired_width(form::FIELD_MIN_WIDTH),
                                );
                                // The dialog opens ready to type in.
                                if ui.memory(|m| m.focused().is_none()) {
                                    r.request_focus();
                                }
                                changed |= r.changed();
                                ui.end_row();
                            }
                        });
                        if kind == ContainerKind::Drop {
                            ui.add_space(form::ROW_GAP);
                            if ddlgen::has_cascade(data_engine, level) {
                                changed |=
                                    ui.checkbox(cascade, s.t("db-container-cascade")).changed();
                            } else if ddlgen::drop_takes_contents(data_engine, level) {
                                ui.colored_label(
                                    theme.warning,
                                    format!(
                                        "{} {}",
                                        ph::WARNING,
                                        s.i18n.t_args("db-container-contents", &[("name", target)])
                                    ),
                                );
                            } else {
                                ui.label(
                                    egui::RichText::new(
                                        s.i18n.t_args("db-container-restrict", &[("name", target)]),
                                    )
                                    .weak(),
                                );
                            }
                        }
                        if changed {
                            *script = ddlgen::container_ddl(
                                data_engine,
                                level,
                                &container_op(kind, target, name, *cascade),
                                ddlgen::ContainerCx {
                                    connected: &connected_db,
                                    manual_tx,
                                },
                            );
                        }
                        ui.add_space(form::ROW_GAP);
                        ui.label(egui::RichText::new(s.t("db-designer-script")).strong());
                        ui.add_space(4.0);
                        for r in &script.refused {
                            ui.colored_label(theme.warning, format!("{} {r}", ph::WARNING));
                            ui.add_space(4.0);
                        }
                        form::well(ui, theme, None, |ui| {
                            if script.statements.is_empty() {
                                ui.label(egui::RichText::new(s.t("db-container-empty")).weak());
                            } else {
                                ui.label(
                                    egui::RichText::new(script.statements.join("\n")).monospace(),
                                );
                            }
                        });
                        if kind == ContainerKind::Drop {
                            ui.add_space(form::ROW_GAP);
                            ui.label(s.i18n.t_args("db-type-name", &[("name", target)]));
                            ui.add_space(4.0);
                            let r = ui.add(
                                form::line_edit(name)
                                    .hint_text(target.as_str())
                                    .desired_width(f32::INFINITY),
                            );
                            if ui.memory(|m| m.focused().is_none()) {
                                r.request_focus();
                            }
                        }
                        if read_only {
                            ui.add_space(form::ROW_GAP);
                            ui.colored_label(theme.warning, s.t("db-designer-read-only"));
                        }
                        ui.add_space(12.0);
                        let runnable = script.refused.is_empty() && !script.statements.is_empty();
                        let ready = runnable
                            && !read_only
                            && (kind != ContainerKind::Drop || name.trim() == target.as_str());
                        hs_ui::dialog::button_row(ui, |ui| {
                            let label = format!("{} {}", ph::CHECK, s.t("db-designer-apply"));
                            let apply = ui
                                .add_enabled_ui(ready, |ui| {
                                    if kind == ContainerKind::Drop {
                                        form::danger_button(ui, theme, &label)
                                    } else {
                                        form::primary_button(ui, theme, &label)
                                    }
                                })
                                .inner;
                            if apply.clicked() {
                                // Through the query path: guarded, cancellable,
                                // and the tree reads again when the run ends.
                                let sql = script.statements.join("\n");
                                then = Some(Box::new(move |tool: &mut DbTool, s: &Services| {
                                    tool.run_in_new_tab(&sql, s);
                                }));
                            }
                            ui.add_space(form::BUTTON_GAP);
                            let copy = ui
                                .add_enabled_ui(!script.statements.is_empty(), |ui| {
                                    form::button(ui, theme, ph::COPY, &s.t("db-designer-copy"))
                                })
                                .inner;
                            if copy.clicked() {
                                ui.ctx().copy_text(script.statements.join("\n"));
                            }
                            ui.add_space(form::BUTTON_GAP);
                            if form::button(ui, theme, ph::X, &s.t("cancel")).clicked() {
                                close = true;
                            }
                        });
                    }
                    Dialog::SaveQuery { name } => {
                        ui.heading(s.t("db-save-query"));
                        ui.add_space(6.0);
                        let r = ui.add(
                            hs_ui::form::line_edit(name)
                                .hint_text(s.t("db-query-name"))
                                .desired_width(f32::INFINITY),
                        );
                        if name.is_empty() && !r.has_focus() {
                            r.request_focus();
                        }
                        let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        ui.add_space(10.0);
                        hs_ui::dialog::button_row(ui, |ui| {
                            if (form::primary_button(
                                ui,
                                theme,
                                &format!("{} {}", ph::FLOPPY_DISK, s.t("save")),
                            )
                            .clicked()
                                || enter)
                                && !name.trim().is_empty()
                            {
                                let n = name.trim().to_string();
                                then = Some(Box::new(move |t, s| {
                                    if let Err(e) = t.save_query(s, Some(n)) {
                                        t.shared.lock().messages.push((false, e));
                                    }
                                }));
                            }
                            if ui.button(format!("{} {}", ph::X, s.t("cancel"))).clicked() {
                                close = true;
                            }
                        });
                    }
                    Dialog::Ddl {
                        snap,
                        dialect,
                        opts,
                        sql,
                        skipped,
                    } => {
                        ui.set_width(700.0);
                        ui.heading(s.t("db-ddl-title"));
                        ui.add_space(4.0);
                        ui.label(s.i18n.t_args("db-ddl-body", &[("schema", &snap.schema)]));
                        if *skipped > 0 {
                            ui.colored_label(
                                theme.warning,
                                s.i18n.t_args(
                                    "db-snapshot-capped",
                                    &[("count", &skipped.to_string())],
                                ),
                            );
                        }
                        ui.add_space(6.0);
                        let before = (*dialect, *opts);
                        hs_ui::form::centred_row(ui, |ui| {
                            ui.label(s.t("db-ddl-dialect"));
                            let mark = |e: Engine| {
                                hs_ui::form::Mark::conn(
                                    hs_ui::icons::conn_icon("db", e.id()),
                                    theme,
                                )
                            };
                            hs_ui::form::mark_combo(
                                ui,
                                egui::ComboBox::from_id_salt("db-ddl-dialect"),
                                mark(*dialect),
                                dialect.label(),
                                |ui| {
                                    for e in Engine::ALL {
                                        hs_ui::form::mark_selectable_value(
                                            ui,
                                            dialect,
                                            e,
                                            mark(e),
                                            e.label(),
                                        );
                                    }
                                },
                            );
                        });
                        ui.horizontal_wrapped(|ui| {
                            ui.checkbox(&mut opts.if_not_exists, s.t("db-ddl-if-not-exists"));
                            ui.add_space(hs_ui::form::OPTION_GAP);
                            ui.checkbox(&mut opts.drop_first, s.t("db-ddl-drop-first"));
                            ui.add_space(hs_ui::form::OPTION_GAP);
                            ui.checkbox(&mut opts.indexes, s.t("db-ddl-indexes"));
                            ui.add_space(hs_ui::form::OPTION_GAP);
                            ui.checkbox(&mut opts.foreign_keys, s.t("db-ddl-keys"));
                        });
                        // Only re-walk the schema when something actually changed.
                        if before != (*dialect, *opts) {
                            *sql = ddlgen::script(snap, *dialect, opts);
                        }
                        if *dialect != snap.engine {
                            ui.add_space(4.0);
                            ui.colored_label(theme.text_muted, s.t("db-ddl-types-kept"));
                        }
                        ui.add_space(6.0);
                        egui::ScrollArea::vertical()
                            .id_salt("db-ddl-sql")
                            .max_height(320.0)
                            .show(ui, |ui| {
                                ui.add(
                                    egui::TextEdit::multiline(sql)
                                        .code_editor()
                                        .desired_width(f32::INFINITY)
                                        .interactive(false),
                                );
                            });
                        ui.add_space(12.0);
                        hs_ui::dialog::button_row(ui, |ui| {
                            if form::primary_button(
                                ui,
                                theme,
                                &format!("{} {}", ph::ARROW_SQUARE_OUT, s.t("db-ddl-to-editor")),
                            )
                            .clicked()
                            {
                                let text = sql.clone();
                                then = Some(Box::new(move |t: &mut DbTool, _s: &Services| {
                                    t.insert_text(&text);
                                }));
                            }
                            if ui.button(format!("{} {}", ph::COPY, s.t("copy"))).clicked() {
                                ui.ctx().copy_text(sql.clone());
                            }
                            if ui.button(format!("{} {}", ph::X, s.t("close"))).clicked() {
                                close = true;
                            }
                        });
                    }
                    Dialog::ComparePick {
                        table,
                        schema,
                        conn_id,
                        other_schema,
                        limit,
                        error,
                    } => {
                        let data = table.is_some();
                        ui.heading(s.t(if data {
                            "db-cmp-data-title"
                        } else {
                            "db-cmp-schema-title"
                        }));
                        ui.add_space(4.0);
                        ui.label(match table.as_deref() {
                            Some(t) => s.i18n.t_args("db-cmp-data-body", &[("table", t)]),
                            None => s.i18n.t_args("db-cmp-schema-body", &[("schema", schema)]),
                        });
                        ui.add_space(8.0);
                        // Every other saved database profile is a candidate; the
                        // tab's own connection is the source, so it is not one.
                        let others: Vec<(String, String, hs_ui::icons::ConnIcon)> = {
                            let conns = s.connections.read();
                            conns
                                .all()
                                .iter()
                                .filter(|c| c.kind == "db")
                                .filter(|c| Some(c.id.as_str()) != current_conn.as_deref())
                                .map(|c| {
                                    let icon = hs_ui::icons::profile_conn_icon(c);
                                    (c.id.clone(), c.name.clone(), icon)
                                })
                                .collect()
                        };
                        let selected = others.iter().find(|(id, ..)| id == conn_id);
                        // No target yet: the database kind's own mark.
                        let selected_mark = hs_ui::form::Mark::conn(
                            selected.map_or(hs_ui::icons::conn_icon("db", ""), |(.., icon)| *icon),
                            theme,
                        );
                        let selected = selected
                            .map(|(_, n, _)| n.clone())
                            .unwrap_or_else(|| s.t("db-cmp-pick-target"));
                        form::field_grid(ui, "db-cmp-pick-grid", |ui| {
                            ui.label(s.t("db-cmp-target"));
                            let grown =
                                hs_ui::form::growing_combo(ui, egui::Id::new("db-cmp-target"))
                                    .width(260.0);
                            hs_ui::form::mark_combo(ui, grown, selected_mark, selected, |ui| {
                                for (id, name, icon) in &others {
                                    hs_ui::form::mark_selectable_value(
                                        ui,
                                        conn_id,
                                        id.clone(),
                                        hs_ui::form::Mark::conn(*icon, theme),
                                        name,
                                    );
                                }
                            });
                            ui.end_row();
                            ui.label(s.t("db-cmp-target-schema"));
                            ui.add(
                                hs_ui::form::line_edit(other_schema)
                                    .hint_text(schema.as_str())
                                    .desired_width(260.0),
                            );
                            ui.end_row();
                            if data {
                                ui.label(s.t("db-cmp-limit"));
                                ui.add(hs_ui::form::line_edit(limit).desired_width(100.0));
                                ui.end_row();
                            }
                        });
                        if others.is_empty() {
                            ui.add_space(6.0);
                            ui.colored_label(theme.text_muted, s.t("db-cmp-no-others"));
                        }
                        if let Some(e) = error.as_ref() {
                            ui.add_space(6.0);
                            ui.colored_label(theme.error, e);
                        }
                        ui.add_space(12.0);
                        hs_ui::dialog::button_row(ui, |ui| {
                            let ready = !conn_id.is_empty();
                            // The form button: its accessible name is the
                            // label alone, without the glyph.
                            if ui
                                .add_enabled_ui(ready, |ui| {
                                    form::button(ui, theme, ph::PLAY, &s.t("db-cmp-run"))
                                })
                                .inner
                                .clicked()
                            {
                                let (t, sc, id) = (table.clone(), schema.clone(), conn_id.clone());
                                let osc = if other_schema.trim().is_empty() {
                                    schema.clone()
                                } else {
                                    other_schema.clone()
                                };
                                let n = limit.trim().parse().unwrap_or(DATA_COMPARE_LIMIT);
                                then = Some(Box::new(move |tool: &mut DbTool, s: &Services| {
                                    if let Err(e) = tool.start_compare(t, &sc, &id, &osc, n, s) {
                                        tool.shared.lock().messages.push((false, e));
                                    }
                                }));
                            }
                            if ui.button(format!("{} {}", ph::X, s.t("cancel"))).clicked() {
                                close = true;
                            }
                        });
                    }
                    Dialog::Compare {
                        out,
                        diffs,
                        migration,
                    } => {
                        ui.set_width(760.0);
                        ui.heading(s.t("db-cmp-schema-title"));
                        ui.add_space(4.0);
                        ui.label(s.i18n.t_args(
                            "db-cmp-sides",
                            &[("source", &conn), ("target", &out.target_label)],
                        ));
                        ui.add_space(6.0);
                        if diffs.is_empty() {
                            ui.colored_label(theme.success, s.t("db-cmp-same"));
                        } else {
                            ui.label(
                                s.i18n
                                    .t_args("db-cmp-count", &[("count", &diffs.len().to_string())]),
                            );
                            ui.add_space(4.0);
                            egui::ScrollArea::vertical()
                                .id_salt("db-cmp-list")
                                .max_height(300.0)
                                .show(ui, |ui| {
                                    egui::Grid::new("db-cmp-grid")
                                        .striped(true)
                                        .num_columns(5)
                                        .spacing([12.0, 3.0])
                                        .show(ui, |ui| {
                                            for h in [
                                                "db-cmp-h-side",
                                                "db-cmp-h-kind",
                                                "db-cmp-h-name",
                                                "db-cmp-h-source",
                                                "db-cmp-h-target",
                                            ] {
                                                ui.label(
                                                    egui::RichText::new(s.t(h)).strong().small(),
                                                );
                                            }
                                            ui.end_row();
                                            for d in diffs.iter() {
                                                ui.colored_label(
                                                    side_colour(d.side, theme),
                                                    s.t(d.side.label_key()),
                                                );
                                                ui.label(s.t(d.kind.label_key()));
                                                let name = if d.item.is_empty() {
                                                    d.table.clone()
                                                } else {
                                                    format!("{}.{}", d.table, d.item)
                                                };
                                                ui.label(
                                                    egui::RichText::new(name).monospace().small(),
                                                );
                                                ui.label(
                                                    egui::RichText::new(&d.source)
                                                        .monospace()
                                                        .small(),
                                                );
                                                ui.label(
                                                    egui::RichText::new(&d.target)
                                                        .monospace()
                                                        .small(),
                                                );
                                                ui.end_row();
                                            }
                                        });
                                });
                        }
                        if let Some(sql) = migration.as_mut() {
                            ui.add_space(8.0);
                            ui.label(egui::RichText::new(s.t("db-cmp-migration")).strong());
                            egui::ScrollArea::vertical()
                                .id_salt("db-cmp-migration")
                                .max_height(200.0)
                                .show(ui, |ui| {
                                    ui.add(
                                        egui::TextEdit::multiline(sql)
                                            .code_editor()
                                            .desired_width(f32::INFINITY)
                                            .interactive(false),
                                    );
                                });
                        }
                        ui.add_space(12.0);
                        hs_ui::dialog::button_row(ui, |ui| {
                            if !diffs.is_empty()
                                && migration.is_none()
                                && form::primary_button(
                                    ui,
                                    theme,
                                    &format!("{} {}", ph::FILE_SQL, s.t("db-cmp-make-migration")),
                                )
                                .clicked()
                            {
                                *migration =
                                    Some(compare::migration(&out.source, diffs, out.target.engine));
                            }
                            if let Some(sql) = migration.clone()
                                && form::button(
                                    ui,
                                    theme,
                                    ph::ARROW_SQUARE_OUT,
                                    &s.t("db-cmp-to-editor"),
                                )
                                .clicked()
                            {
                                then = Some(Box::new(move |t: &mut DbTool, _s: &Services| {
                                    t.insert_text(&sql);
                                }));
                            }
                            if ui.button(format!("{} {}", ph::X, s.t("close"))).clicked() {
                                close = true;
                            }
                        });
                    }
                    Dialog::DataCompare {
                        out,
                        diffs,
                        migration,
                    } => {
                        ui.set_width(700.0);
                        ui.heading(s.t("db-cmp-data-title"));
                        ui.add_space(4.0);
                        ui.label(s.i18n.t_args(
                            "db-cmp-data-sides",
                            &[
                                ("table", &out.table.name),
                                ("source", &conn),
                                ("target", &out.target_label),
                            ],
                        ));
                        ui.label(
                            egui::RichText::new(s.i18n.t_args(
                                "db-cmp-data-read",
                                &[
                                    ("source", &out.source.len().to_string()),
                                    ("target", &out.target.len().to_string()),
                                ],
                            ))
                            .small()
                            .color(theme.text_muted),
                        );
                        if out.truncated {
                            ui.colored_label(theme.warning, s.t("db-cmp-data-truncated"));
                        }
                        ui.add_space(6.0);
                        if diffs.is_empty() {
                            ui.colored_label(theme.success, s.t("db-cmp-data-same"));
                        } else {
                            egui::ScrollArea::vertical()
                                .id_salt("db-cmp-data-list")
                                .max_height(280.0)
                                .show(ui, |ui| {
                                    egui::Grid::new("db-cmp-data-grid")
                                        .striped(true)
                                        .num_columns(3)
                                        .spacing([12.0, 3.0])
                                        .show(ui, |ui| {
                                            for h in [
                                                "db-cmp-h-side",
                                                "db-cmp-h-key",
                                                "db-cmp-h-columns",
                                            ] {
                                                ui.label(
                                                    egui::RichText::new(s.t(h)).strong().small(),
                                                );
                                            }
                                            ui.end_row();
                                            for d in diffs.iter() {
                                                ui.colored_label(
                                                    side_colour(d.side, theme),
                                                    s.t(d.side.label_key()),
                                                );
                                                ui.label(
                                                    egui::RichText::new(show_key(&d.key))
                                                        .monospace()
                                                        .small(),
                                                );
                                                ui.label(
                                                    egui::RichText::new(d.columns.join(", "))
                                                        .small(),
                                                );
                                                ui.end_row();
                                            }
                                        });
                                });
                        }
                        if let Some(sql) = migration.as_mut() {
                            ui.add_space(8.0);
                            egui::ScrollArea::vertical()
                                .id_salt("db-cmp-data-migration")
                                .max_height(180.0)
                                .show(ui, |ui| {
                                    ui.add(
                                        egui::TextEdit::multiline(sql)
                                            .code_editor()
                                            .desired_width(f32::INFINITY)
                                            .interactive(false),
                                    );
                                });
                        }
                        ui.add_space(12.0);
                        hs_ui::dialog::button_row(ui, |ui| {
                            if !diffs.is_empty()
                                && migration.is_none()
                                && form::primary_button(
                                    ui,
                                    theme,
                                    &format!("{} {}", ph::FILE_SQL, s.t("db-cmp-make-rows")),
                                )
                                .clicked()
                            {
                                *migration = Some(compare::data_migration(
                                    &out.table,
                                    diffs,
                                    &out.source,
                                    data_engine,
                                ));
                            }
                            if let Some(sql) = migration.clone()
                                && form::button(
                                    ui,
                                    theme,
                                    ph::ARROW_SQUARE_OUT,
                                    &s.t("db-cmp-to-editor"),
                                )
                                .clicked()
                            {
                                then = Some(Box::new(move |t: &mut DbTool, _s: &Services| {
                                    t.insert_text(&sql);
                                }));
                            }
                            if ui.button(format!("{} {}", ph::X, s.t("close"))).clicked() {
                                close = true;
                            }
                        });
                    }
                }
            },
        );
        if modal.should_close() {
            close = true;
        }
        if let Some(f) = then {
            self.dialog = None;
            f(self, s);
        } else if close {
            self.dialog = None;
        }
    }

    // ---- sidebar pieces -------------------------------------------------------

    /// Bring `schema_tree` up to date: built again only when the loaded
    /// nodes, the filter or the icon setting changed. It was built on
    /// every frame the schema column showed - every loaded object copied
    /// and the whole tree made under the shared lock (BUG-0088).
    fn refresh_schema_tree(&mut self, s: &Services) {
        let material = s.settings.read().appearance.material_icons("db");
        let rev = self.shared.lock().nodes_rev;
        if schema_tree_is_current(&self.schema_tree.0, rev, &self.tree_filter, material) {
            return;
        }
        let nodes = self.schema_nodes(s, material);
        self.schema_tree = (Some((rev, self.tree_filter.clone(), material)), nodes);
    }

    fn schema_nodes(&self, s: &Services, material: bool) -> Vec<TreeNode> {
        let art = |kind: &str, glyph: &str| hs_ui::fileicons::item_icon(material, kind, glyph);
        let sh = self.shared.lock();
        let filter = self.tree_filter.to_lowercase();
        let loaded = |id: &str| -> Option<Vec<driver::SchemaObject>> {
            match sh.nodes.get(id) {
                Some(Load::Ready(v)) => Some(v.clone()),
                _ => None,
            }
        };
        let failed_or_loading = |id: &str| -> Option<TreeNode> {
            match sh.nodes.get(id) {
                Some(Load::Failed(e)) => Some(TreeNode::leaf(
                    format!("{id}{SEP}err"),
                    e.clone(),
                    ph::WARNING,
                )),
                Some(Load::Loading) => Some(TreeNode::leaf(
                    format!("{id}{SEP}loading"),
                    s.t("db-loading"),
                    ph::SPINNER_GAP,
                )),
                _ => None,
            }
        };
        let Some(schemas) = loaded("root") else {
            return failed_or_loading("root").into_iter().collect();
        };
        let mut nodes = schemas
            .iter()
            .map(|sc| {
                let sid = node_id(&["s", &sc.name]);
                let groups = ObjectKind::groups(self.engine)
                    .iter()
                    .map(|&k| {
                        let gid = node_id(&["g", &sc.name, kind_id(k)]);
                        let children = loaded(&gid).map(|objs| {
                            objs.iter()
                                .filter(|o| {
                                    filter.is_empty() || o.name.to_lowercase().contains(&filter)
                                })
                                .map(|o| {
                                    let oid = node_id(&["o", &sc.name, kind_id(k), &o.name]);
                                    let icon = match k {
                                        ObjectKind::Table => art("table", ph::TABLE),
                                        ObjectKind::View => art("view", ph::EYE),
                                        ObjectKind::Function => art("function", ph::FUNCTION),
                                        _ => art("", ph::LIST_NUMBERS),
                                    };
                                    if matches!(k, ObjectKind::Table | ObjectKind::View) {
                                        let mut kids: Vec<TreeNode> = loaded(&oid)
                                            .unwrap_or_default()
                                            .iter()
                                            .map(|c| {
                                                let pk = c.badges.iter().any(|b| b == "PK");
                                                let fk =
                                                    c.badges.iter().any(|b| b.starts_with("FK"));
                                                let icon = if pk {
                                                    art("key", ph::KEY)
                                                } else if fk {
                                                    // No Material picture
                                                    // says "foreign key";
                                                    // the link glyph does.
                                                    art("", ph::LINK)
                                                } else {
                                                    art("column", ph::COLUMNS)
                                                };
                                                let mut n = TreeNode::leaf(
                                                    node_id(&["c", &sc.name, &o.name, &c.name]),
                                                    c.name.clone(),
                                                    icon,
                                                );
                                                n.badge = Some(c.detail.clone());
                                                n
                                            })
                                            .collect();
                                        if let Some(n) = failed_or_loading(&oid) {
                                            kids.push(n);
                                        }
                                        if k == ObjectKind::Table && loaded(&oid).is_some() {
                                            let xid = node_id(&["x", &sc.name, &o.name]);
                                            let mut x = TreeNode::branch(
                                                xid.clone(),
                                                s.t("db-kind-indexes"),
                                                hs_ui::fileicons::folder_icon(
                                                    material,
                                                    "database",
                                                    ph::LIGHTNING,
                                                ),
                                                Vec::new(),
                                            );
                                            x.children = loaded(&xid).map(|ix| {
                                                ix.iter()
                                                    .map(|i| {
                                                        let mut n = TreeNode::leaf(
                                                            node_id(&[
                                                                "i", &sc.name, &o.name, &i.name,
                                                            ]),
                                                            i.name.clone(),
                                                            if i.badges.is_empty() {
                                                                art("", ph::LIGHTNING)
                                                            } else {
                                                                art("key", ph::KEY)
                                                            },
                                                        );
                                                        n.badge = Some(i.detail.clone());
                                                        n
                                                    })
                                                    .collect()
                                            });
                                            kids.push(x);
                                        }
                                        let mut n = TreeNode::branch(
                                            oid.clone(),
                                            o.name.clone(),
                                            icon,
                                            kids,
                                        );
                                        if loaded(&oid).is_none()
                                            && failed_or_loading(&oid).is_none()
                                        {
                                            n.children = None;
                                        }
                                        n.badge = Some(o.detail.clone()).filter(|d| !d.is_empty());
                                        n
                                    } else {
                                        let mut n = TreeNode::leaf(oid, o.name.clone(), icon);
                                        n.badge = Some(o.detail.clone()).filter(|d| !d.is_empty());
                                        n
                                    }
                                })
                                .collect::<Vec<_>>()
                        });
                        let count = loaded(&gid).map(|v| v.len());
                        // A group is a folder: the database folder picture
                        // when Material icons are on (CR-0065).
                        let mut g = TreeNode::branch(
                            gid.clone(),
                            s.t(kind_key(k)),
                            hs_ui::fileicons::folder_icon(material, "database", ph::FOLDER_SIMPLE),
                            Vec::new(),
                        );
                        g.children = match (children, failed_or_loading(&gid)) {
                            (Some(c), _) => Some(c),
                            (None, Some(n)) => Some(vec![n]),
                            (None, None) => None,
                        };
                        g.badge = count.map(|c| c.to_string());
                        g
                    })
                    .collect();
                TreeNode::branch(sid, sc.name.clone(), art("database", ph::DATABASE), groups)
            })
            .collect::<Vec<_>>();
        // The server's other databases, under the schemas (FEAT-0104).
        if ddlgen::lists_databases(self.engine) {
            let connected = match &sh.status {
                Some(Status::Ready(info)) => info.database.clone(),
                _ => String::new(),
            };
            let mut g = TreeNode::branch(
                DATABASES_NODE.to_string(),
                s.t("db-kind-databases"),
                hs_ui::fileicons::folder_icon(material, "database", ph::FOLDER_SIMPLE),
                Vec::new(),
            );
            g.children = match (loaded(DATABASES_NODE), failed_or_loading(DATABASES_NODE)) {
                (Some(dbs), _) => Some(
                    dbs.iter()
                        .map(|d| {
                            let mut n = TreeNode::leaf(
                                node_id(&["db", &d.name]),
                                d.name.clone(),
                                art("database", ph::DATABASE),
                            );
                            if d.name == connected {
                                n.badge = Some(s.t("db-database-connected"));
                            }
                            n
                        })
                        .collect(),
                ),
                (None, Some(n)) => Some(vec![n]),
                (None, None) => None,
            };
            g.badge = loaded(DATABASES_NODE).map(|v| v.len().to_string());
            nodes.push(g);
        }
        nodes
    }

    fn load_node(&mut self, id: &str, s: &Services) {
        let parts: Vec<&str> = id.split(SEP).collect();
        let scope = match parts.as_slice() {
            ["g", schema, kind] => kind_from(kind).map(|k| Scope::Objects {
                schema: schema.to_string(),
                kind: k,
            }),
            ["o", schema, _, name] => Some(Scope::Columns {
                schema: schema.to_string(),
                table: name.to_string(),
            }),
            ["x", schema, name] => Some(Scope::Indexes {
                schema: schema.to_string(),
                table: name.to_string(),
            }),
            [DATABASES_NODE] => Some(Scope::Databases),
            _ => None,
        };
        if let Some(scope) = scope {
            self.shared
                .lock()
                .nodes
                .insert(id.to_string(), Load::Loading);
            self.send(
                Cmd::Introspect {
                    node: id.to_string(),
                    scope,
                },
                s,
            );
        }
    }

    fn refresh_schema(&mut self, s: &Services) {
        let expanded: Vec<String> = self.tree.expanded.iter().cloned().collect();
        {
            let mut sh = self.shared.lock();
            sh.nodes.clear();
            sh.nodes_changed();
        }
        self.send(
            Cmd::Introspect {
                node: "root".into(),
                scope: Scope::Schemas,
            },
            s,
        );
        for id in expanded {
            self.load_node(&id, s);
        }
        self.catalog_cached = false;
        self.send(Cmd::Catalog, s);
    }

    fn tree_menu(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        let Some((id, pos)) = self.menu.clone() else {
            return;
        };
        let s = cx.services;
        let parts: Vec<String> = id.split(SEP).map(str::to_string).collect();
        let mut close = false;
        let mut run: Option<String> = None;
        let mut insert: Option<String> = None;
        let mut copy: Option<String> = None;
        let mut refresh = false;
        let mut import_into: Option<(String, String)> = None;
        // Depth programme phase H, taken after the popup closes.
        let mut snapshot_for: Option<(String, SnapshotUse)> = None;
        let mut compare_pick: Option<(Option<String>, String)> = None;
        // The table designer (FEAT-0103): (schema, table or None for new).
        let mut design: Option<(String, Option<String>)> = None;
        // A schema or a database to create, rename or drop (FEAT-0104).
        let mut container: Option<(ddlgen::Level, ContainerKind, String)> = None;
        let connected = self.connected_database();
        let area = egui::Area::new(self.id.with("tree-menu"))
            .order(egui::Order::Foreground)
            .fixed_pos(pos)
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_min_width(200.0);
                    let item = |ui: &mut egui::Ui, label: String| {
                        ui.add(
                            egui::Button::new(label)
                                .frame(false)
                                .min_size(egui::vec2(ui.available_width(), 0.0)),
                        )
                        .clicked()
                    };
                    // One schema or database action: disabled, with the
                    // engine's reason on hover, where it cannot be made.
                    let engine = self.engine;
                    let mut container_item =
                        |ui: &mut egui::Ui,
                         level: ddlgen::Level,
                         kind: ContainerKind,
                         target: &str| {
                            // A probe with made-up names: only whether the
                            // engine refuses matters here.
                            let probe = match kind {
                                ContainerKind::Create => container_op(kind, "", "a", false),
                                ContainerKind::Rename => container_op(kind, target, "\u{1}", false),
                                ContainerKind::Drop => container_op(kind, target, "", false),
                            };
                            let refused = ddlgen::container_ddl(
                                engine,
                                level,
                                &probe,
                                ddlgen::ContainerCx {
                                    connected: &connected,
                                    manual_tx: false,
                                },
                            )
                            .refused;
                            let r = ui.add_enabled(
                                refused.is_empty(),
                                egui::Button::new(format!(
                                    "{} {}",
                                    container_glyph(kind),
                                    s.t(container_key(level, kind))
                                ))
                                .frame(false)
                                .min_size(egui::vec2(ui.available_width(), 0.0)),
                            );
                            let r = match refused.first() {
                                Some(why) => r.on_disabled_hover_text(why.as_str()),
                                None => r,
                            };
                            if r.clicked() {
                                container = Some((level, kind, target.to_string()));
                            }
                        };
                    match parts
                        .iter()
                        .map(String::as_str)
                        .collect::<Vec<_>>()
                        .as_slice()
                    {
                        ["o", schema, kind, name] => {
                            let q = self.qualified(schema, name);
                            let table_or_view = *kind == "table" || *kind == "view";
                            if table_or_view
                                && item(ui, format!("{} {}", ph::TABLE, s.t("db-open-data")))
                            {
                                run = Some(format!("SELECT * FROM {q}"));
                            }
                            if table_or_view
                                && item(
                                    ui,
                                    format!("{} {}", ph::FILE_SQL, s.t("db-select-template")),
                                )
                            {
                                insert = Some(format!("SELECT *\nFROM {q}\nWHERE ;"));
                            }
                            if *kind == "table"
                                && item(ui, format!("{} {}", ph::HASH, s.t("db-count-rows")))
                            {
                                run = Some(format!("SELECT COUNT(*) FROM {q}"));
                            }
                            if *kind == "table"
                                && item(
                                    ui,
                                    format!("{} {}", ph::PENCIL_RULER, s.t("db-design-table")),
                                )
                            {
                                design = Some((schema.to_string(), Some(name.to_string())));
                            }
                            if *kind == "table"
                                && item(
                                    ui,
                                    format!("{} {}", ph::DOWNLOAD_SIMPLE, s.t("db-import-csv")),
                                )
                            {
                                import_into = Some((schema.to_string(), name.to_string()));
                            }
                            if *kind == "table"
                                && item(ui, format!("{} {}", ph::GIT_DIFF, s.t("db-cmp-data-menu")))
                            {
                                compare_pick = Some((Some(name.to_string()), schema.to_string()));
                            }
                            if item(ui, format!("{} {}", ph::COPY, s.t("db-copy-name"))) {
                                copy = Some(q.clone());
                            }
                            if *kind == "table" {
                                ui.separator();
                                if item(ui, format!("{} {}", ph::BROOM, s.t("db-truncate"))) {
                                    insert = Some(format!("TRUNCATE TABLE {q};"));
                                }
                                if item(ui, format!("{} {}", ph::TRASH, s.t("db-drop"))) {
                                    insert = Some(format!("DROP TABLE {q};"));
                                }
                            } else if *kind == "view" {
                                ui.separator();
                                if item(ui, format!("{} {}", ph::TRASH, s.t("db-drop"))) {
                                    insert = Some(format!("DROP VIEW {q};"));
                                }
                            }
                        }
                        ["c", _, _, name] | ["i", _, _, name] => {
                            if item(ui, format!("{} {}", ph::COPY, s.t("db-copy-name"))) {
                                copy = Some(sql::quote_ident(name, self.engine));
                            }
                        }
                        // A schema: the whole-schema tools of phase H.
                        ["s", schema] => {
                            if item(ui, format!("{} {}", ph::PLUS, s.t("db-new-table"))) {
                                design = Some((schema.to_string(), None));
                            }
                            if item(ui, format!("{} {}", ph::TREE_STRUCTURE, s.t("db-erd-menu"))) {
                                snapshot_for = Some((schema.to_string(), SnapshotUse::Erd));
                            }
                            if item(ui, format!("{} {}", ph::EXPORT, s.t("db-erd-export-menu"))) {
                                snapshot_for = Some((schema.to_string(), SnapshotUse::ErdExport));
                            }
                            if item(ui, format!("{} {}", ph::FILE_SQL, s.t("db-ddl-menu"))) {
                                snapshot_for = Some((schema.to_string(), SnapshotUse::Ddl));
                            }
                            if item(
                                ui,
                                format!("{} {}", ph::GIT_DIFF, s.t("db-cmp-schema-menu")),
                            ) {
                                compare_pick = Some((None, schema.to_string()));
                            }
                            ui.separator();
                            // What the top level is on this engine; the
                            // schema wording where it is neither.
                            let level = ddlgen::top_level(engine).unwrap_or(ddlgen::Level::Schema);
                            container_item(ui, level, ContainerKind::Create, "");
                            container_item(ui, level, ContainerKind::Rename, schema);
                            container_item(ui, level, ContainerKind::Drop, schema);
                            ui.separator();
                            if item(
                                ui,
                                format!("{} {}", ph::ARROW_CLOCKWISE, s.t("db-refresh-schema")),
                            ) {
                                refresh = true;
                            }
                        }
                        // The Databases group and one database in it.
                        [DATABASES_NODE] => {
                            container_item(ui, ddlgen::Level::Database, ContainerKind::Create, "");
                            ui.separator();
                            if item(
                                ui,
                                format!("{} {}", ph::ARROW_CLOCKWISE, s.t("db-refresh-schema")),
                            ) {
                                refresh = true;
                            }
                        }
                        ["db", name] => {
                            container_item(
                                ui,
                                ddlgen::Level::Database,
                                ContainerKind::Rename,
                                name,
                            );
                            container_item(ui, ddlgen::Level::Database, ContainerKind::Drop, name);
                            if item(ui, format!("{} {}", ph::COPY, s.t("db-copy-name"))) {
                                copy = Some(sql::quote_ident(name, self.engine));
                            }
                        }
                        _ => {
                            if item(
                                ui,
                                format!("{} {}", ph::ARROW_CLOCKWISE, s.t("db-refresh-schema")),
                            ) {
                                refresh = true;
                            }
                        }
                    }
                    if item(ui, format!("{} {}", ph::X, s.t("close"))) {
                        close = true;
                    }
                });
            });
        if area.response.clicked_elsewhere() {
            close = true;
        }
        if let Some(sql) = run {
            self.run_in_new_tab(&sql, s);
            close = true;
        }
        if let Some(t) = insert {
            // Destructive templates go into the editor; running them goes
            // through the guard like anything else.
            self.insert_text(&t);
            close = true;
        }
        if let Some(t) = copy {
            ui.ctx().copy_text(t);
            close = true;
        }
        if refresh {
            self.refresh_schema(s);
            close = true;
        }
        if let Some((schema, name)) = import_into {
            self.menu = None;
            self.start_import(&schema, &name, s);
            return;
        }
        if let Some((schema, use_for)) = snapshot_for {
            self.menu = None;
            self.start_snapshot(&schema, use_for, s);
            return;
        }
        if let Some((level, kind, target)) = container {
            self.menu = None;
            self.open_container(level, kind, &target);
            return;
        }
        if let Some((schema, table)) = design {
            self.menu = None;
            self.open_designer(&schema, table.as_deref(), s);
            return;
        }
        if let Some((table, schema)) = compare_pick {
            self.menu = None;
            self.open_compare_pick(table, schema);
            return;
        }
        if close {
            self.menu = None;
        }
    }

    // ---- depth programme, phase H: ERD, DDL, schema and data compare -------

    /// Asks the session for the schema's structure. The answer arrives in
    /// `Shared::snapshot` and [`Self::drain_schema_work`] picks it up.
    fn start_snapshot(&mut self, schema: &str, use_for: SnapshotUse, s: &Services) {
        self.snapshot_for = Some(use_for);
        self.send(
            Cmd::Snapshot {
                schema: schema.to_string(),
                cap: SNAPSHOT_CAP,
            },
            s,
        );
    }

    /// Writes the ER diagram as an SVG the user names. The document is small
    /// and rendering it touches no server, so this is written here rather
    /// than as a Job.
    fn export_erd(&mut self, snap: &crate::schema::Snapshot) {
        let name = if snap.schema.is_empty() {
            "schema".to_string()
        } else {
            snap.schema.clone()
        };
        let svg = erd::to_svg(snap);
        self.file_ask.ask(DbAsk::Erd { svg }, || {
            hs_core::file_dialog::Dialog::new()
                .set_file_name(format!("{name}.svg"))
                .add_filter("SVG", &["svg"])
                .save_file()
        });
    }

    /// Resolves another saved connection for the target side of a compare.
    ///
    /// The target is resolved read-only: a compare never writes to either
    /// side. A profile reached through an SSH tunnel is refused rather than
    /// connected to directly, which would otherwise quietly talk to whatever
    /// answers on that host and port.
    fn target_config(&self, id: &str, s: &Services) -> Result<(ConnectConfig, String), String> {
        let (fields, env_id, name) = {
            let conns = s.connections.read();
            let c = conns.by_id(id).ok_or_else(|| s.t("db-no-profile"))?;
            (
                DbFields::from_table(&c.fields),
                c.environment.clone(),
                c.name.clone(),
            )
        };
        if !fields.tunnel_ssh.is_empty() {
            return Err(s.t("db-cmp-no-tunnel"));
        }
        let lookup = {
            let envs = s.environments.read().clone();
            let env_id = env_id.clone();
            move |v: &str| envs.substitute(v, env_id.as_deref(), &[])
        };
        let cfg = fields
            .resolve(true, s.secrets.as_ref(), &lookup)
            .map_err(|e| match e {
                ProfileError::VaultLocked => s.t("db-vault-locked"),
                ProfileError::UnknownEngine(x) => {
                    s.i18n.t_args("db-unknown-engine", &[("engine", &x)])
                }
                ProfileError::MissingVariables(v) => s
                    .i18n
                    .t_args("db-missing-vars", &[("names", &v.join(", "))]),
                ProfileError::Secret(e) => e,
            })?;
        Ok((cfg, name))
    }

    /// Opens the picker for either compare. `table` is `None` for a schema
    /// compare.
    fn open_compare_pick(&mut self, table: Option<String>, schema: String) {
        self.dialog = Some(Dialog::ComparePick {
            table,
            other_schema: schema.clone(),
            schema,
            conn_id: String::new(),
            limit: DATA_COMPARE_LIMIT.to_string(),
            error: None,
        });
    }

    /// Sends whichever compare the picker was opened for.
    fn start_compare(
        &mut self,
        table: Option<String>,
        schema: &str,
        conn_id: &str,
        other_schema: &str,
        limit: usize,
        s: &Services,
    ) -> Result<(), String> {
        let (other, other_label) = self.target_config(conn_id, s)?;
        let cmd = match table {
            None => Cmd::CompareSchemas {
                schema: schema.to_string(),
                other,
                other_label,
                other_schema: other_schema.to_string(),
                cap: SNAPSHOT_CAP,
            },
            Some(table) => Cmd::CompareData {
                schema: schema.to_string(),
                table,
                other,
                other_label,
                other_schema: other_schema.to_string(),
                limit,
            },
        };
        self.send(cmd, s);
        Ok(())
    }

    /// Picks up a finished snapshot or compare. Each slot is taken rather
    /// than read, so one answer opens one dialog.
    fn drain_schema_work(&mut self, cx: &mut ToolContext) {
        let (snapshot, compare, data) = {
            let mut sh = self.shared.lock();
            (
                std::mem::take(&mut sh.snapshot),
                std::mem::take(&mut sh.compare),
                std::mem::take(&mut sh.data_compare),
            )
        };
        let s = cx.services;

        match snapshot {
            Load::Ready(out) => match self.snapshot_for.take() {
                Some(SnapshotUse::Erd) => {
                    let doc = erd::build(&out.snap);
                    if doc.nodes.is_empty() {
                        cx.toast(ToastLevel::Info, s.t("db-erd-empty"));
                    } else {
                        let body = serde_json::json!({ "open_diagram": doc }).to_string();
                        cx.open(
                            "graphics",
                            Some(OpenRequest::Text {
                                mime: GRAPHICS_MIME.into(),
                                body,
                            }),
                        );
                        if out.skipped > 0 {
                            cx.toast(
                                ToastLevel::Info,
                                s.i18n.t_args(
                                    "db-snapshot-capped",
                                    &[("count", &out.skipped.to_string())],
                                ),
                            );
                        }
                    }
                }
                Some(SnapshotUse::ErdExport) => {
                    if out.snap.tables.is_empty() {
                        cx.toast(ToastLevel::Info, s.t("db-erd-empty"));
                    } else {
                        self.export_erd(&out.snap);
                    }
                }
                Some(SnapshotUse::Designer(uid)) => {
                    if let Some(d) = self.designers.iter_mut().find(|d| d.uid == uid) {
                        let want = d.original_name().map(str::to_string);
                        match want
                            .and_then(|n| out.snap.tables.iter().find(|t| t.name == n).cloned())
                        {
                            Some(t) => d.set_table(t),
                            None => d.fail(s.t("db-designer-gone")),
                        }
                    }
                }
                Some(SnapshotUse::Ddl) => {
                    let dialect = out.snap.engine;
                    let opts = ddlgen::Options::default();
                    let sql = ddlgen::script(&out.snap, dialect, &opts);
                    self.dialog = Some(Dialog::Ddl {
                        snap: Box::new(out.snap),
                        dialect,
                        opts,
                        sql,
                        skipped: out.skipped,
                    });
                }
                None => {}
            },
            Load::Failed(e) => {
                if let Some(SnapshotUse::Designer(uid)) = self.snapshot_for.take()
                    && let Some(d) = self.designers.iter_mut().find(|d| d.uid == uid)
                {
                    d.fail(e.clone());
                }
                self.snapshot_for = None;
                cx.toast(ToastLevel::Error, e);
            }
            Load::Idle | Load::Loading => {}
        }

        match compare {
            Load::Ready(out) => {
                let diffs = compare::schemas(&out.source, &out.target);
                self.dialog = Some(Dialog::Compare {
                    out: Box::new(out),
                    diffs,
                    migration: None,
                });
            }
            Load::Failed(e) => cx.toast(ToastLevel::Error, e),
            Load::Idle | Load::Loading => {}
        }

        match data {
            Load::Ready(out) => {
                let diffs = compare::rows(&out.source, &out.target, &out.columns);
                self.dialog = Some(Dialog::DataCompare {
                    out: Box::new(out),
                    diffs,
                    migration: None,
                });
            }
            Load::Failed(e) => cx.toast(ToastLevel::Error, e),
            Load::Idle | Load::Loading => {}
        }
    }

    // ---- depth programme, phase B: plans, inline edits, CSV import ----------

    /// The default schema an unqualified table name means.
    fn default_schema(&self) -> String {
        match self.engine.fixed_default_schema() {
            Some(d) => d.into(),
            // MySQL and ClickHouse: the current database; Oracle and Db2:
            // the current schema, which the session reports as its database.
            None => match &self.shared.lock().status {
                Some(Status::Ready(info)) => info.database.clone(),
                _ => String::new(),
            },
        }
    }

    /// The database the session is connected to, as the server reported it.
    fn connected_database(&self) -> String {
        match &self.shared.lock().status {
            Some(Status::Ready(info)) => info.database.clone(),
            _ => String::new(),
        }
    }

    /// Open the dialog that creates, renames or drops a schema or a
    /// database (FEAT-0104). It shows the statement and runs it through
    /// the query path, like the table designer's Apply.
    fn open_container(&mut self, level: ddlgen::Level, kind: ContainerKind, target: &str) {
        let connected = self.connected_database();
        let script = ddlgen::container_ddl(
            self.engine,
            level,
            &container_op(kind, target, "", false),
            ddlgen::ContainerCx {
                connected: &connected,
                manual_tx: self.state.manual_tx,
            },
        );
        self.dialog = Some(Dialog::Container {
            level,
            kind,
            target: target.to_string(),
            name: String::new(),
            cascade: false,
            script,
        });
    }

    /// Decide whether result `i` can be edited (docs/tools/database.md §8):
    /// it must read one table whose primary key is in the result. The
    /// table's columns come from the same introspection the schema
    /// browser uses, asked for once per table.
    fn ensure_editable(&mut self, i: usize, s: &Services) {
        if self.edits.contains_key(&i) || self.not_editable.contains_key(&i) {
            return;
        }
        let (sql, class, columns, running) = {
            let sh = self.shared.lock();
            let Some(r) = sh.results.get(i) else {
                return;
            };
            (r.sql.clone(), r.class, r.columns.clone(), r.running)
        };
        if running {
            return;
        }
        if class != Some(Class::Read) || plan::is_explain(&sql) {
            self.not_editable.insert(i, "db-edit-why-no-table");
            return;
        }
        if self.read_only_profile {
            self.not_editable.insert(i, "db-edit-why-read-only");
            return;
        }
        let Some(table) = export::source_table(&sql, self.engine) else {
            self.not_editable.insert(i, "db-edit-why-no-table");
            return;
        };
        let (schema, name) = match table.rsplit_once('.') {
            Some((sc, n)) => (sc.to_string(), n.to_string()),
            None => (self.default_schema(), table.clone()),
        };
        let node = format!("cols:{schema}.{name}");
        let state = self.shared.lock().nodes.get(&node).cloned();
        match state {
            None => {
                {
                    let mut sh = self.shared.lock();
                    sh.nodes.insert(node.clone(), Load::Loading);
                    sh.nodes_changed();
                }
                self.send(
                    Cmd::Introspect {
                        node,
                        scope: Scope::Columns {
                            schema,
                            table: name,
                        },
                    },
                    s,
                );
            }
            Some(Load::Loading) | Some(Load::Idle) => {}
            Some(Load::Failed(_)) => {
                self.not_editable.insert(i, "db-edit-why-no-key");
            }
            Some(Load::Ready(cols)) => match edit::key_columns(&columns, &cols) {
                Some(key_cols) => {
                    let target = edit::Target {
                        table: self.qualified(&schema, &name),
                        key_cols,
                    };
                    self.edits.insert(i, Edits::new(target));
                }
                None => {
                    self.not_editable.insert(i, "db-edit-why-no-key");
                }
            },
        }
    }

    fn begin_edit(&mut self, i: usize, row: usize, col: usize) {
        if !self.edits.contains_key(&i) {
            return;
        }
        let v = {
            let sh = self.shared.lock();
            sh.results[i]
                .rows
                .get(row)
                .and_then(|r| r.get(col))
                .cloned()
        };
        let Some(data) = v else { return };
        let current = self.edits[&i].value(row, col, &data).clone();
        self.dialog = Some(Dialog::EditCell {
            result: i,
            row,
            col,
            text: if current.is_null() {
                String::new()
            } else {
                current.display()
            },
            null: current.is_null(),
        });
    }

    fn apply_cell_edit(&mut self, i: usize, row: usize, col: usize, text: &str, null: bool) {
        let orig = {
            let sh = self.shared.lock();
            sh.results[i]
                .rows
                .get(row)
                .and_then(|r| r.get(col))
                .cloned()
        };
        let Some(orig) = orig else { return };
        let v = edit::parse_input(text, &orig, null);
        if let Some(e) = self.edits.get_mut(&i) {
            e.set(row, col, v, &orig);
        }
    }

    /// The pending changes of result `i` as SQL, one statement per line.
    fn edit_sql(&self, i: usize) -> String {
        let sh = self.shared.lock();
        let r = &sh.results[i];
        self.edits
            .get(&i)
            .map(|e| e.statements(&r.columns, &r.rows, self.engine).join("\n"))
            .unwrap_or_default()
    }

    /// Run the reviewed statements in one transaction, through the same
    /// guards as typed SQL. Manual-commit mode leaves the commit to the user.
    fn apply_edits(&mut self, _i: usize, sql: &str, s: &Services) {
        let script = if self.state.manual_tx {
            sql.to_string()
        } else {
            format!("BEGIN;\n{sql}\nCOMMIT;")
        };
        self.run_text(&script, usize::MAX, None, None, s);
    }

    /// The strip above the footer while edits are pending.
    fn edit_bar(&mut self, ui: &mut egui::Ui, i: usize, s: &Services, theme: &Theme) {
        let n = self.edits.get(&i).map_or(0, |e| e.len());
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(format!(
                    "{} {}",
                    ph::PENCIL_SIMPLE,
                    s.i18n.t_args("db-edit-pending", &[("n", &n.to_string())])
                ))
                .color(theme.warning),
            );
            if form::primary_button(
                ui,
                theme,
                &format!("{} {}", ph::LIST_CHECKS, s.t("db-edit-review")),
            )
            .clicked()
            {
                self.dialog = Some(Dialog::Review {
                    result: i,
                    sql: self.edit_sql(i),
                });
            }
            if ui
                .button(format!(
                    "{} {}",
                    ph::ARROW_COUNTER_CLOCKWISE,
                    s.t("db-edit-discard")
                ))
                .clicked()
                && let Some(e) = self.edits.get_mut(&i)
            {
                e.rows.clear();
            }
        });
    }

    /// Plan / Raw for an EXPLAIN result.
    fn plan_toggle(&mut self, ui: &mut egui::Ui, s: &Services) {
        hs_ui::toolbar::sub_strip(ui, |ui| {
            if hs_ui::form::add_selectable(
                ui,
                egui::Button::selectable(
                    !self.plan_raw,
                    format!("{} {}", ph::TREE_STRUCTURE, s.t("db-plan-tree")),
                ),
            )
            .clicked()
            {
                self.plan_raw = false;
            }
            if hs_ui::form::add_selectable(
                ui,
                egui::Button::selectable(
                    self.plan_raw,
                    format!("{} {}", ph::FILE_TEXT, s.t("db-plan-raw")),
                ),
            )
            .clicked()
            {
                self.plan_raw = true;
            }
        });
    }

    /// The plan tree (docs/tools/database.md §10). `false` when the rows
    /// are not a plan this build can draw, so the grid shows them.
    fn plan_view(&mut self, ui: &mut egui::Ui, i: usize, s: &Services, theme: &Theme) -> bool {
        let key = (self.seen_run, i);
        if !self.plans.contains_key(&key) {
            let (running, parsed) = {
                let sh = self.shared.lock();
                let r = &sh.results[i];
                (r.running, plan::parse(self.engine, &r.columns, &r.rows))
            };
            if running {
                return false;
            }
            self.plans.insert(key, parsed);
        }
        let Some(Some(plan)) = self.plans.get(&key).cloned() else {
            return false;
        };
        let running = self.shared.lock().running;
        ui.horizontal(|ui| {
            if ui
                .button(format!("{} {}", ph::COPY, s.t("db-plan-copy")))
                .clicked()
            {
                ui.ctx().copy_text(plan::to_text(&plan));
            }
            // SQLite has no ANALYZE form of EXPLAIN QUERY PLAN.
            if plan.execution_ms.is_none()
                && self.engine != Engine::Sqlite
                && ui
                    .add_enabled(
                        !running,
                        egui::Button::new(format!("{} {}", ph::TIMER, s.t("db-plan-analyze"))),
                    )
                    .tip(s.t("db-plan-analyze-tip"))
                    .clicked()
            {
                self.run(RunMode::ExplainAnalyze, s);
            }
            let muted = |t: String| egui::RichText::new(t).small().color(theme.text_muted);
            if let Some(p) = plan.planning_ms {
                ui.label(muted(
                    s.i18n
                        .t_args("db-plan-planning", &[("ms", &format!("{p:.3}"))]),
                ));
            }
            if let Some(e) = plan.execution_ms {
                ui.label(muted(
                    s.i18n
                        .t_args("db-plan-execution", &[("ms", &format!("{e:.3}"))]),
                ));
            }
        });
        egui::ScrollArea::both()
            .id_salt(("db-plan", self.seen_run, i))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (j, root) in plan.roots.iter().enumerate() {
                    plan_node(
                        ui,
                        theme,
                        s,
                        &plan,
                        root,
                        egui::Id::new(("db-plan-node", self.seen_run, i, j)),
                    );
                }
            });
        true
    }

    /// Refuse an import into `table` while the tab is read-only: asked before
    /// the file is, and again at the dialog's Import (BUG-0206).
    fn import_refused(&self, table: &str, s: &Services) -> bool {
        if self.read_only_profile || (self.protected && !self.writes_unlocked) {
            let why = if self.read_only_profile {
                "db-refused-read-only"
            } else {
                "db-refused-protected"
            };
            let msg = s.i18n.t_args(
                why,
                &[
                    ("class", &s.t(class_key(Class::Write))),
                    ("env", &self.env_name),
                ],
            );
            self.audit(s).refused("import", table, "", &msg);
            self.shared.lock().messages.push((false, msg));
            return true;
        }
        false
    }

    /// Import CSV… on a table of the schema tree.
    fn start_import(&mut self, schema: &str, name: &str, s: &Services) {
        if self.import_refused(&format!("{schema}.{name}"), s) {
            return;
        }
        self.file_ask.ask(
            DbAsk::Import {
                schema: schema.to_string(),
                name: name.to_string(),
            },
            || {
                hs_core::file_dialog::Dialog::new()
                    .add_filter("CSV", &["csv", "tsv", "txt"])
                    .pick_file()
            },
        );
    }

    /// Import CSV…, once the file is picked.
    fn import_from(&mut self, schema: &str, name: &str, path: PathBuf, s: &Services) {
        let first = std::fs::File::open(&path)
            .ok()
            .and_then(|f| {
                use std::io::BufRead;
                std::io::BufReader::new(f)
                    .lines()
                    .next()
                    .and_then(|l| l.ok())
            })
            .unwrap_or_default();
        let opts = import::Options {
            delimiter: import::sniff_delimiter(&first),
            ..Default::default()
        };
        let preview = import::preview(&path, &opts, 5);
        let node = format!("cols:{schema}.{name}");
        {
            let mut sh = self.shared.lock();
            sh.nodes.insert(node.clone(), Load::Loading);
            sh.nodes_changed();
        }
        self.send(
            Cmd::Introspect {
                node: node.clone(),
                scope: Scope::Columns {
                    schema: schema.to_string(),
                    table: name.to_string(),
                },
            },
            s,
        );
        self.dialog = Some(Dialog::Import(ImportState {
            table: self.qualified(schema, name),
            label: format!("{schema}.{name}"),
            node,
            path,
            opts,
            preview,
            columns: None,
            mapping: Vec::new(),
        }));
    }

    fn import_job(&self, st: ImportState, s: &Services) {
        if self.import_refused(&st.label, s) {
            return;
        }
        let Some(cfg) = self.resolved_cfg(s) else {
            return;
        };
        let Some(columns) = st.columns else { return };
        let shared = self.shared.clone();
        let done = s.i18n.t_args(
            "db-import-done",
            &[("rows", "{rows}"), ("table", &st.label)],
        );
        let title = format!(
            "Import {}",
            st.path.file_name().unwrap_or_default().to_string_lossy()
        );
        let (path, table, mapping, opts) = (st.path, st.table, st.mapping, st.opts);
        let (audit, label) = (self.audit(s), st.label);
        s.jobs.spawn(title, "db", move |h| async move {
            let cfg = cfg.await?;
            let h2 = h.clone();
            let out = import::run(cfg, &path, &table, &columns, &mapping, &opts, move |n| {
                h2.set_message(format!("{n} rows"));
                !h2.is_cancelled()
            })
            .await;
            let rows = out
                .as_ref()
                .map_or(String::new(), |o| format!("{} rows", o.rows));
            audit.done("import", &label, &rows, &out);
            let out = out?;
            shared
                .lock()
                .messages
                .push((true, done.replace("{rows}", &out.rows.to_string())));
            Ok(())
        });
    }

    /// The resolved connection for a second session (exports, imports): the
    /// tab's own config, or a fresh tunnel when the profile goes through SSH.
    fn resolved_cfg(&self, s: &Services) -> Option<CfgFuture> {
        let mut cfg = self.export_cfg.clone()?;
        if !cfg.host.is_empty() {
            return Some(Box::pin(async move { Ok(cfg) }));
        }
        let fields = self.state.conn_id.as_ref().and_then(|id| {
            s.connections
                .read()
                .by_id(id)
                .map(|c| DbFields::from_table(&c.fields))
        })?;
        let rx = s
            .tunnels
            .ensure_local_forward(&fields.tunnel_ssh, &fields.host, fields.port);
        Some(Box::pin(async move {
            let port = rx
                .await
                .map_err(|_| "the SSH tunnel stopped".to_string())?
                .map_err(|e| e.to_string())?;
            cfg.host = "127.0.0.1".into();
            cfg.port = port;
            Ok(cfg)
        }))
    }
}

/// One node of the plan tree, open by default, coloured by its heat.
fn plan_node(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    plan: &plan::Plan,
    n: &plan::Node,
    id: egui::Id,
) {
    let heat = plan.heat(n);
    let color = if heat > 0.66 {
        theme.error
    } else if heat > 0.33 {
        theme.warning
    } else {
        theme.text
    };
    let mut facts = Vec::new();
    if let Some(c) = n.cost {
        facts.push(format!("{} {c:.2}", s.t("db-plan-cost")));
    }
    if let Some(r) = n.rows {
        facts.push(format!("{} {r:.0}", s.t("db-plan-rows")));
    }
    if let Some(r) = n.actual_rows {
        facts.push(format!("{} {r:.0}", s.t("db-plan-actual")));
    }
    if let Some(t) = n.time_ms {
        facts.push(format!("{} {t:.3} ms", s.t("db-plan-time")));
    }
    let title = egui::RichText::new(if facts.is_empty() {
        n.label.clone()
    } else {
        format!("{}   {}", n.label, facts.join(" · "))
    })
    .color(color);
    egui::CollapsingHeader::new(title)
        .id_salt(id)
        .default_open(true)
        .show(ui, |ui| {
            for (k, v) in &n.detail {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(format!("{k}:"))
                            .small()
                            .color(theme.text_muted),
                    );
                    ui.label(egui::RichText::new(v).small().monospace());
                });
            }
            for (j, c) in n.children.iter().enumerate() {
                plan_node(ui, theme, s, plan, c, id.with(j));
            }
        });
}

impl Tool for DbTool {
    fn wants_home_tab(&self) -> bool {
        true
    }

    /// The query tabs are in sight once the connection is up.
    fn inner_tabs(&self) -> bool {
        self.cmd.is_some() && self.conn_error.is_none()
    }

    fn home_is_dashboard(&self) -> bool {
        true
    }

    /// What this tab is: the engine, and the query being edited.
    fn subtitle(&self) -> Option<String> {
        let engine = self.engine.label().to_string();
        match self.query_name.as_deref() {
            Some(q) if !q.is_empty() => Some(format!("{engine} · {q}")),
            _ => Some(engine),
        }
    }

    fn descriptor(&self) -> &ToolDescriptor {
        &DESCRIPTOR
    }

    /// The connection, which engine it is, what the server reported and
    /// the session it is on.
    fn header(&self) -> Option<hs_core::tool::ToolHeader> {
        if self.conn_name.is_empty() {
            return None;
        }
        let version = match self.shared.lock().status.clone() {
            Some(Status::Ready(info)) => info.version,
            _ => String::new(),
        };
        Some(
            hs_ui::icons::conn_icon("db", self.engine.id())
                .header(self.conn_name.clone())
                .fact("Database", self.engine.label())
                .fact("Version", version)
                .fact("Session", self.session_label.clone()),
        )
    }

    fn title(&self) -> Cow<'_, str> {
        let file = self
            .state
            .query_file
            .as_ref()
            .and_then(|_| self.query_name.clone());
        match (file, self.conn_name.is_empty()) {
            (Some(f), false) => Cow::Owned(format!("{f} — {}", self.conn_name)),
            (Some(f), true) => Cow::Owned(f),
            (None, false) => Cow::Owned(self.conn_name.clone()),
            (None, true) => Cow::Borrowed("Database"),
        }
    }

    /// The engine's own mark, so a strip of database tabs says which
    /// server each one is.
    fn tab_icon(&self) -> Option<&'static str> {
        if self.conn_name.is_empty() {
            return None;
        }
        Some(hs_ui::icons::connection_icon("db", self.engine.id()))
    }

    /// The product's logo on the tab, where it has one (CR-0036).
    fn tab_icon_uri(&self) -> Option<String> {
        self.tab_icon()?;
        hs_ui::icons::conn_icon("db", self.engine.id()).uri()
    }

    /// The product's colour for the tab's glyph, where it has no logo.
    fn tab_icon_colour(&self) -> Option<egui::Color32> {
        self.tab_icon()?;
        hs_ui::icons::conn_icon("db", self.engine.id()).brand()
    }

    fn dirty(&self) -> bool {
        self.shared.lock().in_tx || (self.state.query_file.is_some() && self.doc().buf.dirty())
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        // The toolbar is drawn before the pane, and offers verbs.
        self.follow_environment(cx.services);
        let s = cx.services;
        let theme = Theme::from_settings(&s.settings.read().appearance);
        let ready = self.ready();
        let (running, in_tx) = {
            let sh = self.shared.lock();
            (sh.running, sh.in_tx)
        };
        let km = s.shortcuts.read();
        let sc = |a: &str| km.get(a).map(|c| c.display()).unwrap_or_default();
        let btn = |ui: &mut egui::Ui, enabled: bool, icon: &str, key: &str, tip: String| {
            hs_ui::toolbar::btn_enabled(ui, &theme, enabled, icon, &s.t(key))
                .tip(tip)
                .clicked()
        };
        // The schema column can be hidden, as the Editor's project column
        // can (CR-0069); a show/hide toggle is the toolbar's first item
        // (CR-0073).
        hs_ui::toolbar::toggle(
            ui,
            &theme,
            &mut self.show_schema,
            ph::SIDEBAR_SIMPLE,
            &s.t("db-schema-column"),
        )
        .tip(s.t("db-schema-column-tip"));
        ui.separator();
        if btn(
            ui,
            ready && !running,
            ph::PLAY,
            "db-run",
            s.i18n.t_args("db-run-tip", &[("key", &sc("run"))]),
        ) {
            self.run(RunMode::Current, s);
        }
        if btn(
            ui,
            ready && !running,
            ph::FAST_FORWARD,
            "db-run-script",
            s.i18n
                .t_args("db-run-script-tip", &[("key", &sc("db.run_script"))]),
        ) {
            self.run(RunMode::Script, s);
        }
        if btn(ui, running, ph::STOP, "db-cancel", s.t("db-cancel-tip")) {
            self.cancel();
        }
        if btn(
            ui,
            ready && !running,
            ph::TREE_STRUCTURE,
            "db-explain",
            s.i18n
                .t_args("db-explain-tip", &[("key", &sc("db.explain"))]),
        ) {
            self.run(RunMode::Explain, s);
        }
        if btn(
            ui,
            !running,
            ph::TEXT_ALIGN_LEFT,
            "db-prettify",
            s.t("db-prettify-tip"),
        ) {
            self.prettify();
        }
        drop(km);
        ui.separator();
        let tx_label = if self.state.manual_tx {
            s.t("db-tx-manual")
        } else {
            s.t("db-tx-auto")
        };
        hs_ui::toolbar::label(ui, s.t("db-tx-label"));
        egui::ComboBox::from_id_salt(self.id.with("tx"))
            .selected_text(tx_label)
            .width(110.0)
            .show_ui(ui, |ui| {
                hs_ui::form::selectable_value(
                    ui,
                    &mut self.state.manual_tx,
                    false,
                    s.t("db-tx-auto"),
                );
                hs_ui::form::selectable_value(
                    ui,
                    &mut self.state.manual_tx,
                    true,
                    s.t("db-tx-manual"),
                );
            });
        if self.state.manual_tx || in_tx {
            if btn(
                ui,
                in_tx && !running,
                ph::CHECK,
                "db-commit",
                s.t("db-commit-tip"),
            ) {
                self.control("COMMIT", s);
            }
            if btn(
                ui,
                in_tx && !running,
                ph::ARROW_COUNTER_CLOCKWISE,
                "db-rollback",
                s.t("db-rollback-tip"),
            ) {
                self.control("ROLLBACK", s);
            }
            if in_tx {
                hs_ui::toolbar::status(
                    ui,
                    &theme,
                    theme.warning,
                    ph::HOURGLASS,
                    &s.t("db-tx-pending"),
                );
            }
        }
        ui.separator();
        let limit_text = |l: usize| {
            if l == 0 {
                s.t("db-no-limit")
            } else {
                s.i18n.t_args("db-limit-n", &[("n", &l.to_string())])
            }
        };
        hs_ui::toolbar::label(ui, s.t("db-limit-label"));
        egui::ComboBox::from_id_salt(self.id.with("limit"))
            .selected_text(limit_text(self.state.limit))
            .width(100.0)
            .show_ui(ui, |ui| {
                for &l in LIMITS {
                    hs_ui::form::selectable_value(ui, &mut self.state.limit, l, limit_text(l));
                }
            });
        let timeout_text = |t: u64| {
            if t == 0 {
                s.t("db-no-timeout")
            } else if t.is_multiple_of(60) {
                s.i18n
                    .t_args("db-timeout-min", &[("n", &(t / 60).to_string())])
            } else {
                s.i18n.t_args("db-timeout-sec", &[("n", &t.to_string())])
            }
        };
        hs_ui::toolbar::label(ui, s.t("db-timeout-label"));
        egui::ComboBox::from_id_salt(self.id.with("timeout"))
            .selected_text(timeout_text(self.state.timeout_secs))
            .width(100.0)
            .show_ui(ui, |ui| {
                for &t in TIMEOUTS {
                    hs_ui::form::selectable_value(
                        ui,
                        &mut self.state.timeout_secs,
                        t,
                        timeout_text(t),
                    );
                }
            });
        ui.separator();
        if self.read_only_profile {
            hs_ui::toolbar::status(ui, &theme, theme.text_muted, ph::LOCK, &s.t("db-read-only"))
                .tip(s.t("db-read-only-tip"));
        } else if self.protected {
            if self.writes_unlocked {
                hs_ui::toolbar::status(
                    ui,
                    &theme,
                    theme.env_prod,
                    ph::LOCK_OPEN,
                    &s.t("db-writes-allowed"),
                );
            } else if ui
                .button(format!("{} {}", ph::LOCK, s.t("db-allow-writes")))
                .tip(
                    s.i18n
                        .t_args("db-allow-writes-tip", &[("env", &self.env_name)]),
                )
                .clicked()
            {
                self.dialog = Some(Dialog::AllowWrites);
            }
        }
        if btn(
            ui,
            true,
            ph::FLOPPY_DISK,
            "db-save-query",
            s.t("db-save-query-tip"),
        ) {
            self.run_command("file.save", cx);
        }
        hs_ui::toolbar::hard_right(ui, |ui| {
            // The assistant is the same control in every tool, so it sits in
            // the same place: hard right of the toolbar.
            if ui
                .button(format!("{} {}", ph::SPARKLE, s.t("ai-assistant")))
                .tip(s.t("ai-shared-button-tip"))
                .clicked()
            {
                self.assistant.toggle("SQL");
            }
        });
    }

    fn sidebar(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) -> bool {
        let s = cx.services;
        let theme = Theme::from_settings(&s.settings.read().appearance);
        // Add Database, and Refresh Schema once a session is open. Both
        // labelled, under a title that names the activity rather than
        // repeating "connections" (owner's standard, CR-0030).
        let (add, add_tip, refresh) = (
            s.t("db-add-database"),
            s.t("db-new-profile"),
            s.t("db-refresh-schema"),
        );
        let mut actions = vec![form::SideAction {
            icon: ph::PLUS,
            label: &add,
            tip: &add_tip,
        }];
        if self.cmd.is_some() {
            actions.push(form::SideAction {
                icon: ph::ARROW_CLOCKWISE,
                label: &refresh,
                tip: "",
            });
        }
        match form::sidebar_head(ui, &theme, &s.t("db-sidebar-title"), &actions) {
            Some(0) => cx.actions.push(Action::RunCommand {
                id: "settings:connection:new:db".into(),
            }),
            Some(1) => self.refresh_schema(s),
            _ => {}
        }
        // The engine's own mark, so PostgreSQL and MySQL are told apart
        // in the list as well as in the subtitle.
        let profiles: Vec<(String, String, String, bool, hs_ui::icons::ConnIcon)> = s
            .connections
            .read()
            .of_kind("db")
            .map(|c| {
                let f = DbFields::from_table(&c.fields);
                let icon = hs_ui::icons::conn_icon("db", &f.engine);
                (c.id.clone(), c.name.clone(), f.label(), c.pinned, icon)
            })
            .collect();
        if profiles.is_empty() {
            form::note(ui, &theme, ph::LIGHTBULB, &s.t("db-no-profiles"));
            return true;
        }
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let mut reorder = hs_ui::reorder::Reorder::new("db-profiles");
                let mut open_profile: Option<(String, bool)> = None;
                let mut pin: Option<(String, bool)> = None;
                // Edit This Connection takes the user to the profile's own
                // form in Settings, selected and ready: one place manages a
                // connection, and the sidebar is where they are looking.
                let mut edit: Option<String> = None;
                let mut remove: Option<String> = None;
                for (i, (id, name, label, is_pinned, icon)) in profiles.iter().enumerate() {
                    let selected = self.state.conn_id.as_deref() == Some(id.as_str());
                    reorder.row(ui, i, |ui| {
                        let row = form::connection_row(
                            ui,
                            &theme,
                            selected,
                            *icon,
                            name,
                            Some(label),
                            *is_pinned,
                            form::RowMenuLabels {
                                pin: &s.t("conn-pin-home"),
                                unpin: &s.t("conn-unpin-home"),
                                edit: &s.t("conn-edit"),
                                remove: &s.t("conn-remove"),
                            },
                        );
                        if row.response.tip(s.t("db-open-profile")).clicked() {
                            open_profile = Some((id.clone(), selected));
                        }
                        if let Some(p) = row.pin {
                            pin = Some((id.clone(), p));
                        }
                        if row.edit {
                            edit = Some(id.clone());
                        }
                        if row.remove {
                            remove = Some(id.clone());
                        }
                    });
                    ui.add_space(2.0);
                    if !selected {
                        continue;
                    }
                    // The schema itself is a column of its own beside the
                    // tab's content, not a block nested under this row: it
                    // is what the connection is *for*, and it has to stay
                    // when the sidebar is hidden.
                }
                if let Some((id, p)) = pin
                    && let Err(e) = s.connections.write().set_pinned(&id, p)
                {
                    cx.toast(hs_core::tool::ToastLevel::Error, e.to_string());
                }
                if let Some(id) = edit {
                    cx.actions.push(hs_core::tool::Action::RunCommand {
                        id: format!("settings:connection:{id}"),
                    });
                }
                // Remove From List: the shell asks first (FEAT-0094).
                if let Some(id) = remove {
                    cx.actions.push(hs_core::tool::Action::RunCommand {
                        id: format!("connection:remove:{id}"),
                    });
                }
                if let Some((from, to)) = reorder.finish(ui, theme.accent) {
                    if let Err(e) = s.connections.write().reorder(&["db"], from, to) {
                        cx.toast(hs_core::tool::ToastLevel::Error, e.to_string());
                    }
                    ui.ctx().request_repaint();
                }
                // The shell decides which tab this lands in: the one
                // already bound to the profile, this one if it holds no
                // connection, or a new one.
                if let Some((id, selected)) = open_profile
                    && !selected
                {
                    cx.open("db", Some(OpenRequest::Connection { id }));
                }
            });
        self.tree_menu(ui, cx);
        true
    }

    fn ui(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        self.tab_id = cx.tab_id;
        self.follow_environment(cx.services);
        self.take_file_answer(cx);
        // Keep the editor and the grid clear of the pane's focus border.
        egui::Frame::NONE
            .inner_margin(egui::Margin::symmetric(4, 2))
            .show(ui, |ui| self.body(ui, cx));
    }

    fn speakable(&self) -> Vec<hs_core::tool::Speakable> {
        let mut out = Vec::new();
        if let Some(Dialog::Cell { title, text, .. }) = &self.dialog {
            out.push(hs_core::tool::Speakable::new(
                format!("Cell: {title}"),
                text.clone(),
            ));
        }
        let sel = hs_editor::view::selected_text(&self.doc().buf, &self.doc().cursors);
        if !sel.trim().is_empty() {
            out.push(hs_core::tool::Speakable::new("Selected SQL", sel));
        }
        let query = self.doc().buf.text();
        if !query.trim().is_empty() {
            out.push(hs_core::tool::Speakable::new("Query", query));
        }
        if let Some(a) = self.assistant.last_answer() {
            out.push(hs_core::tool::Speakable::new("Assistant's last answer", a));
        }
        out
    }

    fn printable(&self) -> Option<hs_core::tool::Printable> {
        let sh = self.shared.lock();
        let mut html = String::new();
        let query = self.doc().buf.text();
        if !query.trim().is_empty() {
            html.push_str("<h2>Query</h2>");
            html.push_str(&hs_core::html::pre(&query));
        }
        for r in &sh.results {
            if r.columns.is_empty() && r.error.is_none() {
                continue;
            }
            html.push_str("<h2>Result</h2>");
            html.push_str(&hs_core::html::pre(&r.sql));
            if let Some(e) = &r.error {
                html.push_str(&format!(
                    "<p style=\"color:#c62a2a\">{}</p>",
                    hs_core::html::escape(&e.to_string())
                ));
            }
            if !r.columns.is_empty() {
                let headers: Vec<String> = r.columns.iter().map(|c| c.name.clone()).collect();
                let rows: Vec<Vec<String>> = r
                    .rows
                    .iter()
                    .take(5000)
                    .map(|row| row.iter().map(|v| v.display()).collect())
                    .collect();
                html.push_str(&hs_core::html::table(&headers, &rows));
                if r.rows.len() > 5000 {
                    html.push_str("<p>… first 5000 rows</p>");
                }
            }
        }
        if html.is_empty() {
            return None;
        }
        Some(hs_core::tool::Printable {
            title: format!("SQL · {}", self.conn_name),
            subtitle: self.engine.label().to_string(),
            html,
        })
    }

    fn commands(&self) -> Vec<CommandDescriptor> {
        self.command_list()
    }

    fn run_command(&mut self, id: &str, cx: &mut ToolContext) -> bool {
        // A shortcut or the palette sends a verb without a control.
        self.follow_environment(cx.services);
        self.command(id, cx)
    }

    fn save_state(&self) -> serde_json::Value {
        let mut st = self.state.clone();
        st.sql = self.doc().buf.text();
        st.queries = self.docs.iter().map(|d| d.file.clone()).collect();
        st.texts = self
            .docs
            .iter()
            .map(|d| {
                (d.file.is_none() || d.buf.dirty())
                    .then(|| d.buf.text())
                    .filter(|t| !t.is_empty() && t.len() <= KEPT_TEXT_MAX)
            })
            .collect();
        serde_json::to_value(&st).unwrap_or_default()
    }

    fn current_connection(&self) -> Option<&str> {
        self.state.conn_id.as_deref()
    }

    /// The saved query, for the notes about it (FEAT-0242).
    fn note_subject(&self) -> Option<hs_core::tool::NoteSubject> {
        let file = self.state.query_file.clone()?;
        Some(hs_core::tool::NoteSubject {
            uri: format!("{QUERY_URI}{file}"),
            title: self.query_name.clone().unwrap_or_else(|| file.clone()),
            connection: self.state.conn_id.clone(),
            file: Some(file),
        })
    }

    fn current_uri(&self) -> Option<String> {
        self.state
            .query_file
            .as_ref()
            .map(|f| format!("{QUERY_URI}{f}"))
    }

    fn on_close(&mut self) -> CloseDecision {
        if self.dirty() {
            CloseDecision::AskUnsavedChanges
        } else {
            CloseDecision::Close
        }
    }

    fn open(&mut self, item: OpenRequest, cx: &mut ToolContext) -> bool {
        match item {
            OpenRequest::Connection { id } => {
                if self.state.conn_id.as_deref() == Some(&id) {
                    if self.cmd.is_none() {
                        self.connect(cx.services);
                    }
                } else if self.state.conn_id.is_none() {
                    self.state.conn_id = Some(id);
                    self.connect(cx.services);
                } else {
                    cx.open("db", Some(OpenRequest::Connection { id }));
                }
                true
            }
            OpenRequest::Sql { connection, sql } => {
                // A tab with nothing in it takes the query; a busy one
                // keeps its work and a new tab gets the request.
                if self.state.conn_id.is_none() && self.doc().buf.text().trim().is_empty() {
                    self.doc_mut().buf = Buffer::from_text(&sql);
                    if let Some(id) = connection {
                        self.state.conn_id = Some(id);
                        self.connect(cx.services);
                    }
                } else {
                    cx.open_new_tab("db", Some(OpenRequest::Sql { connection, sql }));
                }
                true
            }
            OpenRequest::File { uri, .. } if uri.ends_with(".sql") => {
                let path = match uri.strip_prefix(QUERY_URI) {
                    // Already in this tab, with whatever was typed since.
                    Some(rel) if self.state.query_file.as_deref() == Some(rel) => return true,
                    Some(rel) => cx.services.workspace.read().root().join(rel),
                    None => PathBuf::from(uri.strip_prefix("file://").unwrap_or(&uri)),
                };
                if self.state.conn_id.is_none() && self.doc().buf.text().trim().is_empty()
                    || self.state.query_file.is_none() && self.doc().buf.text().trim().is_empty()
                {
                    self.open_saved(cx.services, &path)
                } else {
                    cx.open("db", Some(OpenRequest::File { uri, line: None }));
                    true
                }
            }
            _ => false,
        }
    }

    fn on_event(&mut self, ev: &Event, cx: &mut ToolContext) {
        match ev {
            Event::SettingsChanged => {
                let st = cx.services.settings.read();
                for d in &mut self.docs {
                    d.view.font_size = st.editor.font_size;
                    d.view.right_click_copy_paste = st.editor.right_click_copy_paste;
                }
            }
            Event::ConnectionsChanged
                if self.state.conn_id.is_some() && !self.shared.lock().running =>
            {
                // A changed profile (host, password, read-only) applies on
                // the next connect; reconnect now unless a transaction is open.
                if !self.shared.lock().in_tx {
                    self.connect(cx.services);
                }
            }
            Event::VaultUnlocked if self.waiting_for_vault => self.connect(cx.services),
            Event::EnvironmentSwitched { .. }
                if self.state.conn_id.is_some() && self.env_id.is_none() =>
            {
                // Unbound profile: the active environment decides the
                // guards and the {{variables}}. Under a running statement
                // or an open transaction the reconnect waits for `ui`
                // rather than being dropped (BUG-0108).
                self.writes_unlocked = false;
                if self.busy() {
                    self.reconnect_due = true;
                } else {
                    self.connect(cx.services);
                }
            }
            _ => {}
        }
    }
}

impl DbTool {
    /// The schema column: what server this is, a filter, and the tree of
    /// its objects. It lives beside the editor rather than inside the
    /// sidebar, so hiding the connections list does not take the schema
    /// with it — the sidebar is for choosing a server, this is for working
    /// in one. Owner's requirement, 2026-10-17.
    fn schema_column(&mut self, ui: &mut egui::Ui, theme: &Theme, cx: &mut ToolContext) {
        let s = cx.services;
        match self.shared.lock().status.clone() {
            Some(Status::Connecting) => {
                ui.label(egui::RichText::new(s.t("db-connecting")).weak());
            }
            // The server's version and database are in the header band
            // above; repeating them here was the same answer twice
            // (owner's requirement, 2026-10-26).
            Some(Status::Ready(_)) => {}
            Some(Status::Failed(e)) => {
                ui.colored_label(theme.error, e);
            }
            _ => {}
        }
        ui.add_space(4.0);
        ui.add(
            hs_ui::form::line_edit(&mut self.tree_filter)
                .hint_text(s.t("db-filter-objects"))
                .desired_width(f32::INFINITY),
        );
        ui.add_space(2.0);
        // The tree takes the upper half; saved queries and history share
        // the rest, so neither pushes the other off the column.
        let tree_h = (ui.available_height() * 0.55).max(120.0);
        egui::ScrollArea::vertical()
            .id_salt("db-schema-column")
            .max_height(tree_h)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                self.refresh_schema_tree(s);
                let resp = tree::show(ui, theme, &mut self.tree, &self.schema_tree.1);
                for id in resp.load {
                    self.load_node(&id, s);
                }
                if let Some(id) = resp.double_clicked {
                    let parts: Vec<&str> = id.split(SEP).collect();
                    if let ["o", schema, kind, name] = parts.as_slice()
                        && (*kind == "table" || *kind == "view")
                    {
                        let q = self.qualified(schema, name);
                        self.run_in_new_tab(&format!("SELECT * FROM {q}"), s);
                    }
                }
                if let Some(id) = resp.secondary
                    && let Some(pos) = ui.input(|i| i.pointer.interact_pos())
                {
                    self.menu = Some((id, pos));
                }
            });
        self.queries_section(ui, theme, cx);
    }

    /// Saved queries and history, under the schema in the same column.
    /// They belong to the connection, not to the list of connections, and
    /// a reader reaches for a saved query far more often than for a line
    /// of history — so Saved Queries goes first. Owner's requirement,
    /// 2026-10-17.
    fn queries_section(&mut self, ui: &mut egui::Ui, theme: &Theme, cx: &mut ToolContext) {
        let s = cx.services;
        // Material icons on: saved queries and history wear the query
        // tab's picture; off, the glyphs they always had.
        let query_image = s
            .settings
            .read()
            .appearance
            .material_icons("db")
            .then(|| hs_ui::fileicons::for_file("query.sql"));
        ui.add_space(8.0);
        ui.separator();
        ui.add_space(6.0);
        egui::ScrollArea::vertical()
            .id_salt("db-queries-section")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                egui::CollapsingHeader::new(format!(
                    "{} {}",
                    ph::BOOKMARK_SIMPLE,
                    s.t("db-saved-queries")
                ))
                .id_salt("db-saved")
                .default_open(true)
                .show(ui, |ui| {
                    if self.saved.is_empty() {
                        ui.label(egui::RichText::new(s.t("db-saved-empty")).weak());
                    }
                    let mut open = None;
                    for q in &self.saved {
                        let current = self
                            .state
                            .query_file
                            .as_ref()
                            .is_some_and(|f| q.path.ends_with(f));
                        let r = with_row_image(ui, query_image.as_ref(), |ui| {
                            let label = if query_image.is_some() {
                                q.name.clone()
                            } else {
                                format!("{} {}", ph::FILE_SQL, q.name)
                            };
                            hs_ui::form::selectable_label(ui, current, label)
                        });
                        if r.clicked() {
                            open = Some(q.path.clone());
                        }
                        r.context_menu(|ui| {
                            if ui
                                .button(format!(
                                    "{} {}",
                                    hs_ui::icons::TRASH,
                                    s.t("db-delete-query")
                                ))
                                .clicked()
                            {
                                self.list_confirm = Some(ListConfirm::DeleteQuery {
                                    path: q.path.clone(),
                                    name: q.name.clone(),
                                });
                                ui.close();
                            }
                        });
                    }
                    if let Some(p) = open {
                        // A saved query opens as another query tab on this
                        // connection, unless the one in front is empty and
                        // unsaved -- no reason to leave a blank tab behind.
                        let busy =
                            self.doc().file.is_some() || !self.doc().buf.text().trim().is_empty();
                        if busy {
                            self.new_query(s);
                        }
                        self.open_saved(s, &p);
                    }
                });

                ui.add_space(6.0);
                ui.separator();
                ui.add_space(6.0);
                let history_empty = self.history_rows.lock().is_empty();
                egui::CollapsingHeader::new(format!(
                    "{} {}",
                    ph::CLOCK_COUNTER_CLOCKWISE,
                    s.t("db-history")
                ))
                .id_salt("db-history")
                .default_open(false)
                .show(ui, |ui| {
                    if ui
                        .add(
                            hs_ui::form::line_edit(&mut self.history_search)
                                .hint_text(s.t("db-history-search"))
                                .desired_width(f32::INFINITY),
                        )
                        .changed()
                    {
                        self.reload_history(s);
                    }
                    let rows = self.history_rows.lock().clone();
                    if rows.is_empty() {
                        ui.label(egui::RichText::new(s.t("db-history-empty")).weak());
                    }
                    for h in rows.iter().take(50) {
                        let icon = if h.status == "ok" {
                            egui::RichText::new(ph::CHECK).color(theme.success)
                        } else {
                            egui::RichText::new(ph::X).color(theme.error)
                        };
                        let when = h
                            .created_at
                            .get(..16)
                            .unwrap_or(&h.created_at)
                            .replace('T', " ");
                        let r = with_row_image(ui, query_image.as_ref(), |ui| {
                            ui.add(
                                egui::Button::new({
                                    let mut job = egui::text::LayoutJob::default();
                                    icon.append_to(
                                        &mut job,
                                        ui.style(),
                                        egui::FontSelection::Default,
                                        egui::Align::Center,
                                    );
                                    egui::RichText::new(format!(" {}", short_sql(&h.sql)))
                                        .append_to(
                                            &mut job,
                                            ui.style(),
                                            egui::FontSelection::Default,
                                            egui::Align::Center,
                                        );
                                    job
                                })
                                .frame(false)
                                .truncate(),
                            )
                        })
                        .tip(format!("{when} · {} ms\n{}", h.duration_ms, h.sql));
                        if r.clicked() {
                            let sql = if h.sql.trim_end().ends_with(';') {
                                h.sql.clone()
                            } else {
                                format!("{};", h.sql)
                            };
                            self.insert_text(&sql);
                        }
                        r.context_menu(|ui| {
                            if ui
                                .button(format!(
                                    "{} {}",
                                    hs_ui::icons::TRASH,
                                    s.t("db-history-remove")
                                ))
                                .clicked()
                            {
                                self.list_confirm = Some(ListConfirm::RemoveHistory(h.id));
                                ui.close();
                            }
                            if ui
                                .button(format!("{} {}", ph::BROOM, s.t("db-history-clear")))
                                .clicked()
                            {
                                self.list_confirm = Some(ListConfirm::ClearHistory);
                                ui.close();
                            }
                        });
                    }
                })
                .header_response
                .context_menu(|ui| {
                    if ui
                        .add_enabled(
                            !history_empty,
                            egui::Button::new(format!("{} {}", ph::BROOM, s.t("db-history-clear"))),
                        )
                        .clicked()
                    {
                        self.list_confirm = Some(ListConfirm::ClearHistory);
                        ui.close();
                    }
                });
            });
        ui.add_space(6.0);
        self.list_confirm_ui(ui, theme, s);
    }

    /// The confirmation behind Delete Query, Remove from History and Clear
    /// History (CR-0067).
    fn list_confirm_ui(&mut self, ui: &mut egui::Ui, theme: &Theme, s: &Services) {
        let Some(c) = &self.list_confirm else {
            return;
        };
        let (title, body, ok) = match c {
            ListConfirm::DeleteQuery { name, .. } => (
                s.t("db-delete-query"),
                s.i18n
                    .t_args("db-delete-query-body", &[("name", name.as_str())]),
                s.t("delete"),
            ),
            ListConfirm::RemoveHistory(_) => (
                s.t("db-history-remove"),
                s.t("db-history-remove-body"),
                s.t("remove"),
            ),
            ListConfirm::ClearHistory => (
                s.t("db-history-clear"),
                s.i18n.t_args(
                    "db-history-clear-body",
                    &[("conn", self.conn_name.as_str())],
                ),
                s.t("db-history-clear"),
            ),
        };
        match hs_ui::dialog::confirm(
            ui.ctx(),
            theme,
            "db-list-confirm",
            &title,
            &body,
            &ok,
            &s.t("cancel"),
            true,
        ) {
            hs_ui::dialog::DialogResult::Open => {}
            hs_ui::dialog::DialogResult::Cancel => self.list_confirm = None,
            hs_ui::dialog::DialogResult::Ok => match self.list_confirm.take() {
                Some(ListConfirm::DeleteQuery { path, .. }) => self.delete_saved(s, &path),
                Some(ListConfirm::RemoveHistory(id)) => {
                    self.change_history(s, move |h, _| h.remove(id));
                }
                Some(ListConfirm::ClearHistory) => {
                    self.change_history(s, |h, conn| h.clear(conn));
                }
                None => {}
            },
        }
    }

    /// Delete a saved query's file and reload the list. A query tab that
    /// held it keeps its text but becomes Untitled and unsaved.
    fn delete_saved(&mut self, s: &Services, path: &Path) {
        if let Err(e) = delete_saved_file(path) {
            self.shared.lock().messages.push((
                false,
                s.i18n
                    .t_args("db-delete-query-failed", &[("error", &e.to_string())]),
            ));
            return;
        }
        let root = s.workspace.read().root().to_path_buf();
        let rel = path
            .strip_prefix(&root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/");
        for d in self.docs.iter_mut() {
            if d.file.as_deref() == Some(rel.as_str()) {
                d.file = None;
                d.name = None;
                d.buf.mark_modified_externally();
            }
        }
        if self.state.query_file.as_deref() == Some(rel.as_str()) {
            self.state.query_file = None;
            self.query_name = None;
        }
        self.reload_saved(s);
    }

    /// Change the stored history off the UI thread (Remove from History,
    /// Clear History), then reload the list from what is stored.
    fn change_history<F>(&self, s: &Services, change: F)
    where
        F: FnOnce(&history::History, &str) -> rusqlite::Result<usize> + Send + 'static,
    {
        let Some(id) = self.state.conn_id.clone() else {
            return;
        };
        let h = self.history.clone();
        let out = self.history_rows.clone();
        let search = self.history_search.clone();
        let shared = self.shared.clone();
        let failed = s.t("db-history-change-failed");
        let waker = s.runtime.waker();
        s.runtime.spawn_blocking(move || {
            if let Err(e) = change(&h, &id) {
                shared
                    .lock()
                    .messages
                    .push((false, format!("{failed}: {e}")));
            }
            if let Ok(rows) = h.recent(&id, &search, 100) {
                *out.lock() = rows;
            }
            waker.request_repaint();
        });
    }

    /// The query tabs for this connection: a multi-row strip above the
    /// editor, one tab per query, named by the saved query it holds or
    /// Untitled. The shell's tab is one connection; the queries inside it
    /// are these. Owner's requirement, 2026-10-17.
    fn query_tabs(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext, theme: &Theme) {
        let s = cx.services;
        struct QueryTab {
            id: u64,
            title: String,
            dirty: bool,
            designer: bool,
            image: Option<egui::ImageSource<'static>>,
            colour: Option<egui::Color32>,
        }
        impl hs_ui::tabs::TabItem for QueryTab {
            fn id(&self) -> u64 {
                self.id
            }
            fn title(&self) -> String {
                self.title.clone()
            }
            fn icon(&self) -> &str {
                if self.designer {
                    ph::TABLE
                } else {
                    ph::FILE_SQL
                }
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
        }
        // Material icons on: the tabs wear the same pictures as the
        // explorer's tables and saved queries (CR-0065).
        let material = s.settings.read().appearance.material_icons("db");
        let query_image = material.then(|| hs_ui::fileicons::for_file("query.sql"));
        let table_image = material
            .then(|| hs_ui::fileicons::for_kind("table"))
            .flatten();
        // Off: the glyph in the colour of the picture it stands in for.
        let query_colour = (!material)
            .then(|| hs_ui::fileicons::picture_colour(&hs_ui::fileicons::for_file("query.sql")))
            .flatten();
        let table_colour = (!material)
            .then(|| hs_ui::fileicons::for_kind("table"))
            .flatten()
            .and_then(|p| hs_ui::fileicons::picture_colour(&p));
        let untitled = s.t("db-untitled");
        let design = s.t("db-designer-tab");
        let new_table = s.t("db-designer-new");
        let mut tabs: Vec<QueryTab> = self
            .docs
            .iter()
            .map(|d| QueryTab {
                id: d.uid,
                title: d.label(&untitled),
                dirty: d.buf.dirty(),
                designer: false,
                image: query_image.clone(),
                colour: query_colour,
            })
            .collect();
        // Designers sit after the query tabs (FEAT-0103).
        tabs.extend(self.designers.iter().map(|d| QueryTab {
            id: d.uid,
            title: d.title(&design, &new_table),
            dirty: false,
            designer: true,
            image: table_image.clone(),
            colour: table_colour,
        }));
        let active = self.active_designer.unwrap_or(self.doc().uid);
        let labels = hs_ui::tabs::TabStripLabels {
            new_tab: s.t("db-new-query"),
            close: s.t("db-close-query"),
            close_others: s.t("editor-close-others"),
            close_left: s.t("tab-close-left"),
            close_right: s.t("tab-close-right"),
            pin: String::new(),
            unpin: String::new(),
            duplicate: String::new(),
            duplicate_blocked: String::new(),
            copy_path: String::new(),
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
            .push_id(self.id.with("query-tabs"), |ui| {
                hs_ui::tabs::TabStrip {
                    theme,
                    min_width,
                    gap: 2.0,
                    active: Some(active),
                    labels: &labels,
                    compact: true,
                    show_new_tab: true,
                    height: Some(sub_h),
                    maximize: Some(hs_ui::tabs::maximized(ui.ctx())),
                }
                .show(ui, &tabs)
            })
            .inner;
        if r.maximize {
            cx.actions.push(hs_core::tool::Action::RunCommand {
                id: hs_ui::tabs::MAXIMIZE_COMMAND.into(),
            });
        }
        if let Some(uid) = r.activated {
            if let Some(i) = self.docs.iter().position(|d| d.uid == uid) {
                self.state.active_query = i;
                self.active_designer = None;
            } else if self.designers.iter().any(|d| d.uid == uid) {
                self.active_designer = Some(uid);
            }
        }
        if let Some((from, to)) = r.reorder
            && from < self.docs.len()
            && to <= self.docs.len()
        {
            let d = self.docs.remove(from);
            let to = to.min(self.docs.len());
            self.docs.insert(to, d);
            self.state.active_query = to;
        }
        if let Some(uid) = r.close
            && let Some(i) = self.designers.iter().position(|d| d.uid == uid)
        {
            self.designers.remove(i);
            if self.active_designer == Some(uid) {
                self.active_designer = None;
            }
        }
        if let Some(uid) = r.close
            && let Some(i) = self.docs.iter().position(|d| d.uid == uid)
        {
            // The last one is emptied rather than removed: a connection
            // tab with no query in it has nothing to show.
            self.stashes.remove(&uid);
            self.pins.remove(&uid);
            if self.docs.len() == 1 {
                self.docs[0] = QueryDoc::new(s, "");
            } else {
                self.docs.remove(i);
            }
            self.state.active_query = self.state.active_query.min(self.docs.len() - 1);
        }
        if r.new_tab {
            self.new_query(s);
        }
        self.sync_query_state();
    }

    /// The designer in front: its form and script, Apply through the query
    /// path, and the re-read once the run ends (FEAT-0103).
    fn designer_body(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext, theme: &Theme) {
        let s = cx.services;
        let engine = self.engine;
        let read_only = self.read_only_profile || (self.protected && !self.writes_unlocked);
        let (catalog, running, run_id) = {
            let sh = self.shared.lock();
            (
                sh.catalog.clone().unwrap_or_default(),
                sh.running,
                sh.run_id,
            )
        };
        let Some(d) = self.active_designer_mut() else {
            return;
        };
        // A run sent from here has ended: read the table again, and let the
        // tree follow (the auto-refresh of FEAT-0068 covers it).
        let reload_now = d.awaiting_reload && !running && d.apply_run.is_some_and(|r| run_id > r);
        let action = egui::ScrollArea::vertical()
            .id_salt(("db-designer-body", d.uid))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                d.ui(ui, theme, s, engine, &catalog.tables, read_only)
            })
            .inner;
        let (uid, schema) = (d.uid, d.schema.clone());
        match action {
            Some(designer::Action::Apply(sql)) => {
                if let Some(d) = self.active_designer_mut() {
                    d.awaiting_reload = true;
                    d.apply_run = Some(run_id);
                }
                // Through the query path: guarded, cancellable, in the tab's
                // transaction mode, and visible in a query tab of its own.
                self.run_in_new_tab(&sql, s);
                self.active_designer = Some(uid);
                self.refresh_schema(s);
            }
            Some(designer::Action::Reload) => {
                if let Some(d) = self.active_designer_mut() {
                    d.loading = true;
                }
                self.start_snapshot(&schema, SnapshotUse::Designer(uid), s);
            }
            None => {
                if reload_now {
                    if let Some(d) = self.active_designer_mut() {
                        d.awaiting_reload = false;
                        d.apply_run = None;
                        // A created table is read back as the table it now is.
                        d.adopt_created();
                        d.loading = true;
                    }
                    self.start_snapshot(&schema, SnapshotUse::Designer(uid), s);
                    self.refresh_schema(s);
                }
            }
        }
    }

    /// Open a designer for `table` in `schema` (or a new table), one per
    /// table, and put it in front; the table is read through a snapshot
    /// (FEAT-0103).
    fn open_designer(&mut self, schema: &str, table: Option<&str>, s: &Services) {
        if let Some(t) = table
            && let Some(d) = self
                .designers
                .iter()
                .find(|d| d.schema == schema && d.original_name() == Some(t))
        {
            self.active_designer = Some(d.uid);
            return;
        }
        let uid = NEXT_QUERY.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.designers
            .push(designer::Designer::new(uid, s, schema, table));
        self.active_designer = Some(uid);
        if table.is_some() {
            self.start_snapshot(schema, SnapshotUse::Designer(uid), s);
        }
        if !self.catalog_cached {
            self.send(Cmd::Catalog, s);
        }
    }

    /// The designer in front, when a designer tab is active.
    fn active_designer_mut(&mut self) -> Option<&mut designer::Designer> {
        let uid = self.active_designer?;
        self.designers.iter_mut().find(|d| d.uid == uid)
    }

    /// Open another query tab on this connection, and put it in front.
    fn new_query(&mut self, services: &Services) {
        self.docs.push(QueryDoc::new(services, ""));
        self.state.active_query = self.docs.len() - 1;
        // In front even when a Design tab was (BUG-0047).
        self.active_designer = None;
    }

    /// Run a statement the user asked for from the schema tree in a query
    /// tab of its own, so the text that produced the grid is on screen and
    /// can be edited and run again. It used to run from nowhere, leaving
    /// whatever was in the front tab looking like the cause of the result.
    /// An Untitled tab that is still empty is filled rather than added to,
    /// the way the API client fills an empty tab before opening another.
    /// Owner's requirement, 2026-10-17.
    fn run_in_new_tab(&mut self, sql: &str, s: &Services) {
        let sql = &terminated(sql);
        let reusable = reusable_tab(self.docs.iter().map(|d| (d.file.is_none(), d.buf.text())));
        match reusable {
            Some(i) => {
                // A whole new document, not a new buffer under the old
                // view: `EditorView` caches per-line spans and only drops
                // them when the buffer version moves, and a buffer built
                // with `from_text` starts its versions again — so the view
                // kept the empty line's layout and drew one character of
                // the statement. Verified live, 2026-10-17.
                let uid = self.docs[i].uid;
                let mut doc = QueryDoc::new(s, sql);
                doc.uid = uid;
                self.docs[i] = doc;
                self.state.active_query = i;
            }
            None => {
                self.docs.push(QueryDoc::new(s, sql));
                self.state.active_query = self.docs.len() - 1;
            }
        }
        // The query tab comes to the front even when a Design tab was in
        // front: the designer would otherwise stay on screen and the data
        // open behind it (owner's report, BUG-0047).
        self.active_designer = None;
        self.sync_query_state();
        self.run_text(sql, usize::MAX, None, None, s);
    }

    /// Keep the single-query fields the rest of the tool still reads in
    /// step with whichever tab is in front.
    fn sync_query_state(&mut self) {
        self.state.query_file = self.doc().file.clone();
        self.query_name = self.doc().name.clone();
        self.state.queries = self.docs.iter().map(|d| d.file.clone()).collect();
    }

    /// Replace the query tab's text with a laid-out version of itself.
    /// The whole buffer, not the statement under the caret: a script is
    /// formatted as a script, and `sqlformat` keeps the statements apart.
    fn prettify(&mut self) {
        let indent = if self.doc().view.tab_inserts_spaces {
            2
        } else {
            4
        };
        let text = self.doc().buf.text();
        if text.trim().is_empty() {
            return;
        }
        let out = prettify_sql(&text, indent);
        if out.trim() == text.trim() {
            return;
        }
        let d = self.doc_mut();
        d.buf = Buffer::from_text(&out);
        d.cursors = Cursors::single(0);
        d.view.error_ranges.clear();
    }

    /// The home tab: how many connections this workspace has, how many
    /// are open, and a card for each with the last picture of its pane.
    fn dashboard(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        let s = cx.services;
        let theme = Theme::from_settings(&s.settings.read().appearance);
        let tabs = s.open_tabs.of("db");
        let saved: Vec<hs_ui::dashboard::Entry> = {
            let conns = s.connections.read();
            conns
                .of_kind("db")
                .map(|c| {
                    // The same session the header band shows once open:
                    // a server is user@host:port, a SQLite database is
                    // simply its file.
                    let f = DbFields::from_table(&c.fields);
                    let detail = if f.engine().is_some_and(Engine::is_file) {
                        f.path.clone()
                    } else if f.user.is_empty() {
                        format!("{}:{}", f.host, f.port)
                    } else {
                        format!("{}@{}:{}", f.user, f.host, f.port)
                    };
                    hs_ui::dashboard::Entry {
                        id: c.id.clone(),
                        name: c.name.clone(),
                        detail,
                        icon: hs_ui::icons::profile_conn_icon(c).glyph.to_string(),
                        image: hs_ui::icons::profile_conn_icon(c).uri(),
                        tint: hs_ui::icons::profile_conn_icon(c).fixed_colour(&theme),
                    }
                })
                .collect()
        };
        let labels = hs_ui::dashboard::DashboardLabels {
            open_heading: &s.t("dash-open"),
            nothing_open: &s.t("dash-nothing-open"),
            no_preview: &s.t("dash-no-preview"),
        };
        let page = hs_ui::dashboard::Page {
            icon: DESCRIPTOR.icon,
            title: &s.t("tool-db"),
            subtitle: &s.t("db-dashboard-sub"),
            saved: &s.t("dash-saved-databases"),
            empty: &s.t("dash-no-connections"),
            start_here: Some(&s.t("dash-start-here")),
            salt: "db-dashboard",
            tabs: &tabs,
            labels: &labels,
            extra: None,
            entry_menu: None,
        };
        let material = s.settings.read().appearance.material_icons("db");
        let pick = hs_ui::dashboard::saved_dashboard(
            ui,
            &theme,
            &page,
            &[
                hs_ui::dashboard::Stat {
                    icon: hs_ui::icons::ph::DATABASE,
                    value: &saved.len().to_string(),
                    label: &s.t("dash-connections"),
                    picture: hs_ui::dashboard::picture(material, "database"),
                },
                hs_ui::dashboard::Stat {
                    icon: hs_ui::icons::ph::COLUMNS,
                    value: &tabs.len().to_string(),
                    label: &s.t("dash-open-tabs"),
                    picture: hs_ui::dashboard::picture(material, "tabs"),
                },
            ],
            &[format!(
                "{} {}",
                hs_ui::icons::ph::PLUS,
                s.t("dash-add-database")
            )],
            &saved,
        );
        match pick {
            Some(hs_ui::dashboard::Pick::Action(_)) => {
                cx.actions.push(hs_core::tool::Action::RunCommand {
                    id: "settings:connection:new:db".into(),
                });
            }
            Some(hs_ui::dashboard::Pick::Open(id)) => {
                cx.open("db", Some(OpenRequest::Connection { id }));
            }
            // No second grid on this dashboard (CR-0056).
            Some(hs_ui::dashboard::Pick::OpenExtra(_)) => {}
            Some(hs_ui::dashboard::Pick::Menu(_)) => {}
            Some(hs_ui::dashboard::Pick::Focus(tab_id)) => {
                cx.actions.push(hs_core::tool::Action::FocusTab { tab_id });
            }
            None => {}
        }
    }

    fn body(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        // The activity's home tab lists what is open rather than being one
        // of them. Owner's requirement, 2026-10-17.
        if cx.is_home {
            self.dashboard(ui, cx);
            return;
        }
        // The assistant takes its column before anything else is laid out,
        // so the editor and the results share what is left instead of the
        // assistant being drawn over the top of them.
        // A maximized query tab has the window: no assistant column and
        // no schema column (FEAT-0198).
        let maximized = hs_ui::tabs::alone(ui.ctx());
        let (mut content, assistant_rect) =
            hs_ui::ai_assistant::split_for_assistant(ui, self.assistant.open && !maximized);
        let outer = ui;
        let ui = &mut content;
        let s = cx.services;
        let theme = Theme::from_settings(&s.settings.read().appearance);
        if self.waiting_for_vault && !s.secrets.is_locked() {
            self.connect(s);
        }
        self.drain(cx);
        self.drain_schema_work(cx);
        if let Some(e) = self.conn_error.clone() {
            ui.vertical_centered(|ui| {
                ui.add_space(30.0);
                ui.colored_label(theme.error, e);
                if self.state.conn_id.is_some()
                    && ui
                        .button(format!("{} {}", ph::ARROW_CLOCKWISE, s.t("db-retry")))
                        .clicked()
                {
                    self.connect(s);
                }
            });
            return;
        }
        if self.state.conn_id.is_none() {
            ui.vertical_centered(|ui| {
                ui.add_space(30.0);
                ui.label(egui::RichText::new(s.t("db-pick-profile")).weak());
            });
            return;
        }
        let status = self.shared.lock().status.clone();
        if let Some(Status::Failed(e)) = status {
            ui.add_space(6.0);
            ui.colored_label(theme.error, format!("{} {e}", ph::WARNING));
            if ui
                .button(format!("{} {}", ph::ARROW_CLOCKWISE, s.t("db-retry")))
                .clicked()
            {
                self.connect(s);
            }
            ui.add_space(6.0);
        }
        // Escape cancels a running statement (when no popup takes it).
        if self.popup.is_none()
            && self.shared.lock().running
            && ui.input(|i| i.key_pressed(egui::Key::Escape))
        {
            self.cancel();
        }
        // Ctrl+Space opens completion.
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Space)) {
            self.update_completion(true);
        }
        self.completion_keys(ui);

        // The schema column, beside the editor rather than inside the
        // sidebar: hiding the connections list is about choosing a server,
        // and should not take the schema of the one you are in with it.
        if self.cmd.is_some() {
            let column = egui::Panel::left(self.id.with("db-schema"))
                .resizable(true)
                .default_size(260.0)
                .size_range(160.0..=460.0);
            // Hidden from the toolbar, as the Editor's column (CR-0069).
            if self.show_schema && !maximized {
                column.show(ui, |ui| {
                    self.schema_column(ui, &theme, cx);
                });
            }
        }
        self.query_tabs(ui, cx, &theme);
        if self.active_designer.is_some() {
            self.designer_body(ui, cx, &theme);
            self.dialogs(ui, cx, &theme);
            return;
        }
        let total_h = ui.available_height();
        let editor_h = (total_h * self.state.editor_frac).clamp(80.0, (total_h - 120.0).max(80.0));
        let ed_theme = EditorTheme::for_theme(&theme);
        let version_before = self.doc().buf.version();
        let head_before = self.doc().cursors.primary().head;
        let resp = ui
            .allocate_ui(egui::vec2(ui.available_width(), editor_h), |ui| {
                let d = self.doc_mut();
                d.view.show(ui, &mut d.buf, &mut d.cursors, &ed_theme)
            })
            .inner;
        if self.doc().buf.version() != version_before {
            self.doc_mut().view.error_ranges.clear();
            // Typing keeps an open list in step; it closes once the word
            // ends (space, `;`, operator) like it opened.
            self.update_completion(false);
        } else if self.doc().cursors.primary().head != head_before {
            self.popup = None;
        }
        if !resp.focused {
            // Clicking elsewhere closes the popup.
            if ui.input(|i| i.pointer.any_pressed()) {
                self.popup = None;
            }
        }
        // Splitter.
        let (rect, r) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 6.0), egui::Sense::drag());
        let r = r.on_hover_cursor(egui::CursorIcon::ResizeVertical);
        ui.painter().line_segment(
            [rect.left_center(), rect.right_center()],
            egui::Stroke::new(1.0, theme.border),
        );
        if r.dragged() && total_h > 0.0 {
            self.state.editor_frac = ((editor_h + r.drag_delta().y) / total_h).clamp(0.15, 0.85);
        }
        self.results_panel(ui, cx, &theme);
        let material = cx.services.settings.read().appearance.material_icons("db");
        self.completion_popup(ui, &theme, material);
        self.dialogs(ui, cx, &theme);
        let mut run_block: Option<String> = None;
        if self.assistant.open {
            let query = self.doc().buf.text();
            let last_error = self
                .shared
                .lock()
                .results
                .last()
                .and_then(|r| r.error.as_ref().map(ToString::to_string));
            let context = format!(
                "Connection: {}\nEngine: {:?}\nQuery:\n{}\n\nLast query error: {}",
                self.conn_name,
                self.engine,
                query,
                last_error.unwrap_or_else(|| "(none)".into())
            );
            self.assistant.set_context("SQL workspace", context);
            if self.assistant.quick_actions.is_empty() {
                self.assistant.quick_actions =
                    hs_ui::ai_assistant::QuickAction::for_activity(s, "db");
            }
            let Some(panel) = assistant_rect else {
                // Too narrow to split: the toggle stays on, and the panel
                // comes back when there is room for it.
                return;
            };
            let mut child = outer.new_child(
                egui::UiBuilder::new()
                    .max_rect(panel)
                    .layout(egui::Layout::top_down(egui::Align::Min)),
            );
            child.set_clip_rect(panel.intersect(outer.clip_rect()));
            egui::Frame::new()
                .fill(theme.panel_bg)
                .stroke(egui::Stroke::new(1.0, theme.border))
                .show(&mut child, |ui| {
                    ui.set_min_width(370.0);
                    self.assistant.can_insert = true;
                    self.assistant.can_run = self.ready();
                    let out = self.assistant.ui(ui, s, &theme, "SQL");
                    if let Some(block) = out.use_block {
                        // Into the SQL editor at the cursor; Insert and Run
                        // then sends exactly that text through the same
                        // guards as the Run button (ADR-019).
                        let d = self.doc_mut();
                        d.view.insert_at_cursors(
                            &mut d.buf,
                            &mut d.cursors,
                            &block,
                            EditKind::Other,
                        );
                        self.doc_mut().view.scroll_to_cursor();
                        if out.run {
                            run_block = Some(block);
                        }
                    }
                });
        }
        if let Some(block) = run_block {
            // Exactly the inserted text, through the classify-and-confirm
            // path the Run button uses: a protected environment, a
            // dangerous statement or a read-only profile still stops it.
            self.run_text(&block, usize::MAX, None, None, s);
        }
    }

    fn command_list(&self) -> Vec<CommandDescriptor> {
        let c = |id: &str, title: &str, sc: Option<&str>| CommandDescriptor {
            id: id.into(),
            title: title.into(),
            shortcut_action: sc.map(str::to_string),
        };
        vec![
            c("db.ai", "AI: Toggle Assistant", None),
            c("db.schema_column", "Database: Toggle Schema Column", None),
            c("run", "Database: Run Statement", Some("run")),
            c(
                "db.run_script",
                "Database: Run Script",
                Some("db.run_script"),
            ),
            c("db.explain", "Database: Explain", Some("db.explain")),
            c("db.new_table", "Database: New Table", None),
            c("db.new_schema", "Database: New Schema", None),
            c("db.new_database", "Database: New Database", None),
            c("db.explain_analyze", "Database: Explain Analyze", None),
            c(
                "db.chart",
                "Database: Show the Result as a Chart",
                Some("db.chart"),
            ),
            c(
                "db.pin",
                "Database: Pin or Unpin the Result",
                Some("db.pin"),
            ),
            c(
                "db.compare_pinned",
                "Database: Compare to the Pinned Result",
                Some("db.compare_pinned"),
            ),
            c("db.export_xlsx", "Database: Export Result as Excel", None),
            c("db.cancel", "Database: Cancel", None),
            c("db.commit", "Database: Commit", Some("db.commit")),
            c("db.rollback", "Database: Rollback", Some("db.rollback")),
            c(
                "db.refresh_schema",
                "Database: Refresh Schema",
                Some("db.refresh_schema"),
            ),
            c("db.complete", "Database: Complete", None),
            c("db.erd", "Database: ER Diagram", Some("db.erd")),
            c(
                "db.erd_export",
                "Database: Export ER Diagram",
                Some("db.erd_export"),
            ),
            c("db.ddl", "Database: Generate DDL", Some("db.ddl")),
            c(
                "db.compare_schema",
                "Database: Compare Schema",
                Some("db.compare_schema"),
            ),
            c(
                "db.compare_data",
                "Database: Compare Table Data",
                Some("db.compare_data"),
            ),
            c("file.save", "Database: Save Query", Some("file.save")),
            c("db.save_as", "Database: Save Query As", None),
            c("db.new_query", "Database: New Query Tab", None),
            c(
                "db.export",
                "Database: Export Result as CSV",
                Some("db.export"),
            ),
        ]
    }

    fn command(&mut self, id: &str, cx: &mut ToolContext) -> bool {
        let s = cx.services;
        match id {
            "db.ai" => self.assistant.toggle("SQL"),
            "db.schema_column" => self.show_schema = !self.show_schema,
            "run" => self.run(RunMode::Current, s),
            "db.run_script" | "run.alt" => self.run(RunMode::Script, s),
            "db.explain" => self.run(RunMode::Explain, s),
            "db.explain_analyze" => self.run(RunMode::ExplainAnalyze, s),
            "db.chart" => {
                let chart = self.charts.entry(self.active_result).or_default();
                chart.on = !chart.on;
            }
            "db.pin" => {
                let i = self.active_result;
                let here = self.pins.get(&self.results_doc).map(|p| p.here);
                if here == Some(Some(i)) {
                    self.pins.remove(&self.results_doc);
                } else {
                    self.pin_result(i, cx);
                }
            }
            "db.compare_pinned" => {
                if let Some(p) = self.pins.get_mut(&self.results_doc) {
                    p.comparing = !p.comparing;
                }
            }
            "db.export_xlsx" => {
                let i = self.active_result;
                if i < self.shared.lock().results.len() {
                    self.export(i, Format::Xlsx, s);
                }
            }
            "db.cancel" => self.cancel(),
            "db.commit" => self.control("COMMIT", s),
            "db.rollback" => self.control("ROLLBACK", s),
            "db.erd" => {
                let schema = self.default_schema();
                self.start_snapshot(&schema, SnapshotUse::Erd, s);
            }
            "db.new_table" => {
                let schema = self.default_schema();
                self.open_designer(&schema, None, s);
            }
            // The dialog says why where the engine has none (FEAT-0104).
            "db.new_schema" => {
                self.open_container(ddlgen::Level::Schema, ContainerKind::Create, "")
            }
            "db.new_database" => {
                self.open_container(ddlgen::Level::Database, ContainerKind::Create, "")
            }
            "db.erd_export" => {
                let schema = self.default_schema();
                self.start_snapshot(&schema, SnapshotUse::ErdExport, s);
            }
            "db.ddl" => {
                let schema = self.default_schema();
                self.start_snapshot(&schema, SnapshotUse::Ddl, s);
            }
            "db.compare_schema" => {
                let schema = self.default_schema();
                self.open_compare_pick(None, schema);
            }
            "db.compare_data" => {
                // The table of the statement in front of the user, which is
                // what Export and the editable grid also go by.
                let sql = self.doc().buf.text();
                match export::source_table(&sql, self.engine) {
                    Some(t) => {
                        let schema = self.default_schema();
                        self.open_compare_pick(Some(t), schema);
                    }
                    None => cx.toast(ToastLevel::Info, s.t("db-cmp-no-table")),
                }
            }
            "db.refresh_schema" => self.refresh_schema(s),
            "db.complete" => self.update_completion(true),
            "file.save" => {
                if self.state.query_file.is_some() {
                    match self.save_query(s, None) {
                        Ok(()) => cx.toast(ToastLevel::Success, s.t("db-saved")),
                        Err(e) => cx.toast(ToastLevel::Error, e),
                    }
                } else {
                    self.dialog = Some(Dialog::SaveQuery {
                        name: String::new(),
                    });
                }
            }
            "db.save_as" | "file.save_as" => {
                self.dialog = Some(Dialog::SaveQuery {
                    name: String::new(),
                })
            }
            "db.new_query" => {
                if let Some(id) = self.state.conn_id.clone() {
                    cx.open("db", Some(OpenRequest::Connection { id }));
                }
            }
            "db.export" => {
                let i = self.active_result;
                if i < self.shared.lock().results.len() {
                    self.export(i, Format::Csv, s);
                }
            }
            _ => return false,
        }
        true
    }
}

/// Write a cell's raw value (or the ERD's SVG, BUG-0160) to `path` on the
/// runtime's blocking pool, not in the frame that drew Save (BUG-0158):
/// the answer is the path written or why it was not.
fn write_cell(
    rt: &hs_core::runtime::AppRuntime,
    path: PathBuf,
    bytes: Vec<u8>,
) -> hs_core::runtime::Offload<Result<PathBuf, String>> {
    rt.offload(move || {
        std::fs::write(&path, bytes)
            .map(|()| path)
            .map_err(|e| e.to_string())
    })
}

/// "1.2 KB" style size for the cell viewer.
fn human_bytes(n: usize) -> String {
    let n = n as f64;
    if n < 1024.0 {
        format!("{n} B")
    } else if n < 1024.0 * 1024.0 {
        format!("{:.1} KB", n / 1024.0)
    } else {
        format!("{:.1} MB", n / (1024.0 * 1024.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// BUG-0206: the environment can become protected while a question is
    /// open, so its answer asks the guard again.
    #[test]
    fn an_answered_question_asks_the_guard_again() {
        let code = include_str!("lib.rs");
        let code = code.split("mod tests {").next().unwrap_or(code);
        let answers: Vec<&str> = code.split("then = Some(Box::new(move |t").skip(1).collect();
        let runs = answers
            .iter()
            .filter_map(|a| a.split_once("t.start_run(stmts, limit, s)"))
            .map(|(before, _)| before)
            .find(|b| b.len() < 400)
            .expect("Run Anyway");
        assert!(runs.contains("t.refused(&stmts, s)"));
        let import = code
            .split("fn import_job(")
            .nth(1)
            .and_then(|b| b.split("spawn").next())
            .expect("the import");
        assert!(import.contains("self.import_refused("));
    }

    /// BUG-0158: the cell viewer's Save does not write the file in the
    /// frame that draws the dialog.
    #[test]
    fn the_cell_viewer_writes_no_file_on_the_ui_thread() {
        let src = include_str!("lib.rs");
        let end = src.find("Dialog::Import(imp) =>").expect("the Import arm");
        let start = src[..end].rfind("Dialog::Cell {").expect("the Cell arm");
        let arm = &src[start..end];
        for call in ["std::fs::write", "fs::write(", "File::create"] {
            assert!(
                !arm.contains(call),
                "the cell viewer's dialog calls {call} on the UI thread"
            );
        }
    }

    /// BUG-0158: the offloaded write leaves the bytes in the file and
    /// answers with its path, or with why it could not.
    #[test]
    fn a_cell_written_off_the_ui_thread_answers_with_its_path() {
        let rt =
            hs_core::runtime::AppRuntime::new(std::sync::Arc::new(hs_core::runtime::NoopWaker))
                .expect("runtime");
        let dir = tempfile::tempdir().expect("tempdir");
        let wait = |w: hs_core::runtime::Offload<Result<PathBuf, String>>| {
            for _ in 0..500 {
                if let Some(answer) = w.take() {
                    return answer;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            panic!("the write never answered");
        };
        let path = dir.path().join("cell.png");
        let bytes = vec![0x89, b'P', b'N', b'G', 0, 1, 2];
        assert_eq!(
            wait(write_cell(&rt, path.clone(), bytes.clone())),
            Ok(path.clone())
        );
        assert_eq!(std::fs::read(&path).expect("written"), bytes);
        let nowhere = dir.path().join("no-such-folder").join("cell.png");
        assert!(wait(write_cell(&rt, nowhere, bytes)).is_err());
    }

    /// BUG-0160: the ERD's Export SVG does not write the file in the
    /// frame that takes the file dialog's answer.
    #[test]
    fn the_erd_export_writes_no_file_on_the_ui_thread() {
        let src = include_str!("lib.rs");
        let start = src.find("DbAsk::Erd { svg } =>").expect("the Erd arm");
        let end = start
            + src[start..]
                .find("DbAsk::Import { schema, name } =>")
                .expect("the Import arm");
        let arm = &src[start..end];
        for call in ["std::fs::write", "fs::write(", "File::create"] {
            assert!(
                !arm.contains(call),
                "the ERD export calls {call} on the UI thread"
            );
        }
    }

    /// BUG-0088: the schema tree is built once per change. A frame with
    /// the same nodes, filter and icon setting keeps the tree it has;
    /// any one of the three changing builds it again.
    #[test]
    fn the_schema_tree_is_built_once_per_change() {
        let built = Some((7, "ord".to_string(), true));
        assert!(schema_tree_is_current(&built, 7, "ord", true));
        assert!(!schema_tree_is_current(&built, 8, "ord", true), "nodes");
        assert!(!schema_tree_is_current(&built, 7, "orde", true), "filter");
        assert!(!schema_tree_is_current(&built, 7, "ord", false), "icons");
        assert!(!schema_tree_is_current(&None, 0, "", false), "never built");
    }

    /// Every change to the loaded nodes takes a number no `Shared` had
    /// before, also one made new on a reconnect.
    #[test]
    fn a_change_to_the_nodes_takes_a_number_never_used_before() {
        let mut first = Shared::default();
        assert_eq!(first.nodes_rev, 0);
        first.nodes_changed();
        let a = first.nodes_rev;
        first.nodes_changed();
        let b = first.nodes_rev;
        let mut second = Shared::default();
        second.nodes_changed();
        let c = second.nodes_rev;
        assert!(a != 0 && a != b && b != c && a != c);
    }

    /// The saved queries of a connection are read from the folders under
    /// `queries/`, by name, with those tied to no connection.
    #[test]
    fn saved_queries_are_read_for_their_connection_by_name() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("shop");
        std::fs::create_dir_all(&folder).unwrap();
        let write = |file: &str, name: &str, conn: &str| {
            let header = QueryHeader {
                name: name.to_string(),
                connection: conn.to_string(),
                ..Default::default()
            };
            let text = format!(
                "{HEADER_PREFIX}{}
select 1
",
                serde_json::to_string(&header).unwrap()
            );
            std::fs::write(folder.join(file), text).unwrap();
        };
        write("b.sql", "Zebra", "c1");
        write("a.sql", "apple", "");
        write("c.sql", "Other", "c2");
        let got = read_saved_queries(dir.path(), Some("c1"));
        let names: Vec<&str> = got.iter().map(|q| q.name.as_str()).collect();
        assert_eq!(names, ["apple", "Zebra"]);
        // Search Everywhere asks for every connection's (FEAT-0224).
        let all = read_saved_queries(dir.path(), None);
        let names: Vec<&str> = all.iter().map(|q| q.name.as_str()).collect();
        assert_eq!(names, ["apple", "Other", "Zebra"]);
    }

    fn tabs(v: &[(bool, &str)]) -> Vec<(bool, String)> {
        v.iter().map(|(u, t)| (*u, (*t).to_string())).collect()
    }

    #[test]
    fn each_query_tab_gets_its_own_results_back_when_it_comes_to_the_front() {
        // FEAT-0096: tab 1 ran "select a", tab 2 ran "select b"; moving
        // between them restores each tab's own result set, messages and
        // open result tab rather than the last run's.
        let run = |sql: &str, active: usize| Stash {
            results: vec![ResultSet {
                sql: sql.into(),
                ..Default::default()
            }],
            active,
            ..Default::default()
        };
        let mut stashes = HashMap::new();
        // Tab 1 ran; the user opens tab 2, which has run nothing yet.
        let back = switch_stash(&mut stashes, run("select a", 1), 1, 2);
        assert!(back.results.is_empty());
        assert_eq!(back.active, 0);
        // Tab 2 runs; back to tab 1: its own results and open tab return.
        let back = switch_stash(&mut stashes, run("select b", 0), 2, 1);
        assert_eq!(back.results[0].sql, "select a");
        assert_eq!(back.active, 1);
        // And forward again to tab 2's.
        let back = switch_stash(&mut stashes, back, 1, 2);
        assert_eq!(back.results[0].sql, "select b");
        // Staying put changes nothing.
        let same = switch_stash(&mut stashes, run("select c", 0), 2, 2);
        assert_eq!(same.results[0].sql, "select c");
        assert_eq!(stashes.len(), 1, "only tab 1's is put away");
    }

    #[test]
    fn open_data_fills_the_blank_tab_in_front_of_the_user() {
        let t = tabs(&[(false, "SELECT 1"), (true, "   \n ")]);
        assert_eq!(reusable_tab(t.into_iter()), Some(1));
    }

    #[test]
    fn a_tab_with_anything_typed_in_it_is_never_reused() {
        let t = tabs(&[(true, "SELECT half_written"), (false, "")]);
        // Index 1 is empty but saved: a saved query's tab is its own thing.
        assert_eq!(reusable_tab(t.into_iter()), None);
    }

    #[test]
    fn with_no_blank_tab_open_data_gets_one_of_its_own() {
        let t = tabs(&[(true, "SELECT a"), (true, "SELECT b")]);
        assert_eq!(reusable_tab(t.into_iter()), None);
    }

    #[test]
    fn a_generated_statement_is_terminated() {
        assert_eq!(terminated("SELECT * FROM t"), "SELECT * FROM t;");
        assert_eq!(
            terminated("SELECT COUNT(*) FROM t"),
            "SELECT COUNT(*) FROM t;"
        );
    }

    #[test]
    fn a_statement_that_already_ends_in_one_is_left_alone() {
        assert_eq!(terminated("SELECT 1;"), "SELECT 1;");
        // Trailing whitespace must not earn a second semicolon.
        assert_eq!(
            terminated(
                "SELECT 1;  
"
            ),
            "SELECT 1;"
        );
    }

    #[test]
    fn prettify_lays_a_one_line_statement_out() {
        let out = prettify_sql("select a, b from t where a = 1", 2);
        assert!(out.lines().count() > 1, "{out}");
        assert!(out.contains("select"), "keywords keep their case: {out}");
    }

    #[test]
    fn delete_query_removes_the_saved_file() {
        // CR-0067: Delete Query removes what is stored, so the list
        // reloaded from disk no longer has it.
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("queries").join("conn");
        std::fs::create_dir_all(&folder).unwrap();
        let keep = folder.join("keep.sql");
        let gone = folder.join("gone.sql");
        std::fs::write(&keep, "select 1;").unwrap();
        std::fs::write(&gone, "select 2;").unwrap();
        delete_saved_file(&gone).unwrap();
        assert!(read_saved(&gone).is_none());
        let left: Vec<_> = std::fs::read_dir(&folder)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        assert_eq!(left, vec!["keep.sql".to_string()]);
    }
}
