//! The tab (docs/tools/nosql.md §4): the sidebar lists the document-store
//! connections, exactly as the SSH, S3, database and Redis sidebars do, and
//! the tab holds the container tree, the query and the documents.

use std::sync::Arc;

use hs_core::Services;
use hs_core::tool::{
    Accept, Action, CommandDescriptor, OpenRequest, Printable, ToastLevel, Tool, ToolCategory,
    ToolContext, ToolDescriptor, ToolFactory,
};
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::table::{ColumnSpec, DataTable, TableState};
use hs_ui::theme::Theme;
use hs_ui::tip::TipExt;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

use crate::copy_ui::CopyForm;
use crate::couch_run::{CouchCmd, ViewRef};
use crate::export_ui::ExportForm;
use crate::flatten;
use crate::import_ui::ImportForm;
use crate::index_ui::{Answer, DropAsk, IndexForm};
use crate::profile::{NoSqlFields, ProfileError};
use crate::replication_ui::{self, ReplicationForm, ReplicationStop, ReplicationTab};
use crate::runner::{self, Cmd, Load, Review, Shared, Status, WriteKind};
use crate::schema_ui::{Ask, SchemaTab};
use crate::search::{KibanaSetup, SearchState};
use crate::search_ui::SearchTab;
use crate::store::{ContainerRef, Document, PutMode, Query, StoreKind};
use crate::views_ui::{self, ViewDrop, ViewForm, ViewsTab};
use hs_core::elastic::kibana::KibanaConfig;

pub static DESCRIPTOR: ToolDescriptor = ToolDescriptor {
    id: "nosql",
    title_key: "tool-nosql",
    icon: ph::TREE_STRUCTURE,
    category: ToolCategory::Data,
    accepts: &[Accept::Connection],
};

/// The connection kinds this tool opens.
/// The kinds this activity opens. Qdrant joined on 2026-10-24: a
/// collection is a container and a point is a document, so the whole
/// pane serves it unchanged. Elasticsearch joined on 2026-12-04 with a
/// tab of its own shape, the Search tab (docs/tools/elk.md §6): a cluster
/// of indices is not a database of containers, so it has no `StoreKind`.
/// Cassandra (and ScyllaDB, the same kind) joined on 2026-12-04
/// (FEAT-0172): a keyspace is a database and a table a container.
pub const KINDS: &[&str] = &[
    "mongodb",
    "couchdb",
    "qdrant",
    "cassandra",
    "dynamodb",
    SEARCH_KIND,
];

/// The kind that opens the Search tab instead of a document store.
pub const SEARCH_KIND: &str = "elasticsearch";

/// Where a saved profile's server is, for its sidebar row and its
/// dashboard card. The document stores keep a host and a port in their
/// own table; an Elasticsearch profile keeps an address, and is shown by
/// that address's host.
fn profile_place(c: &hs_core::connections::ConnectionProfile, with_user: bool) -> String {
    if c.kind == SEARCH_KIND {
        return hs_core::elastic::ElasticFields::from_table(&c.fields).host();
    }
    let f = NoSqlFields::from_table(&c.kind, &c.fields);
    if with_user { f.label() } else { f.place() }
}

/// Why an Elasticsearch profile could not be resolved, in the reader's
/// language: the sentences the document stores use for a locked vault
/// and an undefined variable, and the connection form's for a sign-in in
/// the address; a credential half filled in and an address that is not
/// `http` or `https` have their own. What the vault itself said (a secret
/// it does not hold) is shown as the document stores show it.
pub(crate) fn auth_sentence(s: &Services, e: &hs_core::service_auth::AuthError) -> String {
    use hs_core::elastic::{
        ADDRESS_SCHEME, ENTER_API_KEY, ENTER_TOKEN, ENTER_USERNAME, SIGN_IN_IN_ADDRESS,
    };
    use hs_core::service_auth::AuthError;
    match e {
        AuthError::VaultLocked => s.t("nosql-vault-locked"),
        AuthError::MissingVariables(v) => s
            .i18n
            .t_args("nosql-missing-vars", &[("names", &v.join(", "))]),
        AuthError::Secret(why) => match why.as_str() {
            SIGN_IN_IN_ADDRESS => s.t("conn-elastic-url-sign-in"),
            ENTER_USERNAME => s.t("nosql-elastic-enter-user"),
            ENTER_TOKEN => s.t("nosql-elastic-enter-token"),
            ENTER_API_KEY => s.t("nosql-elastic-enter-api-key"),
            ADDRESS_SCHEME => s.t("nosql-elastic-scheme"),
            other => hs_core::fmt::sentence(other),
        },
    }
}

/// The profile's Kibana, resolved on its own: a Kibana URL that cannot be
/// used is said in the Saved Objects section alone, not as the
/// connection's failure. Read from the saved profile each time, so the
/// Search tab's Refresh picks up a Kibana URL added in Settings.
pub(crate) fn kibana_setup(
    s: &Services,
    conn_id: &str,
    cluster: &hs_core::elastic::ElasticConfig,
) -> KibanaSetup {
    let Some(profile) = s.connections.read().by_id(conn_id).cloned() else {
        return KibanaSetup::NoUrl;
    };
    let envs = s.environments.read().clone();
    let env_id = profile.environment.clone();
    let lookup = move |v: &str| envs.substitute(v, env_id.as_deref(), &[]);
    match hs_core::elastic::ElasticFields::from_table(&profile.fields).kibana_url(&lookup) {
        Ok(base) if base.is_empty() => KibanaSetup::NoUrl,
        Ok(base) => KibanaSetup::Ready(KibanaConfig::for_cluster(cluster, &base)),
        Err(e) => KibanaSetup::Unusable(auth_sentence(s, &e)),
    }
}

/// How wide the container tree is beside the documents.
const TREE_WIDTH: f32 = 230.0;
/// Documents per page unless the user changes it.
const DEFAULT_LIMIT: i64 = 50;
/// How many page starts a store that pages by state keeps for Previous
/// (nosql.md, *Cassandra*: "the tab keeps the pages it has walked,
/// bounded").
const MAX_WALKED: usize = 200;

/// The Fluent keys of the browse column and of the empty state before a
/// container is picked, by store. A Cassandra connection has keyspaces and
/// tables (nosql.md, *Cassandra / ScyllaDB*), and until FEAT-0173 it lists
/// only the keyspaces; the other stores keep the words they always had.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TreeWords {
    heading: &'static str,
    reload: &'static str,
    reload_tip: &'static str,
    column: &'static str,
    column_tip: &'static str,
    pick: &'static str,
}

fn tree_words(kind: Option<StoreKind>) -> TreeWords {
    match kind {
        Some(StoreKind::Cassandra) => TreeWords {
            heading: "nosql-cql-keyspaces",
            reload: "nosql-cql-reload",
            reload_tip: "nosql-cql-reload-tip",
            column: "nosql-cql-keyspaces",
            column_tip: "nosql-cql-column-tip",
            pick: "nosql-cql-pick",
        },
        Some(StoreKind::Dynamo) => TreeWords {
            heading: "nosql-dynamo-tables",
            reload: "nosql-dynamo-reload",
            reload_tip: "nosql-dynamo-reload-tip",
            column: "nosql-dynamo-tables",
            column_tip: "nosql-dynamo-column-tip",
            pick: "nosql-dynamo-pick",
        },
        _ => TreeWords {
            heading: "nosql-containers",
            reload: "nosql-reload-databases",
            reload_tip: "nosql-refresh",
            column: "nosql-db-column",
            column_tip: "nosql-db-column-tip",
            pick: "nosql-pick-container",
        },
    }
}

/// The command that opens a Cassandra profile's form with Add a
/// Translation applied for `advertised` (the shell's route,
/// `settings:connection-translate:<id>:<address>`).
pub fn translate_command(id: &str, advertised: &str) -> String {
    format!("settings:connection-translate:{id}:{advertised}")
}

/// The profile id and the advertised address of a
/// [`translate_command`].
pub fn parse_translate_command(command: &str) -> Option<(String, String)> {
    let rest = command.strip_prefix("settings:connection-translate:")?;
    let (id, addr) = rest.split_once(':')?;
    (!id.is_empty() && !addr.is_empty()).then(|| (id.to_string(), addr.to_string()))
}

/// What a console statement may do here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Decision {
    Run,
    Ask,
    /// Refused, with the Fluent key that says why.
    Refuse(&'static str),
}

/// The console's guard (nosql.md, *Cassandra*: the CQL console, and §12):
/// reads run; a read-only profile runs nothing else; on a protected
/// environment `TRUNCATE` and `DROP` are refused outright and every other
/// write waits for Allow Writes; anything else is asked first.
fn console_decision(
    class: crate::cassandra::console::Class,
    read_only_profile: bool,
    protected: bool,
    writes_unlocked: bool,
) -> Decision {
    use crate::cassandra::console::Class;
    match class {
        Class::Read => Decision::Run,
        _ if read_only_profile => Decision::Refuse("nosql-refused-read-only"),
        Class::Destroy if protected => Decision::Refuse("nosql-cql-destroy-protected"),
        _ if protected && !writes_unlocked => Decision::Refuse("nosql-refused-protected"),
        _ => Decision::Ask,
    }
}

/// A tree's or a pane's load error in words: a read the user cancelled
/// says so through Fluent, anything else is the store's sentence.
fn load_error(s: &Services, e: &str) -> String {
    if e == runner::CANCELLED {
        s.t("nosql-cancelled")
    } else {
        e.to_string()
    }
}

/// The table view's columns: the documents' flattened paths in the
/// store's order, or - for a page with no rows - the store's own columns,
/// so an empty table still shows its header (ui.md, "An empty table says
/// so").
fn result_columns(values: &[serde_json::Value], order: &[String]) -> Vec<String> {
    if values.is_empty() {
        return order.to_vec();
    }
    let mut columns = flatten::columns(values);
    order_columns(&mut columns, order);
    columns
}

/// What the views draw of one page of results, made when a view first
/// needs it and kept while the page is the same one (BUG-0218).
struct Built {
    /// The page. Holding it is what makes a change of it a new one.
    docs: Arc<Vec<Document>>,
    order: Vec<String>,
    table: Option<(Vec<String>, Vec<Vec<String>>)>,
    /// The documents' JSON by line, and the longest line's length.
    json: Option<(Vec<String>, usize)>,
}

impl Built {
    fn keep<'a>(
        kept: &'a mut Option<Built>,
        docs: &Arc<Vec<Document>>,
        order: &[String],
    ) -> &'a mut Built {
        if !kept
            .as_ref()
            .is_some_and(|b| Arc::ptr_eq(&b.docs, docs) && b.order == order)
        {
            *kept = None;
        }
        kept.get_or_insert_with(|| Built {
            docs: docs.clone(),
            order: order.to_vec(),
            table: None,
            json: None,
        })
    }

    fn table(&mut self) -> &(Vec<String>, Vec<Vec<String>>) {
        self.table.get_or_insert_with(|| {
            let values: Vec<serde_json::Value> = self.docs.iter().map(|d| d.json.clone()).collect();
            let columns = result_columns(&values, &self.order);
            let rows = flatten::rows(&values, &columns)
                .into_iter()
                .map(|r| {
                    r.into_iter()
                        .map(|c| if c.missing { String::new() } else { c.text })
                        .collect()
                })
                .collect();
            (columns, rows)
        })
    }

    fn json(&mut self) -> &(Vec<String>, usize) {
        self.json.get_or_insert_with(|| {
            let mut lines: Vec<String> = Vec::new();
            for d in self.docs.iter() {
                if let Some(last) = lines.last_mut() {
                    last.push(',');
                }
                lines.extend(flatten::pretty(&d.json).lines().map(str::to_string));
            }
            let widest = lines.iter().map(|l| l.chars().count()).max().unwrap_or(0);
            (lines, widest)
        })
    }
}

/// The column a flattened path belongs to: `c_udt.length_cm` is `c_udt`.
fn top_level(path: &str) -> &str {
    path.split('.').next().unwrap_or(path)
}

/// Sort flattened columns by their column's place in `order` (the store's
/// own, key columns first); a column `order` does not name keeps its place
/// after them. Stable, so a column's own paths stay together.
fn order_columns(columns: &mut [String], order: &[String]) {
    if order.is_empty() {
        return;
    }
    columns.sort_by_key(|c| {
        order
            .iter()
            .position(|o| o == top_level(c))
            .unwrap_or(order.len())
    });
}

/// A Cassandra table's key, as the tree's tooltip says it.
fn key_tip(s: &Services, k: &crate::store::KeyColumns) -> String {
    let partition = k.partition.join(", ");
    if k.clustering.is_empty() {
        s.i18n
            .t_args("nosql-cql-table-key", &[("partition", &partition)])
    } else {
        s.i18n.t_args(
            "nosql-cql-table-keys",
            &[
                ("partition", &partition),
                ("clustering", &k.clustering.join(", ")),
            ],
        )
    }
}

/// A CouchDB view's row in the tree, as tall as a collection's; true when
/// it was clicked.
fn view_row(ui: &mut egui::Ui, material: bool, on: bool, view: &ViewRef) -> bool {
    let name = format!("{}/{}", view.design, view.view);
    let row_h = ui.text_style_height(&egui::TextStyle::Body) + 2.0 * ui.spacing().button_padding.y;
    let saved_h = ui.spacing().interact_size.y;
    ui.spacing_mut().interact_size.y = row_h;
    let hit = ui
        .horizontal(|ui| {
            ui.add_space(14.0);
            ui.spacing_mut().item_spacing.x = 4.0;
            let picture = material
                .then(|| hs_ui::fileicons::for_kind("view"))
                .flatten();
            let label = match &picture {
                Some(_) => name,
                None => format!("{} {name}", ph::EYE),
            };
            let icon = picture.map(|src| {
                ui.add(
                    egui::Image::new(src)
                        .fit_to_exact_size(egui::vec2(15.0, 15.0))
                        .sense(egui::Sense::click()),
                )
            });
            let r = form::add_selectable(ui, egui::Button::selectable(on, label));
            r.clicked() || icon.is_some_and(|i| i.clicked())
        })
        .inner;
    ui.spacing_mut().interact_size.y = saved_h;
    hit
}

/// A muted note under a tree row, indented past the caret and wrapped at
/// the column's width: a row of `ui.horizontal` does not wrap, so a long
/// sentence there was cut at the column's edge.
fn tree_note(ui: &mut egui::Ui, theme: &Theme, text: &str) {
    egui::Frame::NONE
        .inner_margin(egui::Margin {
            left: 14,
            ..Default::default()
        })
        .show(ui, |ui| form::hint(ui, theme, text));
}

pub struct NoSqlFactory;

impl ToolFactory for NoSqlFactory {
    fn descriptor(&self) -> &ToolDescriptor {
        &DESCRIPTOR
    }
    fn create(&self, services: &Services, restore: Option<serde_json::Value>) -> Box<dyn Tool> {
        let state: State = restore
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        let mut tool = NoSqlTool::new(state);
        if tool.state.conn_id.is_some() {
            tool.connect(services);
        }
        Box::new(tool)
    }
}

/// What the workspace restores. Never a secret.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub conn_id: Option<String>,
    pub database: Option<String>,
    pub container: Option<String>,
    pub tab: Tab,
    pub view: View,
    pub filter: String,
    /// Each container's filter, kept when another container is picked
    /// and restored on coming back: a filter is written for one table's
    /// columns and is never run on another's.
    pub filters: std::collections::HashMap<String, String>,
    pub projection: String,
    pub sort: String,
    pub limit: i64,
    pub skip: i64,
    pub pipeline: String,
    /// The Search tab's own state, for an Elasticsearch connection.
    pub search: SearchState,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tab {
    #[default]
    Find,
    Aggregate,
    Indexes,
    /// The fields a sample has (FEAT-0209).
    Schema,
    /// A CouchDB database's views (FEAT-0213).
    Views,
    /// A CouchDB server's replications (FEAT-0214).
    Replication,
    /// The CQL console of a Cassandra connection (FEAT-0174).
    Console,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum View {
    #[default]
    Table,
    Tree,
    Json,
}

/// What a file dialog was opened for.
enum FileFor {
    /// A JSON Schema to write.
    Schema(String),
    /// A collection to write.
    Export(ExportForm),
    /// A file to read into this container.
    Import(StoreKind, ContainerRef),
}

enum Popup {
    /// Delete one document.
    Delete {
        doc: Document,
    },
    /// Delete everything the filter matches; the count arrives first.
    DeleteMany {
        filter: String,
        typed: String,
    },
    /// A read that scans a large table (FEAT-0215).
    Scan(crate::runner::ScanAsk),
    /// A planned write's statement, shown before it runs.
    Review(Review),
    /// New Index's form (FEAT-0207).
    NewIndex(IndexForm),
    /// What to export, and as what (FEAT-0210).
    Export(ExportForm),
    /// What to do with a file's documents (FEAT-0211).
    Import(ImportForm),
    /// Where a copy of the collection goes (FEAT-0212).
    Copy(CopyForm),
    /// Drop an index: its name is typed first.
    DropIndex(DropAsk),
    /// New View's and Edit View's form (FEAT-0213).
    View(Box<ViewForm>),
    DropView(ViewDrop),
    /// New Replication (FEAT-0214).
    Replicate(Box<ReplicationForm>),
    StopReplication(ReplicationStop),
    /// A console statement that writes or changes the schema, shown
    /// before it runs; `need` is the name a typed confirmation asks for.
    ConsoleAsk {
        statement: String,
        class: crate::cassandra::console::Class,
        need: Option<String>,
        typed: String,
    },
}

pub struct NoSqlTool {
    state: State,
    shared: Arc<Mutex<Shared>>,
    cmd: Option<mpsc::Sender<Cmd>>,
    conn_name: String,
    /// `user@host:port`, or `host:port` when the store needs no user.
    /// Kept here because `header()` runs every frame with no services.
    session_label: String,
    session_user: String,
    conn_error: Option<String>,
    waiting_for_vault: bool,
    read_only_profile: bool,
    protected: bool,
    writes_unlocked: bool,
    /// The unlock's question, while it is open (CR-0111).
    allow_ask: hs_core::environments::AllowWritesAsk,
    env_id: Option<String>,
    env_name: String,
    kind: Option<StoreKind>,
    /// Databases whose containers are shown.
    open_dbs: std::collections::HashSet<String>,
    table: TableState,
    /// The Index pane's table.
    indexes_table: TableState,
    /// The document being edited, and its text.
    editing: Option<(Document, String)>,
    /// The open document beside another (FEAT-0236).
    comparing: Option<crate::compare_ui::CompareDialog>,
    /// `true` while the editor holds a new document.
    inserting: bool,
    popup: Option<Popup>,
    seen_run: u64,
    built: Option<Built>,
    /// Cancels the read in flight; dropped with the tab, which cancels it
    /// too.
    cancel: Option<runner::Cancel>,
    /// A store that pages by state: where each page walked so far
    /// started (`None` for the first), the last being the page on screen.
    /// Kept here, never in the persisted `State`.
    pages: Vec<Option<Vec<u8>>>,
    /// The number of the page on screen, from 1.
    page_no: usize,
    /// The query the walk started with: a page state
    /// belongs to its query, so Next and Previous keep reading that one
    /// even after the boxes are edited (Run starts a new walk).
    walk: Query,
    /// The runner's write count last seen, to read the page again after a
    /// reviewed write.
    seen_written: u64,
    /// Import… was pressed; asked for once the tab has been drawn.
    wants_import: bool,
    /// The CQL console, made when its sub-tab is first drawn.
    console: Option<crate::cql_ui::CqlConsole>,
    /// The console's read: the statement and where each walked page
    /// started, as Find's are kept (never persisted).
    console_walk: String,
    console_pages: Vec<Option<Vec<u8>>>,
    console_page_no: usize,
    /// The connection's keyspace, for completion.
    cql_keyspace: String,
    /// Review-only assistant (ADR-019): it reads the open container and the
    /// query on screen, and a filter it writes can be inserted but not run
    /// by it.
    assistant: hs_ui::ai_assistant::AssistantPanel,
    /// The database column is shown (the toolbar's first item).
    show_tree: bool,
    /// Find's results area shows the plan instead of the documents.
    show_plan: bool,
    schema: SchemaTab,
    views: ViewsTab,
    replications: ReplicationTab,
    file_ask: hs_core::file_dialog::FileAsk<FileFor>,
    /// The Search tab, when the connection is an Elasticsearch cluster
    /// rather than a document store (docs/tools/elk.md §6).
    search: Option<SearchTab>,
    /// The profile is an Elasticsearch cluster, known before the Search
    /// tab connects: a tab waiting for the vault wears its mark and
    /// header, not a document store's (BUG-0137).
    is_search: bool,
    /// The dashboard's Elasticsearch cards' health (docs/tools/elk.md §8).
    health: crate::health::Board,
    /// This is the activity's home tab, the dashboard: only it lists
    /// Refresh Cluster Health, the one place that command acts.
    home: bool,
    /// The saved Elasticsearch profiles' ids; `None` once the connections
    /// changed, to be read again.
    cluster_ids: Option<Vec<String>>,
    /// The cards' status lines, and the board version and theme colours
    /// they were worded for.
    #[allow(clippy::type_complexity)] // a cache key beside what it keys
    cards: Option<(
        (u64, egui::Color32, egui::Color32),
        std::collections::HashMap<String, hs_ui::dashboard::CardStatus>,
    )>,
}

/// What the reopen for Allow Writes keeps (BUG-0155): the row editor
/// and the keyspaces open in the tree.
type KeptView = (
    Option<(Document, String)>,
    std::collections::HashSet<String>,
);

impl NoSqlTool {
    fn new(state: State) -> NoSqlTool {
        NoSqlTool {
            state,
            shared: Arc::new(Mutex::new(Shared::default())),
            cmd: None,
            conn_name: String::new(),
            session_label: String::new(),
            session_user: String::new(),
            conn_error: None,
            waiting_for_vault: false,
            is_search: false,
            read_only_profile: false,
            protected: false,
            writes_unlocked: false,
            allow_ask: Default::default(),
            env_id: None,
            env_name: String::new(),
            kind: None,
            open_dbs: Default::default(),
            table: TableState::default(),
            indexes_table: TableState::default(),
            editing: None,
            comparing: None,
            inserting: false,
            popup: None,
            seen_run: 0,
            built: None,
            cancel: None,
            pages: vec![None],
            page_no: 1,
            walk: Query::with_limit(DEFAULT_LIMIT),
            seen_written: 0,
            wants_import: false,
            console: None,
            console_walk: String::new(),
            console_pages: vec![None],
            console_page_no: 1,
            cql_keyspace: String::new(),
            assistant: hs_ui::ai_assistant::AssistantPanel::default(),
            show_tree: true,
            show_plan: false,
            schema: SchemaTab::default(),
            views: ViewsTab::default(),
            replications: ReplicationTab::default(),
            file_ask: Default::default(),
            search: None,
            health: crate::health::Board::default(),
            home: false,
            cluster_ids: None,
            cards: None,
        }
    }

    /// Ask each saved Elasticsearch cluster for its health, on the runtime
    /// (docs/tools/elk.md §8). The profile, the environment's variables
    /// and the vault are read here, as Connect reads them, so a locked
    /// vault is said at once and the master password is never asked for.
    fn ask_health(&mut self, s: &Services, ids: &[String]) {
        use crate::health::Read;
        use hs_core::service_auth::AuthError;
        let envs = s.environments.read().clone();
        for id in ids {
            // A read still on its way is waited for, not asked again.
            if !self.health.wants(id) {
                continue;
            }
            let Some(profile) = s.connections.read().by_id(id).cloned() else {
                continue;
            };
            let env_id = profile.environment.clone();
            let lookup = |v: &str| envs.substitute(v, env_id.as_deref(), &[]);
            let config = hs_core::elastic::ElasticFields::from_table(&profile.fields)
                .resolve(s.secrets.as_ref(), &lookup);
            let mut config = match config {
                Ok(config) => config,
                Err(AuthError::VaultLocked) => {
                    self.health.set(id, Read::VaultLocked);
                    continue;
                }
                Err(other) => {
                    self.health.set(id, Read::Failed(auth_sentence(s, &other)));
                    continue;
                }
            };
            config.timeout = crate::health::HEALTH_TIMEOUT;
            let writer = self.health.start(id);
            // The client is built on the runtime: it opens the CA file.
            s.runtime.spawn(async move {
                let answer = async { hs_core::elastic::Elastic::new(config)?.health().await }.await;
                writer.put(match answer {
                    Ok(h) => Read::Health(h),
                    Err(e) => Read::Failed(hs_core::fmt::sentence(&e)),
                });
            });
        }
        self.health.asked_all();
    }

    /// The saved Elasticsearch profiles' ids, read again when the
    /// connections changed; and their cards' status lines, worded again
    /// when a read landed, the profiles changed or the theme did - never
    /// in every frame.
    fn health_cards(
        &mut self,
        s: &Services,
        theme: &Theme,
    ) -> Option<&std::collections::HashMap<String, hs_ui::dashboard::CardStatus>> {
        if self.cluster_ids.is_none() {
            self.cluster_ids = Some(
                s.connections
                    .read()
                    .all()
                    .iter()
                    .filter(|c| c.kind == SEARCH_KIND)
                    .map(|c| c.id.clone())
                    .collect(),
            );
            self.cards = None;
        }
        let ids = self.cluster_ids.clone().unwrap_or_default();
        if ids.is_empty() {
            return None;
        }
        let key = (
            self.health.version(),
            crate::health::tone_colour(theme, crate::health::Tone::Muted),
            theme.success,
        );
        if self.cards.as_ref().is_none_or(|(k, _)| *k != key) {
            let cards = self
                .health
                .reads()
                .into_iter()
                .filter(|(id, _)| ids.contains(id))
                .map(|(id, (read, refreshing))| {
                    let (tone, key, args) = crate::health::card_status(&read);
                    let args: Vec<(&str, &str)> =
                        args.iter().map(|(k, v)| (*k, v.as_str())).collect();
                    let mut text = s.i18n.t_args(key, &args);
                    if refreshing {
                        text = s.i18n.t_args("nosql-health-refreshing", &[("line", &text)]);
                    }
                    (
                        id,
                        hs_ui::dashboard::CardStatus {
                            colour: crate::health::tone_colour(theme, tone),
                            text,
                        },
                    )
                })
                .collect();
            self.cards = Some((key, cards));
        }
        self.cards.as_ref().map(|(_, cards)| cards)
    }

    /// The connection kind on screen, for its mark: the store's, or the
    /// Search tab's.
    fn conn_kind(&self) -> Option<&'static str> {
        if self.search.is_some() || self.is_search {
            Some(SEARCH_KIND)
        } else {
            self.kind.map(|k| k.connection_kind())
        }
    }

    /// Open an Elasticsearch profile in the Search tab. The profile, the
    /// environment's variables and the vault are read here, so a locked
    /// vault is a sentence; the client is built by the tab's first read,
    /// on the runtime.
    fn connect_search(&mut self, s: &Services, profile: &hs_core::connections::ConnectionProfile) {
        use hs_core::service_auth::AuthError;
        let envs = s.environments.read().clone();
        let env_id = profile.environment.clone();
        let lookup = move |v: &str| envs.substitute(v, env_id.as_deref(), &[]);
        let fields = hs_core::elastic::ElasticFields::from_table(&profile.fields);
        match fields.resolve(s.secrets.as_ref(), &lookup) {
            Ok(config) => {
                tracing::info!("nosql: opening {} ({SEARCH_KIND})", self.conn_name);
                let mut tab = SearchTab::new(s, config, &mut self.state.search);
                // Its Kibana, read again by the tab's Refresh.
                tab.set_kibana(s, &profile.id);
                self.search = Some(tab);
            }
            Err(e) => {
                self.waiting_for_vault = e == AuthError::VaultLocked;
                self.conn_error = Some(auth_sentence(s, &e));
            }
        }
    }

    /// Open what the Search tab asked for - Discover, a saved object - in
    /// the Browser activity, or say in a toast why it could not.
    fn open_search_url(&mut self, cx: &mut ToolContext) {
        let Some(answer) = self.search.as_mut().and_then(SearchTab::take_url) else {
            return;
        };
        match answer {
            Ok(url) => cx.open("browser", Some(OpenRequest::Url { url })),
            Err(e) => cx.toast(ToastLevel::Error, e),
        }
    }

    /// Writes are refused on a read-only profile, and on a protected
    /// environment until the tab unlocks them.
    fn read_only(&self) -> bool {
        self.read_only_profile || (self.protected && !self.writes_unlocked)
    }

    fn container(&self) -> Option<ContainerRef> {
        Some(ContainerRef::new(
            self.state.database.clone()?,
            self.state.container.clone()?,
        ))
    }

    fn pages_by_state(&self) -> bool {
        self.kind.is_some_and(StoreKind::pages_by_state)
    }

    fn query(&self) -> Query {
        if self.pages_by_state() {
            return Query {
                page: self.pages.last().cloned().flatten(),
                ..self.walk.clone()
            };
        }
        Query {
            filter: self.state.filter.clone(),
            projection: self.state.projection.clone(),
            sort: self.state.sort.clone(),
            limit: if self.state.limit > 0 {
                self.state.limit
            } else {
                DEFAULT_LIMIT
            },
            skip: self.state.skip.max(0),
            page: None,
        }
    }

    fn page_limit(&self) -> i64 {
        if self.state.limit > 0 {
            self.state.limit
        } else {
            DEFAULT_LIMIT
        }
    }

    /// Whether the toolbar offers the unlock: a protected environment's
    /// tab that has not been unlocked. A read-only profile has none.
    fn can_unlock(&self) -> bool {
        self.protected && !self.writes_unlocked && !self.read_only_profile
    }

    /// The environment that locks the tab now and can be unlocked.
    fn unlock_env(&self) -> Option<String> {
        self.can_unlock().then(|| self.env_name.clone())
    }

    /// The toolbar's unlock asks first (CR-0111): the click itself
    /// allows nothing.
    fn ask_allow_writes(&mut self) {
        let lock = self.unlock_env();
        self.allow_ask.ask(lock.as_deref());
    }

    /// Allow Writes on that question: the one place the tab is unlocked,
    /// and only for the environment the question named. `true` when it
    /// was.
    fn allow_writes_confirmed(&mut self) -> bool {
        let lock = self.unlock_env();
        if self.allow_ask.confirm(lock.as_deref()).is_some() {
            self.writes_unlocked = true;
            return true;
        }
        false
    }

    /// The unlock's question (CR-0111). Drawn with the toolbar, where its
    /// button is, so it is there in every state the button is.
    fn allow_writes_question(
        &mut self,
        ctx: &egui::Context,
        s: &Services,
        theme: &hs_ui::theme::Theme,
    ) {
        let Some(env) = self.allow_ask.asked().map(str::to_string) else {
            return;
        };
        match hs_ui::dialog::confirm(
            ctx,
            theme,
            "nosql-allow-writes",
            &s.t("nosql-allow-writes-title"),
            &s.i18n.t_args("nosql-allow-writes-body", &[("env", &env)]),
            &format!("{} {}", ph::LOCK_OPEN, s.t("nosql-allow-writes")),
            &s.t("cancel"),
            true,
        ) {
            hs_ui::dialog::DialogResult::Ok => {
                if self.allow_writes_confirmed() && self.bakes_read_only() {
                    // The session was opened read-only; writes need one
                    // that is not.
                    self.reopen_for_writes(s);
                }
            }
            hs_ui::dialog::DialogResult::Cancel => self.allow_ask.cancel(),
            hs_ui::dialog::DialogResult::Open => {}
        }
    }

    /// Take the environment as it is now (BUG-0108). `protected` and
    /// `env_name` are kept from the connect, but the environment can
    /// become protected afterwards: the active one is switched, it is
    /// ticked Protected in Settings, or it is only known after a restored
    /// tab has connected. A change takes Allow Writes back - it was given
    /// for the environment it named. `true` when the session's own
    /// read-only flag, set when it opened, is now wrong.
    fn follow(&mut self, env_name: String, protected: bool) -> bool {
        let was = self.read_only();
        self.env_name = env_name;
        self.protected = protected;
        self.writes_unlocked = false;
        // A question that named the environment the tab has left is
        // dropped (CR-0111).
        let lock = self.unlock_env();
        self.allow_ask.follow(lock.as_deref());
        self.read_only() != was
    }

    /// Before anything is offered or sent: follow the connection's
    /// environment as it is on this frame (BUG-0108). Not the Search
    /// tab: it reads, and there is nothing for an environment to lock.
    fn follow_environment(&mut self, s: &Services) {
        if self.state.conn_id.is_none() || self.kind.is_none() {
            return;
        }
        if let Some((name, protected)) = s.env_change(
            self.state.conn_id.as_deref(),
            &self.env_name,
            self.protected,
        ) && self.follow(name, protected)
            && self.bakes_read_only()
        {
            self.connect(s);
        }
        self.shared.lock().read_only = self.read_only();
    }

    /// Whether the open session refuses writes on a flag it was opened
    /// with (Cassandra's and DynamoDB's do), so a change of the guard reconnects it.
    fn bakes_read_only(&self) -> bool {
        matches!(self.kind, Some(StoreKind::Cassandra | StoreKind::Dynamo)) && self.cmd.is_some()
    }

    /// Open the session again for Allow Writes without starting the tab
    /// from nothing (BUG-0155): the user was sent to the unlock from a
    /// row being typed, and comes back to it.
    fn reopen_for_writes(&mut self, s: &Services) {
        let kept = self.keep_view();
        self.connect(s);
        self.restore_view(kept);
    }

    /// What `connect` would take and the reopen gives back: the row
    /// editor with its text, and the keyspaces open in the tree.
    fn keep_view(&mut self) -> KeptView {
        (self.editing.take(), std::mem::take(&mut self.open_dbs))
    }

    /// After the reopen: the open keyspaces are listed again, the picked
    /// table is read again, and the editor is put back last - a read
    /// closes it. The commands wait in the runner's queue until the
    /// session is open.
    fn restore_view(&mut self, (editing, mut open_dbs): KeptView) {
        open_dbs.retain(|db| {
            self.read_designs(db);
            self.send(Cmd::Containers {
                database: db.clone(),
            })
        });
        self.open_dbs = open_dbs;
        self.run_find();
        self.editing = editing;
    }

    fn connect(&mut self, s: &Services) {
        // A read the old session still has in flight is not waited for.
        if let Some(c) = self.cancel.take() {
            c.cancel();
        }
        self.pages = vec![None];
        self.page_no = 1;
        self.console_pages = vec![None];
        self.console_page_no = 1;
        if let Some(c) = &mut self.console {
            c.schema_changed();
        }
        self.cmd = None;
        self.shared = Arc::new(Mutex::new(Shared::default()));
        self.conn_error = None;
        self.waiting_for_vault = false;
        self.popup = None;
        self.allow_ask.cancel();
        self.editing = None;
        self.open_dbs.clear();
        self.views = ViewsTab::default();
        self.replications = ReplicationTab::default();
        // Dropping the Search tab stops its session: what it still has on
        // its way is dropped with it.
        self.search = None;
        self.is_search = false;
        self.kind = None;
        let Some(id) = self.state.conn_id.clone() else {
            return;
        };
        let profile = {
            let conns = s.connections.read();
            let Some(c) = conns.by_id(&id) else {
                self.conn_error = Some(s.t("nosql-no-profile"));
                return;
            };
            c.clone()
        };
        if profile.kind == SEARCH_KIND {
            self.is_search = true;
            self.conn_name = profile.name.clone();
            self.session_user.clear();
            self.session_label = profile_place(&profile, false);
            self.read_only_profile = profile.read_only;
            self.env_id = profile.environment.clone();
            // The Search tab reads; there is nothing for a protected
            // environment to lock.
            self.protected = false;
            self.env_name.clear();
            self.connect_search(s, &profile);
            return;
        }
        let (fields, read_only, env_id, name) = (
            NoSqlFields::from_table(&profile.kind, &profile.fields),
            profile.read_only,
            profile.environment.clone(),
            profile.name.clone(),
        );
        self.conn_name = name;
        self.cql_keyspace = fields.database.trim().to_string();
        // An access key is no user's name: the place alone.
        let dynamo = fields.store_kind() == Some(StoreKind::Dynamo);
        self.session_user = if dynamo {
            String::new()
        } else {
            fields.user.clone()
        };
        self.session_label = if self.session_user.is_empty() {
            fields.place()
        } else {
            format!("{}@{}", fields.user, fields.place())
        };
        self.read_only_profile = read_only;
        self.env_id = env_id.clone();
        self.kind = fields.store_kind();
        {
            let envs = s.environments.read();
            let env = env_id
                .as_deref()
                .or(envs.active.as_deref())
                .and_then(|e| envs.by_id(e));
            self.protected = env.is_some_and(|e| e.protected);
            self.env_name = env.map(|e| e.name.clone()).unwrap_or_default();
        }
        let Some(kind) = self.kind else {
            self.conn_error = Some(
                s.i18n
                    .t_args("nosql-unknown-kind", &[("kind", &fields.kind)]),
            );
            return;
        };
        let opener = match crate::open::opening(s, &fields, kind, self.read_only(), env_id) {
            Ok(o) => o,
            Err(e) => {
                self.waiting_for_vault = e == ProfileError::VaultLocked;
                self.conn_error = Some(crate::open::words(s, e));
                return;
            }
        };
        tracing::info!("nosql: connecting {} ({})", self.conn_name, fields.kind);
        let (tx, cancel) = runner::spawn(&s.runtime, opener, self.shared.clone(), self.audit(s));
        self.cmd = Some(tx);
        self.cancel = Some(cancel);
    }

    fn send(&self, cmd: Cmd) -> bool {
        match &self.cmd {
            Some(tx) => tx.try_send(cmd).is_ok(),
            None => false,
        }
    }

    /// Run the query from its first page.
    fn run_find(&mut self) {
        self.pages = vec![None];
        self.page_no = 1;
        self.walk = Query {
            filter: self.state.filter.clone(),
            projection: self.state.projection.clone(),
            sort: self.state.sort.clone(),
            ..Query::with_limit(self.page_limit())
        };
        self.find_page();
    }

    /// Open another container: the filter of the one left is kept under
    /// its name, and the new one's own filter (or none) comes back.
    fn pick_container(&mut self, db: String, name: String) {
        let new = ContainerRef::new(db.clone(), name.clone());
        if let Some(old) = self.container()
            && old != new
        {
            let filter = std::mem::take(&mut self.state.filter);
            if filter.trim().is_empty() {
                self.state.filters.remove(&old.display());
            } else {
                self.state.filters.insert(old.display(), filter);
            }
        }
        if self.container().as_ref() != Some(&new) {
            self.state.filter = self
                .state
                .filters
                .get(&new.display())
                .cloned()
                .unwrap_or_default();
        }
        self.state.database = Some(db);
        self.state.container = Some(name);
        self.state.skip = 0;
        // A plan is of one container's query.
        self.show_plan = false;
        let mut sh = self.shared.lock();
        sh.explain = Load::Idle;
        sh.explain_of = None;
    }

    /// Ask the server how it runs the query on screen.
    fn explain(&mut self) {
        if let Some(c) = self.container() {
            self.show_plan = true;
            self.send(Cmd::Explain {
                container: c,
                query: self.query(),
            });
        }
    }

    /// Read the page on screen (again).
    fn find_page(&mut self) {
        if let Some(c) = self.container() {
            self.editing = None;
            self.show_plan = false;
            self.send(Cmd::Find {
                container: c,
                query: self.query(),
            });
        }
    }

    /// The next page: by the state the last page returned, or by skip.
    fn next_page(&mut self) {
        if self.pages_by_state() {
            let next = self
                .shared
                .lock()
                .summary
                .as_ref()
                .and_then(|s| s.next_page.clone());
            let Some(next) = next else {
                return;
            };
            self.pages.push(Some(next));
            if self.pages.len() > MAX_WALKED {
                self.pages.remove(0);
            }
            self.page_no += 1;
        } else {
            self.state.skip += self.page_limit();
        }
        self.find_page();
    }

    /// The page before: one already walked, read again from where it
    /// started; or by skip.
    fn previous_page(&mut self) {
        if self.pages_by_state() {
            if self.pages.len() < 2 {
                return;
            }
            self.pages.pop();
            self.page_no = self.page_no.saturating_sub(1).max(1);
        } else {
            self.state.skip = (self.state.skip - self.page_limit()).max(0);
        }
        self.find_page();
    }

    /// Why a write is refused here, as its Fluent key: a read-only profile,
    /// or a protected environment until the tab unlocks writes.
    fn write_refusal(&self) -> Option<&'static str> {
        if self.read_only_profile {
            Some("nosql-refused-read-only")
        } else if self.protected && !self.writes_unlocked {
            Some("nosql-refused-protected")
        } else {
            None
        }
    }

    /// The refusal in words, naming the protected environment; `None`
    /// when a write may go.
    fn refusal_text(&self, s: &Services) -> Option<String> {
        self.write_refusal()
            .map(|key| s.i18n.t_args(key, &[("env", &self.env_name)]))
    }

    /// What this tab's writes are recorded with (docs/06, the audit log).
    fn audit(&self, s: &Services) -> hs_core::audit::Scope {
        s.audit_scope("nosql", self.state.conn_id.as_deref().unwrap_or_default())
    }

    fn note_refused(&self, s: &Services, cmd: &Cmd, why: &str) {
        if let Some(w) = runner::written(cmd) {
            self.audit(s).refused(w.verb, &w.target, &w.detail, why);
        }
    }

    /// Ask before a write the guards cover, or run it now.
    fn guarded(&mut self, cx: &mut ToolContext, cmd: Cmd) {
        if let Some(why) = self.refusal_text(cx.services) {
            self.note_refused(cx.services, &cmd, &why);
            cx.toast(ToastLevel::Error, why);
            return;
        }
        self.send(cmd);
    }
}

impl Tool for NoSqlTool {
    fn wants_home_tab(&self) -> bool {
        true
    }

    fn home_is_dashboard(&self) -> bool {
        true
    }
    fn subtitle(&self) -> Option<String> {
        if let Some(tab) = &self.search {
            return Some(tab.subtitle(&self.conn_name));
        }
        let kind = self.kind.map(|k| k.label().to_string()).unwrap_or_default();
        match (kind.is_empty(), self.conn_name.is_empty()) {
            (true, true) => None,
            (true, false) => Some(self.conn_name.clone()),
            (false, true) => Some(kind),
            (false, false) => Some(format!("{kind} · {}", self.conn_name)),
        }
    }

    fn descriptor(&self) -> &ToolDescriptor {
        &DESCRIPTOR
    }

    fn title(&self) -> std::borrow::Cow<'_, str> {
        if self.conn_name.is_empty() {
            std::borrow::Cow::Borrowed("NoSQL")
        } else {
            std::borrow::Cow::Borrowed(&self.conn_name)
        }
    }

    fn current_connection(&self) -> Option<&str> {
        self.state.conn_id.as_deref()
    }

    /// The connection, which store it is, its version and the session.
    fn header(&self) -> Option<hs_core::tool::ToolHeader> {
        if self.conn_name.is_empty() {
            return None;
        }
        if let Some(tab) = &self.search {
            return Some(tab.header(&self.conn_name));
        }
        // Not connected yet (a locked vault): the cluster's mark and name.
        if self.is_search {
            return Some(hs_ui::icons::conn_icon(SEARCH_KIND, "").header(self.conn_name.clone()));
        }
        let (store, version) = match self.shared.lock().status.clone() {
            Some(Status::Ready { kind, version }) => (kind.label().to_string(), version),
            _ => (String::new(), String::new()),
        };
        Some(
            hs_ui::icons::conn_icon(self.kind?.connection_kind(), "")
                .header(self.conn_name.clone())
                .fact("Database", store)
                .fact("Version", version)
                .fact(
                    // CouchDB is usually reached with a user, MongoDB often
                    // without one; naming the host plainly beats "@host".
                    if self.session_user.is_empty() {
                        "Host"
                    } else {
                        "Session"
                    },
                    self.session_label.clone(),
                ),
        )
    }

    /// The store's own mark, so Mongo and Couch are told apart.
    fn tab_icon(&self) -> Option<&'static str> {
        if self.conn_name.is_empty() {
            return None;
        }
        let kind = self.conn_kind()?;
        Some(hs_ui::icons::connection_icon(kind, ""))
    }

    /// The product's logo on the tab, where it has one (CR-0036).
    fn tab_icon_uri(&self) -> Option<String> {
        self.tab_icon()?;
        hs_ui::icons::conn_icon(self.conn_kind()?, "").uri()
    }

    /// The product's colour for the tab's glyph, where it has no logo.
    fn tab_icon_colour(&self) -> Option<egui::Color32> {
        self.tab_icon()?;
        hs_ui::icons::conn_icon(self.conn_kind()?, "").brand()
    }

    /// A renamed profile renames its tab. The name is the only thing
    /// taken: a rename must not disturb a live session.
    fn on_event(&mut self, ev: &hs_core::events::Event, cx: &mut ToolContext) {
        match ev {
            // The dashboard reads its clusters' ids again.
            hs_core::events::Event::ConnectionsChanged => self.cluster_ids = None,
            // Cards that said the vault was locked are asked again.
            hs_core::events::Event::VaultUnlocked => {
                self.health.unlocked();
                // A tab that could not read its credential connects now,
                // as the other activities' tabs do (BUG-0137).
                if self.waiting_for_vault {
                    self.connect(cx.services);
                }
                cx.services.runtime.waker().request_repaint();
            }
            _ => {}
        }
        if matches!(ev, hs_core::events::Event::ConnectionsChanged)
            && let Some(id) = self.state.conn_id.clone()
            && let Some(name) = cx
                .services
                .connections
                .read()
                .by_id(&id)
                .map(|c| c.name.clone())
        {
            self.conn_name = name;
        }
    }

    fn save_state(&self) -> serde_json::Value {
        serde_json::to_value(&self.state).unwrap_or(serde_json::Value::Null)
    }

    fn open(&mut self, item: OpenRequest, cx: &mut ToolContext) -> bool {
        match item {
            OpenRequest::Connection { id } => {
                // Open, unless this tab already holds a live session of it
                // - a store's, or the Search tab.
                if self.state.conn_id.as_deref() != Some(&id)
                    || (self.cmd.is_none() && self.search.is_none())
                {
                    if self.state.conn_id.as_deref() != Some(&id) {
                        // Another cluster's index, body and views are not
                        // this one's.
                        self.state.search = SearchState::default();
                        // Nor is its Allow Writes (BUG-0108).
                        self.writes_unlocked = false;
                    }
                    self.state.conn_id = Some(id);
                    self.state.database = None;
                    self.state.container = None;
                    self.connect(cx.services);
                }
                true
            }
            _ => false,
        }
    }

    fn commands(&self) -> Vec<CommandDescriptor> {
        if let Some(tab) = &self.search {
            return tab.commands();
        }
        let c = |id: &str, title: &str| CommandDescriptor {
            id: id.into(),
            title: title.into(),
            shortcut_action: None,
        };
        vec![
            c("nosql.db_column", "NoSQL: Toggle Database Column"),
            c("nosql.run", "NoSQL: Run the Query"),
            c("nosql.count", "NoSQL: Count Matches"),
            c("nosql.insert", "NoSQL: New Document"),
            c("nosql.refresh", "NoSQL: Refresh Containers"),
            c("nosql.reconnect", "NoSQL: Reconnect"),
            c("nosql.ai", "NoSQL: AI Assistant"),
            c("nosql.next_page", "NoSQL: Next Page"),
            c("nosql.previous_page", "NoSQL: Previous Page"),
            c("nosql.cancel", "NoSQL: Cancel the Read"),
            c("nosql.cql", "NoSQL: Open the CQL Console"),
            CommandDescriptor {
                shortcut_action: Some("nosql.new_index".into()),
                ..c("nosql.new_index", "NoSQL: New Index")
            },
            CommandDescriptor {
                shortcut_action: Some("nosql.views".into()),
                ..c("nosql.views", "NoSQL: Open the CouchDB Views")
            },
            CommandDescriptor {
                shortcut_action: Some("nosql.new_view".into()),
                ..c("nosql.new_view", "NoSQL: New CouchDB View")
            },
            CommandDescriptor {
                shortcut_action: Some("nosql.replication".into()),
                ..c("nosql.replication", "NoSQL: Open the CouchDB Replications")
            },
            CommandDescriptor {
                shortcut_action: Some("nosql.new_replication".into()),
                ..c("nosql.new_replication", "NoSQL: New CouchDB Replication")
            },
            CommandDescriptor {
                shortcut_action: Some("nosql.explain".into()),
                ..c("nosql.explain", "NoSQL: Explain the Query")
            },
            CommandDescriptor {
                shortcut_action: Some("nosql.compare".into()),
                ..c("nosql.compare", "NoSQL: Compare the Open Document")
            },
            CommandDescriptor {
                shortcut_action: Some("nosql.export".into()),
                ..c("nosql.export", "NoSQL: Export the Collection")
            },
            CommandDescriptor {
                shortcut_action: Some("nosql.import".into()),
                ..c("nosql.import", "NoSQL: Import Into the Collection")
            },
            CommandDescriptor {
                shortcut_action: Some("nosql.copy".into()),
                ..c("nosql.copy", "NoSQL: Copy the Collection To…")
            },
            CommandDescriptor {
                shortcut_action: Some("nosql.schema".into()),
                ..c("nosql.schema", "NoSQL: Read the Schema From a Sample")
            },
            CommandDescriptor {
                id: "nosql.run".into(),
                title: "NoSQL: Run the CQL Statement".into(),
                shortcut_action: Some("run".into()),
            },
        ]
        .into_iter()
        // The dashboard's health is the home tab's: a connection's tab
        // has nothing for it to refresh.
        .chain(
            self.home
                .then(|| c("nosql.health.refresh", "NoSQL: Refresh Cluster Health")),
        )
        .collect()
    }

    fn run_command(&mut self, id: &str, cx: &mut ToolContext) -> bool {
        // A shortcut or the palette sends a verb without a control.
        self.follow_environment(cx.services);
        // The Search tab runs its own; the column, the assistant and
        // Reconnect below are the same for both shapes of tab.
        if let Some(tab) = &mut self.search {
            if tab.run_command(id, cx.services, &mut self.state.search) {
                self.open_search_url(cx);
                return true;
            }
            if !matches!(id, "nosql.db_column" | "nosql.ai" | "nosql.reconnect") {
                return false;
            }
        }
        match id {
            "nosql.db_column" => {
                self.show_tree = !self.show_tree;
                true
            }
            "nosql.next_page" => {
                self.next_page();
                true
            }
            "nosql.previous_page" => {
                self.previous_page();
                true
            }
            "nosql.cancel" => {
                if let Some(c) = &self.cancel {
                    c.cancel();
                }
                true
            }
            "nosql.ai" => {
                self.assistant.toggle("NoSQL");
                true
            }
            // Ctrl+Enter (the rebindable "run") and the palette: the
            // console's statement on the CQL sub-tab, else the query.
            "nosql.run" | "run" if self.state.tab == Tab::Console => {
                if let Some(c) = &self.console {
                    let statement = c.statement();
                    self.console_run(cx, statement);
                }
                true
            }
            "nosql.run" => {
                self.run_find();
                true
            }
            "nosql.cql" if self.kind == Some(StoreKind::Cassandra) => {
                self.state.tab = Tab::Console;
                true
            }
            "nosql.explain" if self.kind.is_some_and(StoreKind::has_explain) => {
                self.state.tab = Tab::Find;
                self.explain();
                true
            }
            "nosql.export" if self.container().is_some() => {
                self.ask_export();
                true
            }
            "nosql.import" if self.kind.is_some_and(StoreKind::has_import) => {
                self.ask_import(cx);
                true
            }
            "nosql.copy" if self.kind.is_some_and(StoreKind::has_import) => {
                self.ask_copy();
                true
            }
            "nosql.schema" if self.kind.is_some() => {
                self.state.tab = Tab::Schema;
                true
            }
            "nosql.views" if self.kind == Some(StoreKind::Couch) => {
                self.state.tab = Tab::Views;
                true
            }
            "nosql.replication" if self.kind == Some(StoreKind::Couch) => {
                self.state.tab = Tab::Replication;
                true
            }
            "nosql.new_replication" if self.kind == Some(StoreKind::Couch) => {
                if let Some(why) = self.refusal_text(cx.services) {
                    cx.toast(ToastLevel::Error, why);
                } else {
                    self.state.tab = Tab::Replication;
                    self.new_replication(cx.services);
                }
                true
            }
            "nosql.new_view" if self.kind == Some(StoreKind::Couch) => {
                if let Some(why) = self.refusal_text(cx.services) {
                    cx.toast(ToastLevel::Error, why);
                } else {
                    self.state.tab = Tab::Views;
                    self.new_view(cx.services);
                }
                true
            }
            "nosql.new_index" if self.kind.is_some_and(|k| k.edits_indexes()) => {
                if let Some(why) = self.refusal_text(cx.services) {
                    cx.toast(ToastLevel::Error, why);
                } else {
                    self.state.tab = Tab::Indexes;
                    self.new_index();
                }
                true
            }
            "nosql.compare" => {
                if !self.open_compare() {
                    cx.toast(ToastLevel::Info, cx.services.t("nosql-compare-none"));
                }
                true
            }
            "nosql.count" => {
                if let Some(c) = self.container() {
                    self.send(Cmd::Count {
                        container: c,
                        filter: self.state.filter.clone(),
                    });
                }
                true
            }
            "nosql.insert" => {
                self.editing = Some((
                    Document::new(serde_json::json!({}), "", None),
                    "{\n  \n}".to_string(),
                ));
                self.inserting = true;
                true
            }
            "nosql.refresh" => {
                self.send(Cmd::Databases);
                true
            }
            "nosql.reconnect" => {
                self.connect(cx.services);
                true
            }
            // The dashboard asks its clusters again the next time it is
            // drawn (elk.md §8).
            "nosql.health.refresh" if self.home => {
                self.health.refresh();
                true
            }
            _ => false,
        }
    }

    fn printable(&self) -> Option<Printable> {
        if let Some(tab) = &self.search {
            return tab.printable(&self.conn_name);
        }
        let sh = self.shared.lock();
        if sh.docs.is_empty() {
            return None;
        }
        let values: Vec<serde_json::Value> = sh.docs.iter().map(|d| d.json.clone()).collect();
        let columns = flatten::columns(&values);
        let rows: Vec<Vec<String>> = flatten::rows(&values, &columns)
            .into_iter()
            .map(|r| r.into_iter().map(|c| c.text).collect())
            .collect();
        Some(Printable {
            title: self
                .container()
                .map(|c| c.display())
                .unwrap_or_else(|| self.conn_name.clone()),
            subtitle: self.kind.map(|k| k.label().to_string()).unwrap_or_default(),
            html: hs_core::html::table(&columns, &rows),
        })
    }

    fn sidebar(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) -> bool {
        let s = cx.services;
        let theme = Theme::from_settings(&s.settings.read().appearance);
        if let Some(i) = form::sidebar_head(
            ui,
            &theme,
            &s.t("nosql-connections"),
            &[
                hs_ui::form::SideAction {
                    icon: ph::PLUS,
                    label: &s.t("nosql-add"),
                    tip: &s.t("nosql-new-profile"),
                },
                hs_ui::form::SideAction {
                    icon: ph::PLUS,
                    label: &s.t("nosql-add-elastic"),
                    tip: &s.t("nosql-new-elastic"),
                },
            ],
        ) {
            let kind = if i == 0 { "mongodb" } else { SEARCH_KIND };
            cx.actions.push(Action::RunCommand {
                id: format!("settings:connection:new:{kind}"),
            });
        }
        // One pass over the store, not one per kind, so the list is in the
        // store's own order - which is what a dragged row renumbers.
        // MongoDB's leaf and CouchDB's couch are their own; Qdrant has
        // no logo anywhere, so it keeps the database glyph.
        let profiles: Vec<(String, String, String, bool, hs_ui::icons::ConnIcon)> = {
            let conns = s.connections.read();
            conns
                .all()
                .iter()
                .filter(|c| KINDS.contains(&c.kind.as_str()))
                .map(|c| {
                    (
                        c.id.clone(),
                        c.name.clone(),
                        profile_place(c, true),
                        c.pinned,
                        hs_ui::icons::conn_icon(&c.kind, ""),
                    )
                })
                .collect()
        };
        if profiles.is_empty() {
            form::note(ui, &theme, ph::LIGHTBULB, &s.t("nosql-no-profiles"));
            return true;
        }
        egui::ScrollArea::vertical()
            .id_salt("nosql-connections")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let mut reorder = hs_ui::reorder::Reorder::new("nosql-profiles");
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
                        if row.response.tip(s.t("nosql-open-profile")).clicked() {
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
                    if let Err(e) = s.connections.write().reorder(KINDS, from, to) {
                        cx.toast(hs_core::tool::ToastLevel::Error, e.to_string());
                    }
                    ui.ctx().request_repaint();
                }
                if let Some((id, selected)) = open_profile
                    && !selected
                {
                    // The shell decides which tab this lands in: the one
                    // already bound to the profile, this one if it holds no
                    // connection, or a new one.
                    cx.open("nosql", Some(OpenRequest::Connection { id }));
                }
            });
        true
    }

    fn speakable(&self) -> Vec<hs_core::tool::Speakable> {
        self.assistant
            .last_answer()
            .map(|a| vec![hs_core::tool::Speakable::new("Assistant's last answer", a)])
            .unwrap_or_default()
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        // The toolbar is drawn before the pane, and offers verbs.
        self.follow_environment(cx.services);
        let s = cx.services;
        let theme = hs_ui::theme::Theme::from_settings(&s.settings.read().appearance);
        if let Some(tab) = &mut self.search {
            // The Search tab's own strip - its column's toggle first, as
            // every browse column's is - and the same assistant, hard
            // right. It writes nothing, so it has no Protected lock.
            tab.toolbar(ui, &theme, s, &mut self.state.search, &mut self.show_tree);
            hs_ui::toolbar::hard_right(ui, |ui| {
                if hs_ui::toolbar::btn(ui, &theme, ph::SPARKLE, &s.t("ai-assistant"))
                    .tip(s.t("ai-shared-button-tip"))
                    .clicked()
                {
                    self.assistant.toggle("NoSQL");
                }
            });
            self.open_search_url(cx);
            return;
        }
        // A Search tab not connected yet has none of a store's verbs, only
        // the assistant, hard right as always.
        if self.is_search {
            hs_ui::toolbar::hard_right(ui, |ui| {
                if hs_ui::toolbar::btn(ui, &theme, ph::SPARKLE, &s.t("ai-assistant"))
                    .tip(s.t("ai-shared-button-tip"))
                    .clicked()
                {
                    self.assistant.toggle("NoSQL");
                }
            });
            return;
        }
        // Show/hide toggles come first (CR-0073): the database column.
        hs_ui::toolbar::toggle(
            ui,
            &theme,
            &mut self.show_tree,
            ph::SIDEBAR_SIMPLE,
            &s.t(tree_words(self.kind).column),
        )
        .tip(s.t(tree_words(self.kind).column_tip));
        ui.separator();
        let cql = self.kind == Some(StoreKind::Cassandra);
        for (tab, icon, key) in [
            (Tab::Find, ph::MAGNIFYING_GLASS, "nosql-tab-find"),
            (Tab::Aggregate, ph::FUNNEL, "nosql-tab-aggregate"),
            (Tab::Indexes, ph::LIST_BULLETS, "nosql-tab-indexes"),
            (Tab::Schema, ph::BLUEPRINT, "nosql-tab-schema"),
            (Tab::Views, ph::EYE, "nosql-tab-views"),
            (
                Tab::Replication,
                ph::ARROWS_LEFT_RIGHT,
                "nosql-tab-replication",
            ),
            (Tab::Console, ph::TERMINAL_WINDOW, "nosql-tab-cql"),
        ] {
            // The console is Cassandra's alone, views and replication
            // CouchDB's.
            if tab == Tab::Console && !cql
                || matches!(tab, Tab::Views | Tab::Replication)
                    && self.kind != Some(StoreKind::Couch)
            {
                continue;
            }
            if hs_ui::toolbar::tab(ui, &theme, self.state.tab == tab, icon, &s.t(key)).clicked() {
                self.state.tab = tab;
                if tab == Tab::Indexes {
                    self.read_indexes();
                }
            }
        }
        if self.can_unlock() {
            ui.separator();
            let label = format!(
                "{} {}",
                ph::LOCK,
                s.i18n.t_args("nosql-protected", &[("env", &self.env_name)])
            );
            if ui.button(label).tip(s.t("nosql-unlock-hint")).clicked() {
                self.ask_allow_writes();
            }
        }
        self.allow_writes_question(ui.ctx(), s, &theme);
        hs_ui::toolbar::hard_right(ui, |ui| {
            // The assistant is the same control in every tool, so it sits in
            // the same place: hard right of the toolbar.
            if hs_ui::toolbar::btn(ui, &theme, ph::SPARKLE, &s.t("ai-assistant"))
                .tip(s.t("ai-shared-button-tip"))
                .clicked()
            {
                self.assistant.toggle("NoSQL");
            }
        });
    }

    fn ui(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        self.follow_environment(cx.services);
        // The assistant takes its column first, so the tool lays out in
        // what is left rather than into whatever happens to be spare.
        let (mut content, assistant_rect) =
            hs_ui::ai_assistant::split_for_assistant(ui, self.assistant.open);
        self.body(&mut content, cx);
        self.assistant_column(ui, assistant_rect, cx);
    }
}

impl NoSqlTool {
    /// The home tab: what this activity has open, with the last picture of
    /// each pane. Owner's requirement, 2026-10-17.
    fn dashboard(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        let s = cx.services;
        let theme = Theme::from_settings(&s.settings.read().appearance);
        let tabs = s.open_tabs.of("nosql");
        // The Elasticsearch cards' health: asked on the first frame of a
        // showing, after Refresh and after an unlock, on the runtime
        // (elk.md §8).
        let has_clusters = self.health_cards(s, &theme).is_some();
        if has_clusters && self.health.showing(ui.ctx().cumulative_frame_nr()) {
            let ids = self.cluster_ids.clone().unwrap_or_default();
            self.ask_health(s, &ids);
        }
        let clusters = self.health_cards(s, &theme).is_some();
        let saved: Vec<hs_ui::dashboard::Entry> = {
            let conns = s.connections.read();
            conns
                .all()
                .iter()
                .filter(|c| KINDS.contains(&c.kind.as_str()))
                .map(|c| hs_ui::dashboard::Entry {
                    id: c.id.clone(),
                    name: c.name.clone(),
                    detail: profile_place(c, false),
                    icon: hs_ui::icons::profile_conn_icon(c).glyph.to_string(),
                    image: hs_ui::icons::profile_conn_icon(c).uri(),
                    tint: hs_ui::icons::profile_conn_icon(c).fixed_colour(&theme),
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
            title: &s.t("tool-nosql"),
            subtitle: &s.t("nosql-dashboard-sub"),
            saved: &s.t("dash-saved-connections"),
            empty: &s.t("dash-no-connections"),
            start_here: Some(&s.t("dash-start-here")),
            salt: "nosql-dashboard",
            tabs: &tabs,
            labels: &labels,
            extra: None,
            entry_menu: None,
        };
        let mut buttons = vec![
            format!("{} {}", hs_ui::icons::ph::PLUS, s.t("nosql-add")),
            format!("{} {}", hs_ui::icons::ph::PLUS, s.t("nosql-add-elastic")),
        ];
        if clusters {
            buttons.push(format!(
                "{} {}",
                hs_ui::icons::ph::ARROWS_CLOCKWISE,
                s.t("nosql-health-refresh")
            ));
        }
        let material = s.settings.read().appearance.material_icons("nosql");
        let pick = hs_ui::dashboard::saved_dashboard_with_status(
            ui,
            &theme,
            &page,
            &[
                hs_ui::dashboard::Stat {
                    icon: hs_ui::icons::ph::PLUGS_CONNECTED,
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
            &buttons,
            &saved,
            if clusters {
                self.cards.as_ref().map(|(_, cards)| cards)
            } else {
                None
            },
        );
        match pick {
            // Refresh Health, third when there is a cluster to ask.
            Some(hs_ui::dashboard::Pick::Action(2)) => {
                self.health.refresh();
                ui.ctx().request_repaint();
            }
            Some(hs_ui::dashboard::Pick::Action(i)) => {
                let kind = if i == 0 { "mongodb" } else { SEARCH_KIND };
                cx.actions.push(hs_core::tool::Action::RunCommand {
                    id: format!("settings:connection:new:{kind}"),
                });
            }
            Some(hs_ui::dashboard::Pick::Open(id)) => {
                cx.open("nosql", Some(OpenRequest::Connection { id }));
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
        // The activity's home tab lists what is open rather than being
        // one of them.
        self.home = cx.is_home;
        if cx.is_home {
            self.dashboard(ui, cx);
            return;
        }
        let s = cx.services;
        let theme = Theme::from_settings(&s.settings.read().appearance);
        let messages: Vec<(bool, String)> = {
            let mut sh = self.shared.lock();
            std::mem::take(&mut sh.messages)
        };
        for (ok, text) in messages {
            cx.toast(
                if ok {
                    ToastLevel::Success
                } else {
                    ToastLevel::Error
                },
                text,
            );
        }
        if self.state.conn_id.is_none() {
            form::note(ui, &theme, ph::PLUGS_CONNECTED, &s.t("nosql-pick-hint"));
            return;
        }
        if let Some(e) = self.conn_error.clone() {
            form::note(ui, &theme, ph::WARNING, &e);
            if ui
                .button(format!("{} {}", ph::ARROW_CLOCKWISE, s.t("nosql-retry")))
                .clicked()
            {
                self.connect(s);
            }
            return;
        }
        if let Some(tab) = &mut self.search {
            tab.ui(ui, &theme, s, &mut self.state.search, self.show_tree);
            self.open_search_url(cx);
            return;
        }
        let status = self.shared.lock().status.clone();
        match status {
            Some(Status::Connecting) | None => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(s.t("nosql-connecting"));
                });
                return;
            }
            Some(Status::Failed(e)) => {
                form::note(ui, &theme, ph::WARNING, &hs_core::fmt::sentence(&e));
                ui.add_space(form::ROW_GAP);
                // Try Again and, for a Cassandra node advertised at an
                // address this machine does not reach, Add a Translation
                // (the connection's form with a row from it to the first
                // contact point, FEAT-0175): one row of standard buttons,
                // wrapping when narrow.
                let translate: Vec<String> = match (&self.state.conn_id, self.kind) {
                    (Some(_), Some(StoreKind::Cassandra)) => {
                        crate::cassandra::advertised_addresses(&e)
                    }
                    _ => Vec::new(),
                };
                let mut retry = false;
                let mut add: Option<String> = None;
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = form::BUTTON_GAP;
                    if form::button(ui, &theme, ph::ARROW_CLOCKWISE, &s.t("nosql-retry")).clicked()
                    {
                        retry = true;
                    }
                    for addr in &translate {
                        if form::button(
                            ui,
                            &theme,
                            ph::ARROWS_LEFT_RIGHT,
                            &s.i18n
                                .t_args("conn-cql-translation-add-for", &[("address", addr)]),
                        )
                        .clicked()
                        {
                            add = Some(addr.clone());
                        }
                    }
                });
                if retry {
                    self.connect(s);
                }
                if let (Some(addr), Some(id)) = (add, self.state.conn_id.clone()) {
                    cx.actions.push(Action::RunCommand {
                        id: translate_command(&id, &addr),
                    });
                }
                return;
            }
            Some(Status::Ready { .. }) => {}
        }
        self.write_picked(cx);
        self.take_imported();
        if std::mem::take(&mut self.wants_import) {
            self.ask_import(cx);
        }
        self.dialogs(ui, cx);
        // The database column is a resizable panel that hides from the
        // toolbar's first item (owner, 2026-11-07).
        let tree = egui::Panel::left(ui.id().with("nosql-db-column"))
            .resizable(true)
            .default_size(TREE_WIDTH)
            .size_range(170.0..=480.0);
        if self.show_tree {
            tree.show(ui, |ui| {
                self.container_tree(ui, &theme, s);
            });
        }
        ui.vertical(|ui| {
            // Which container the right column is showing, over the
            // column rather than in the toolbar: the toolbar belongs
            // to the whole tab, this belongs to this pane (owner's
            // requirement, 2026-10-27).
            if let Some((text, kind, glyph)) = self.breadcrumb() {
                // Material icons on: the collection picture its tree
                // row wears, in place of the glyph.
                let material = s.settings.read().appearance.material_icons("nosql");
                ui.horizontal(
                    |ui| match hs_ui::fileicons::item_icon(material, kind, glyph) {
                        hs_ui::tree::TreeIcon::Image(src) => {
                            ui.add(
                                egui::Image::new(src).fit_to_exact_size(egui::Vec2::splat(12.0)),
                            );
                            ui.label(egui::RichText::new(&text).small().color(theme.text_muted));
                        }
                        hs_ui::tree::TreeIcon::Glyph(g) => {
                            ui.label(
                                egui::RichText::new(format!("{g} {text}"))
                                    .small()
                                    .color(theme.text_muted),
                            );
                        }
                    },
                );
                ui.add_space(2.0);
                ui.separator();
                ui.add_space(2.0);
            }
            match self.state.tab {
                Tab::Find => self.find_tab(ui, &theme, cx),
                Tab::Aggregate => self.aggregate_tab(ui, &theme, cx),
                Tab::Indexes => self.indexes_tab(ui, &theme, s),
                Tab::Schema => self.schema_tab(ui, &theme, cx),
                Tab::Views if self.kind == Some(StoreKind::Couch) => self.views_tab(ui, &theme, s),
                Tab::Console if self.kind == Some(StoreKind::Cassandra) => {
                    self.console_tab(ui, &theme, cx)
                }
                Tab::Replication if self.kind == Some(StoreKind::Couch) => {
                    self.replication_tab(ui, &theme, s)
                }
                Tab::Views | Tab::Replication | Tab::Console => self.find_tab(ui, &theme, cx),
            }
        });
    }

    /// What the line over the right column names: the open container -
    /// or, on the CQL console, which is not bound to a table, the keyspace
    /// the session uses (nothing when it uses none). With its item kind
    /// and glyph.
    fn breadcrumb(&self) -> Option<(String, &'static str, &'static str)> {
        // Replications are the server's, not the open database's.
        if self.state.tab == Tab::Replication && self.kind == Some(StoreKind::Couch) {
            return None;
        }
        if self.state.tab == Tab::Console && self.kind == Some(StoreKind::Cassandra) {
            return (!self.cql_keyspace.is_empty())
                .then(|| (self.cql_keyspace.clone(), "database", ph::DATABASE));
        }
        self.container()
            .map(|c| (c.display(), "collection", ph::TABLE))
    }

    /// The CQL console's sub-tab: the pane draws, the tab acts on what it
    /// asks for.
    fn console_tab(&mut self, ui: &mut egui::Ui, theme: &Theme, cx: &mut ToolContext) {
        let s = cx.services;
        let console = self
            .console
            .get_or_insert_with(|| crate::cql_ui::CqlConsole::new(s));
        let requests = console.ui(
            ui,
            theme,
            s,
            &self.shared,
            &self.cql_keyspace,
            (self.console_page_no, self.console_pages.len() > 1),
        );
        for r in requests {
            match r {
                crate::cql_ui::Request::Run(statement) => self.console_run(cx, statement),
                crate::cql_ui::Request::Next => {
                    let next = self
                        .shared
                        .lock()
                        .console
                        .summary
                        .as_ref()
                        .and_then(|s| s.next_page.clone());
                    if let Some(next) = next {
                        self.console_pages.push(Some(next));
                        if self.console_pages.len() > MAX_WALKED {
                            self.console_pages.remove(0);
                        }
                        self.console_page_no += 1;
                        self.console_page();
                    }
                }
                crate::cql_ui::Request::Previous => {
                    if self.console_pages.len() > 1 {
                        self.console_pages.pop();
                        self.console_page_no = self.console_page_no.saturating_sub(1).max(1);
                        self.console_page();
                    }
                }
                crate::cql_ui::Request::Cancel => {
                    if let Some(c) = &self.cancel {
                        c.cancel();
                    }
                }
                crate::cql_ui::Request::Catalog => {
                    self.send(Cmd::Catalog);
                }
            }
        }
    }

    /// Read a page of the console's walk (only a read pages).
    fn console_page(&mut self) {
        self.send(Cmd::Console {
            statement: self.console_walk.clone(),
            limit: self.page_limit(),
            page: self.console_pages.last().cloned().flatten(),
            read: true,
        });
    }

    /// Run a console statement after its class says what may happen
    /// (nosql.md, *Cassandra*: the CQL console): a read runs at once; a
    /// write is asked first; a schema change, a permission and anything
    /// unknown are asked with the object's name typed; on a protected
    /// environment every non-read is refused until Allow Writes, and
    /// `TRUNCATE` and `DROP` are refused whatever the toggle says.
    fn console_run(&mut self, cx: &mut ToolContext, statement: String) {
        use crate::cassandra::console::{Class, classify, one_statement};
        let s = cx.services;
        if let Err(e) = one_statement(&statement) {
            cx.toast(ToastLevel::Warning, hs_core::fmt::sentence(&e));
            return;
        }
        let c = classify(&statement);
        match console_decision(
            c.class,
            self.read_only_profile,
            self.protected,
            self.writes_unlocked,
        ) {
            Decision::Run => {
                self.console_walk = statement.clone();
                self.console_pages = vec![None];
                self.console_page_no = 1;
                self.console_page();
            }
            Decision::Refuse(key) => {
                let why = s.i18n.t_args(key, &[("env", &self.env_name)]);
                self.audit(s).statement_refused(
                    &statement,
                    true,
                    c.target.as_deref().unwrap_or_default(),
                    &why,
                );
                cx.toast(ToastLevel::Error, why);
            }
            Decision::Ask => {
                let need = match c.class {
                    Class::Write => None,
                    _ => Some(c.target.clone().unwrap_or_else(|| c.keyword.clone())),
                };
                self.popup = Some(Popup::ConsoleAsk {
                    statement,
                    class: c.class,
                    need,
                    typed: String::new(),
                });
            }
        }
    }

    /// Everything the assistant is told about this tab, and the column it
    /// is drawn in: the store, the open container and the query on screen.
    fn assistant_column(
        &mut self,
        outer: &mut egui::Ui,
        panel: Option<egui::Rect>,
        cx: &mut ToolContext,
    ) {
        if !self.assistant.open {
            return;
        }
        let s = cx.services;
        let theme = Theme::from_settings(&s.settings.read().appearance);
        if self.search.is_some() {
            self.search_assistant(outer, panel, s, &theme);
            return;
        }
        let (status, summary) = {
            let sh = self.shared.lock();
            (sh.status.clone(), sh.summary.clone())
        };
        let store = match &status {
            Some(Status::Ready { kind, version }) => format!("{} {version}", kind.label()),
            _ => "(unknown)".into(),
        };
        let query = match self.state.tab {
            Tab::Aggregate => format!("Pipeline:\n{}", self.state.pipeline),
            _ => format!(
                "Filter: {}\nProjection: {}\nSort: {}\nLimit: {}  Skip: {}",
                self.state.filter,
                self.state.projection,
                self.state.sort,
                self.state.limit,
                self.state.skip
            ),
        };
        let context = format!(
            "Connection: {}\nStore: {store}\nDatabase: {}\nContainer: {}\n\n{query}\n\nLast result: {}",
            self.conn_name,
            self.state.database.as_deref().unwrap_or("(none)"),
            self.state.container.as_deref().unwrap_or("(none)"),
            summary
                .map(|f| format!("{} documents in {} ms", f.returned, f.elapsed.as_millis()))
                .unwrap_or_else(|| "(nothing run yet)".into()),
        );
        self.assistant.set_context("NoSQL query", context);
        if self.assistant.quick_actions.is_empty() {
            self.assistant.quick_actions =
                hs_ui::ai_assistant::QuickAction::for_activity(s, "nosql");
        }
        let Some(panel) = panel else {
            // Too narrow to split: the toggle stays on and the column
            // returns when there is room for it.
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
                // Review only (ADR-019): a filter or pipeline it wrote lands
                // in the field, and the user presses Run.
                self.assistant.can_insert = true;
                let out = self.assistant.ui(ui, s, &theme, "NoSQL");
                if let Some(block) = out.use_block {
                    match self.state.tab {
                        Tab::Aggregate => self.state.pipeline = block.trim().to_string(),
                        _ => self.state.filter = block.trim().to_string(),
                    }
                }
            });
    }

    /// The assistant beside the Search tab: told the index, the mapping's
    /// field names and the body on screen - never a hit - and a body it
    /// writes lands in the editor for the user to run (ADR-019).
    fn search_assistant(
        &mut self,
        outer: &mut egui::Ui,
        panel: Option<egui::Rect>,
        s: &Services,
        theme: &Theme,
    ) {
        let Some(tab) = &mut self.search else {
            return;
        };
        self.assistant.set_context(
            s.t("nosql-search-ai-label"),
            tab.assistant_context(&self.conn_name, &self.state.search),
        );
        if self.assistant.quick_actions.is_empty() {
            self.assistant.quick_actions =
                hs_ui::ai_assistant::QuickAction::for_activity(s, "nosql");
        }
        let Some(panel) = panel else {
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
                let out = self.assistant.ui(ui, s, theme, "NoSQL");
                if let Some(block) = out.use_block {
                    tab.set_body(block.trim(), &mut self.state.search);
                }
            });
    }

    /// Databases, and the containers inside the open ones.
    fn container_tree(&mut self, ui: &mut egui::Ui, theme: &Theme, s: &Services) {
        // Read once for the whole tree rather than per row (FEAT-0084).
        let material = s.settings.read().appearance.material_icons("nosql");
        let (databases, containers) = {
            let sh = self.shared.lock();
            (sh.databases.clone(), sh.containers.clone())
        };
        let words = tree_words(self.kind);
        ui.label(
            egui::RichText::new(s.t(words.heading))
                .small()
                .color(theme.text_muted),
        );
        // The label and the icon together, on their own row: this column
        // is 230 px wide and the caption beside the button left no room
        // for the words (owner's requirement, 2026-10-27).
        if ui
            .button(format!("{} {}", ph::ARROWS_CLOCKWISE, s.t(words.reload)))
            .on_hover_text(s.t(words.reload_tip))
            .clicked()
        {
            self.send(Cmd::Databases);
        }
        ui.add_space(4.0);
        let dbs = match &databases {
            Load::Ready(d) => d.clone(),
            Load::Failed(e) => {
                form::note(ui, theme, ph::WARNING, e);
                return;
            }
            _ => {
                ui.spinner();
                return;
            }
        };
        let mut open_db: Option<String> = None;
        let mut pick: Option<(String, String)> = None;
        let mut pick_view: Option<(ViewRef, bool)> = None;
        let cql_kind = self.kind == Some(StoreKind::Cassandra);
        egui::ScrollArea::vertical()
            .id_salt("nosql-tree")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for db in &dbs {
                    let expanded = self.open_dbs.contains(db);
                    let icon = if expanded {
                        ph::CARET_DOWN
                    } else {
                        ph::CARET_RIGHT
                    };
                    // The caret is the expand state and stays either way;
                    // the database picture sits between it and the name
                    // (FEAT-0084).
                    let clicked = ui
                        .horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            let mut r = hs_ui::form::add_selectable(
                                ui,
                                egui::Button::selectable(
                                    self.state.database.as_deref() == Some(db.as_str()),
                                    // Cassandra's own keyspaces come last,
                                    // muted (nosql.md, *Cassandra*).
                                    if cql_kind && crate::cassandra::is_system_keyspace(db) {
                                        egui::RichText::new(format!("{icon} {db}"))
                                            .color(theme.text_muted)
                                    } else {
                                        egui::RichText::new(format!("{icon} {db}"))
                                    },
                                ),
                            );
                            if let Some(src) = material
                                .then(|| hs_ui::fileicons::for_kind("database"))
                                .flatten()
                            {
                                r |= ui.add(
                                    egui::Image::new(src)
                                        .fit_to_exact_size(egui::vec2(15.0, 15.0))
                                        .sense(egui::Sense::click()),
                                );
                            }
                            r.clicked()
                        })
                        .inner;
                    if clicked {
                        open_db = Some(db.clone());
                    }
                    if !expanded {
                        continue;
                    }
                    match containers.get(db) {
                        Some(Load::Ready(list)) => {
                            // A view on screen is the selected row, not the
                            // documents it is of.
                            let on_view = self.state.tab == Tab::Views
                                && self.views.picked.as_ref().is_some_and(|v| v.db == *db);
                            for c in list {
                                let selected = !on_view
                                    && self.state.database.as_deref() == Some(db.as_str())
                                    && self.state.container.as_deref() == Some(c.name.as_str());
                                // The row is the name button's height before
                                // it opens, so the picture shares its middle
                                // line (owner, 2026-11-07).
                                let row_h = ui.text_style_height(&egui::TextStyle::Body)
                                    + 2.0 * ui.spacing().button_padding.y;
                                let saved_h = ui.spacing().interact_size.y;
                                ui.spacing_mut().interact_size.y = row_h;
                                ui.horizontal(|ui| {
                                    ui.add_space(14.0);
                                    ui.spacing_mut().item_spacing.x = 4.0;
                                    let picture = material
                                        .then(|| hs_ui::fileicons::for_kind("collection"))
                                        .flatten();
                                    // A view wears its own glyph.
                                    let glyph = if c.kind == crate::store::ContainerKind::View {
                                        ph::EYE
                                    } else {
                                        ph::TABLE
                                    };
                                    let label = match (&picture, c.count) {
                                        (Some(_), Some(n)) => format!("{} ({n})", c.name),
                                        (Some(_), None) => c.name.clone(),
                                        (None, Some(n)) => {
                                            format!("{glyph} {} ({n})", c.name)
                                        }
                                        (None, None) => format!("{glyph} {}", c.name),
                                    };
                                    let mut r = None;
                                    if let Some(src) = picture {
                                        r = Some(
                                            ui.add(
                                                egui::Image::new(src)
                                                    .fit_to_exact_size(egui::vec2(15.0, 15.0))
                                                    .sense(egui::Sense::click()),
                                            ),
                                        );
                                    }
                                    let mut lr = hs_ui::form::add_selectable(
                                        ui,
                                        egui::Button::selectable(selected, label),
                                    );
                                    // A table's key, on hover (nosql.md,
                                    // *Cassandra*: the tree).
                                    if let Some(k) = &c.keys {
                                        lr = lr.on_hover_text(key_tip(s, k));
                                    }
                                    let hit = match r {
                                        Some(ir) => (lr | ir).clicked(),
                                        None => lr.clicked(),
                                    };
                                    if hit {
                                        pick = Some((db.clone(), c.name.clone()));
                                    }
                                });
                                ui.spacing_mut().interact_size.y = saved_h;
                            }
                            if list.is_empty() {
                                tree_note(ui, theme, &s.t("nosql-no-containers"));
                            }
                            for (view, has_reduce) in self.known_views(db) {
                                let on = self.state.tab == Tab::Views
                                    && self.views.picked.as_ref() == Some(&view);
                                if view_row(ui, material, on, &view) {
                                    pick_view = Some((view, has_reduce));
                                }
                            }
                        }
                        Some(Load::Failed(e)) => tree_note(ui, theme, &load_error(s, e)),
                        _ => {
                            ui.horizontal(|ui| {
                                ui.add_space(14.0);
                                ui.spinner();
                            });
                        }
                    }
                }
            });
        if let Some(db) = open_db {
            if self.open_dbs.contains(&db) {
                self.open_dbs.remove(&db);
            } else {
                self.open_dbs.insert(db.clone());
                if !containers.contains_key(&db) {
                    self.read_designs(&db);
                    self.send(Cmd::Containers { database: db });
                }
            }
        }
        if let Some((db, name)) = pick {
            self.pick_container(db, name);
            // The documents were asked for, not the view beside them.
            if self.state.tab == Tab::Views {
                self.state.tab = Tab::Find;
            }
            self.run_find();
        }
        if let Some((view, has_reduce)) = pick_view {
            self.pick_view(view, has_reduce);
        }
    }

    /// Filter, projection, sort, paging and Run.
    fn find_tab(&mut self, ui: &mut egui::Ui, theme: &Theme, cx: &mut ToolContext) {
        let s = cx.services;
        if self.container().is_none() {
            form::note(ui, theme, ph::TABLE, &s.t(tree_words(self.kind).pick));
            return;
        }
        let label = self
            .kind
            .map(|k| k.query_label())
            .unwrap_or("filter")
            .to_string();
        // Each store's filter box takes its own language, so the
        // example follows the store rather than showing Mongo's to
        // everyone.
        let example = self
            .kind
            .map(|k| k.filter_example())
            .unwrap_or(r#"{"status": "failed"}"#);
        let extras = self.kind.is_none_or(|k| k.has_projection_and_sort());
        ui.add_space(form::PANE_GAP);
        egui::Grid::new("nosql-query")
            .num_columns(2)
            .spacing([8.0, 4.0])
            .show(ui, |ui| {
                ui.label(label);
                ui.add(
                    hs_ui::form::line_edit(&mut self.state.filter)
                        .hint_text(example)
                        .desired_width(f32::INFINITY)
                        .font(egui::TextStyle::Monospace),
                );
                ui.end_row();
                // Qdrant has neither: its scroll returns whole points
                // in id order, and a box the store ignores is an
                // invitation to type something that does nothing.
                if extras {
                    ui.label(s.t("nosql-projection"));
                    ui.add(
                        hs_ui::form::line_edit(&mut self.state.projection)
                            .hint_text(r#"{"total": 1}"#)
                            .desired_width(f32::INFINITY)
                            .font(egui::TextStyle::Monospace),
                    );
                    ui.end_row();
                    ui.label(s.t("nosql-sort"));
                    ui.add(
                        hs_ui::form::line_edit(&mut self.state.sort)
                            .hint_text(r#"{"createdAt": -1}"#)
                            .desired_width(f32::INFINITY)
                            .font(egui::TextStyle::Monospace),
                    );
                    ui.end_row();
                }
            });
        ui.add_space(form::PANE_GAP);
        ui.horizontal_wrapped(|ui| {
            if form::primary_button(ui, theme, &format!("{} {}", ph::PLAY, s.t("nosql-run")))
                .clicked()
            {
                self.run_find();
            }
            let cql = self.kind == Some(StoreKind::Cassandra);
            let explains = self.kind.is_none_or(StoreKind::has_explain);
            let explain = ui.add_enabled(explains, |ui: &mut egui::Ui| {
                hs_ui::toolbar::btn(ui, theme, ph::GRAPH, &s.t("nosql-explain"))
            });
            let explain = if explains {
                let keys = s
                    .shortcuts
                    .read()
                    .get_in("nosql", "nosql.explain")
                    .map(|k| k.display())
                    .unwrap_or_default();
                explain.tip(s.i18n.t_args("nosql-explain-tip", &[("key", &keys)]))
            } else {
                explain.tip_disabled(s.t("nosql-no-explain"))
            };
            if explain.clicked() {
                self.explain();
            }
            let count_btn = hs_ui::toolbar::btn(ui, theme, ph::HASH, &s.t("nosql-count"));
            // COUNT(*) reads the whole table (nosql.md, *Cassandra*).
            let count_btn = if cql {
                count_btn.tip(s.t("nosql-cql-count-tip"))
            } else if self.kind == Some(StoreKind::Dynamo) {
                count_btn.tip(s.t("nosql-dynamo-count-tip"))
            } else {
                count_btn
            };
            if count_btn.clicked()
                && let Some(c) = self.container()
            {
                self.send(Cmd::Count {
                    container: c,
                    filter: self.state.filter.clone(),
                });
            }
            hs_ui::toolbar::label(ui, s.t("nosql-limit"));
            let mut limit = if self.state.limit > 0 {
                self.state.limit
            } else {
                DEFAULT_LIMIT
            };
            if ui
                .add(hs_ui::scroll::Wheel(
                    egui::DragValue::new(&mut limit).range(1..=1000),
                ))
                .changed()
            {
                self.state.limit = limit;
            }
            // A store that pages by state has no skip: Previous walks
            // back over the pages read, Next follows the page state.
            let by_state = self.pages_by_state();
            let (can_back, can_next) = if by_state {
                let next = self
                    .shared
                    .lock()
                    .summary
                    .as_ref()
                    .is_some_and(|s| s.next_page.is_some());
                (self.pages.len() > 1, next)
            } else {
                (true, true)
            };
            if ui
                .add_enabled(can_back, |ui: &mut egui::Ui| {
                    hs_ui::toolbar::btn(ui, theme, ph::CARET_LEFT, &s.t("nosql-previous-page"))
                        .tip(s.t("nosql-previous"))
                })
                .clicked()
            {
                self.previous_page();
            }
            if by_state {
                hs_ui::toolbar::label(
                    ui,
                    s.i18n
                        .t_args("nosql-page-number", &[("n", &self.page_no.to_string())]),
                );
            } else {
                hs_ui::toolbar::label(ui, format!("{}", self.state.skip));
            }
            if ui
                .add_enabled(can_next, |ui: &mut egui::Ui| {
                    hs_ui::toolbar::btn(ui, theme, ph::CARET_RIGHT, &s.t("nosql-next-page"))
                        .tip(s.t("nosql-next"))
                })
                .clicked()
            {
                self.next_page();
            }
            let new_label = if cql {
                s.t("nosql-cql-new-row")
            } else if self.kind == Some(StoreKind::Dynamo) {
                s.t("nosql-dynamo-new-item")
            } else {
                s.t("nosql-new-document")
            };
            if hs_ui::toolbar::btn(ui, theme, ph::FILE_PLUS, &new_label).clicked() {
                self.editing = Some((
                    Document::new(serde_json::json!({}), "", None),
                    "{\n  \n}".to_string(),
                ));
                self.inserting = true;
            }
            if hs_ui::toolbar::btn(ui, theme, ph::EXPORT, &s.t("nosql-export"))
                .tip(s.t("nosql-export-tip"))
                .clicked()
            {
                self.ask_export();
            }
            let takes = self.kind.is_none_or(StoreKind::has_import);
            let import = ui.add_enabled(takes, |ui: &mut egui::Ui| {
                hs_ui::toolbar::btn(ui, theme, ph::DOWNLOAD_SIMPLE, &s.t("nosql-import"))
            });
            let import = if takes {
                import.tip(s.t("nosql-import-tip"))
            } else {
                import.tip_disabled(s.t("nosql-no-import"))
            };
            if import.clicked() {
                self.wants_import = true;
            }
            let copy = ui.add_enabled(takes, |ui: &mut egui::Ui| {
                hs_ui::toolbar::btn(ui, theme, ph::COPY, &s.t("nosql-copy"))
            });
            let copy = if takes {
                copy.tip(s.t("nosql-copy-tip"))
            } else {
                copy.tip_disabled(s.t("nosql-no-copy"))
            };
            if copy.clicked() {
                self.ask_copy();
            }
            // Not offered for Cassandra, and drawn disabled with the reason
            // (nosql.md, *Cassandra*).
            let bulk = self.kind.is_none_or(StoreKind::has_delete_matching);
            let delete_matching = ui.add_enabled(bulk, |ui: &mut egui::Ui| {
                hs_ui::toolbar::btn(ui, theme, ph::TRASH, &s.t("nosql-delete-matching"))
            });
            let delete_matching = if bulk {
                delete_matching
            } else {
                delete_matching.tip_disabled(s.t(if self.kind == Some(StoreKind::Dynamo) {
                    "nosql-dynamo-no-delete-matching"
                } else {
                    "nosql-cql-no-delete-matching"
                }))
            };
            if delete_matching.clicked() {
                self.popup = Some(Popup::DeleteMany {
                    filter: self.state.filter.clone(),
                    typed: String::new(),
                });
                if let Some(c) = self.container() {
                    self.send(Cmd::DeleteMany {
                        container: c,
                        filter: self.state.filter.clone(),
                        dry_run: true,
                    });
                }
            }
        });
        ui.add_space(form::PANE_GAP);
        self.results(ui, theme, cx);
    }

    /// The documents a run returned, and the editor under them.
    fn results(&mut self, ui: &mut egui::Ui, theme: &Theme, cx: &mut ToolContext) {
        let s = cx.services;
        let (docs, summary, finding, counting, count, run_id, find_error) = {
            let sh = self.shared.lock();
            (
                sh.docs.clone(),
                sh.summary.clone(),
                sh.finding,
                sh.counting,
                sh.count,
                sh.run_id,
                sh.find_error.clone(),
            )
        };
        let explain = self.shared.lock().explain.clone();
        let explaining = matches!(explain, Load::Loading);
        // A plan is of Find's query; Aggregate shares only the documents.
        let has_plan = self.state.tab == Tab::Find && !matches!(explain, Load::Idle);
        let planning = has_plan && self.show_plan;
        // Cassandra speaks of rows; the other stores of documents.
        let cql = self.kind == Some(StoreKind::Cassandra);
        let dynamo = self.kind == Some(StoreKind::Dynamo);
        if run_id != self.seen_run {
            self.seen_run = run_id;
            self.table = TableState::default();
        }
        // The open document sits in a resizable column on the right, so
        // the results keep the pane's full height (owner, 2026-11-07).
        if self.editing.is_some() && !planning {
            egui::Panel::right(ui.id().with("nosql-doc-column"))
                .resizable(true)
                .default_size(420.0)
                .size_range(280.0..=900.0)
                .show(ui, |ui| self.editor_pane(ui, theme, cx));
        }
        hs_ui::toolbar::sub_strip(ui, |ui| {
            for (view, icon, key) in [
                (View::Table, ph::TABLE, "nosql-view-table"),
                (View::Tree, ph::TREE_STRUCTURE, "nosql-view-tree"),
                (View::Json, ph::BRACKETS_CURLY, "nosql-view-json"),
            ] {
                let on = self.state.view == view && !planning;
                if hs_ui::toolbar::tab(ui, theme, on, icon, &s.t(key)).clicked() {
                    self.state.view = view;
                    self.show_plan = false;
                }
            }
            if has_plan
                && hs_ui::toolbar::tab(ui, theme, planning, ph::GRAPH, &s.t("nosql-view-plan"))
                    .clicked()
            {
                self.show_plan = true;
            }
            if finding || counting || explaining {
                ui.spinner();
                if hs_ui::toolbar::btn(ui, theme, ph::X, &s.t("cancel"))
                    .tip(s.t("nosql-cancel-tip"))
                    .clicked()
                    && let Some(c) = &self.cancel
                {
                    c.cancel();
                }
            }
            if let Some(sum) = summary.as_ref().filter(|_| !planning) {
                let text = s.i18n.t_args(
                    if cql {
                        "nosql-cql-summary"
                    } else if dynamo {
                        "nosql-dynamo-summary"
                    } else {
                        "nosql-summary"
                    },
                    &[
                        ("n", &sum.returned.to_string()),
                        ("ms", &sum.elapsed.as_millis().to_string()),
                    ],
                );
                // The result strip is a header, so its words are body
                // size rather than small print (owner's report, CR-0028).
                ui.label(egui::RichText::new(text).color(theme.text_muted));
                if let Some(how) = &sum.how {
                    let key = match (how.scan, &how.index) {
                        (true, _) => "nosql-dynamo-scan",
                        (false, Some(_)) => "nosql-dynamo-query-on",
                        (false, None) => "nosql-dynamo-query",
                    };
                    let text = s.i18n.t_args(
                        key,
                        &[
                            ("index", how.index.as_deref().unwrap_or_default()),
                            ("units", &how.units.to_string()),
                        ],
                    );
                    let colour = if how.scan {
                        theme.warning
                    } else {
                        theme.text_muted
                    };
                    ui.label(egui::RichText::new(text).color(colour))
                        .tip(s.t("nosql-dynamo-units-tip"));
                }
                if sum.more {
                    ui.label(egui::RichText::new(s.t("nosql-more")).color(theme.warning));
                }
            }
            if let Some(n) = count {
                ui.label(
                    egui::RichText::new(s.i18n.t_args("nosql-count-is", &[("n", &n.to_string())]))
                        .color(theme.text_muted),
                );
            }
        });
        ui.add_space(form::PANE_GAP);
        if planning {
            match &explain {
                Load::Ready(e) => crate::plan_ui::show(ui, theme, s, e),
                Load::Failed(e) => {
                    form::note(ui, theme, ph::WARNING, &hs_core::fmt::sentence(e));
                }
                _ => form::hint(ui, theme, &s.t("nosql-explaining")),
            }
            return;
        }
        // The error state: the store's sentence in the pane, not an empty
        // list (and for a filter that needs ALLOW FILTERING, why the pane
        // does not add it).
        if let Some(e) = find_error {
            form::note(ui, theme, ph::WARNING, &hs_core::fmt::sentence(&e));
            if cql && e.contains("ALLOW FILTERING") {
                ui.add_space(form::ROW_GAP);
                form::hint(ui, theme, &s.t("nosql-cql-allow-filtering-hint"));
            }
            return;
        }
        let known_columns = summary.as_ref().is_some_and(|s| !s.columns.is_empty());
        if docs.is_empty() && !known_columns {
            form::hint(
                ui,
                theme,
                &s.t(if cql {
                    "nosql-cql-no-rows"
                } else if dynamo {
                    "nosql-dynamo-no-items"
                } else {
                    "nosql-no-documents"
                }),
            );
        }
        // The store's own column order (Cassandra: the key first); an empty
        // page still shows its header.
        let order = summary.as_ref().map(|s| &s.columns[..]).unwrap_or(&[]);
        let built = Built::keep(&mut self.built, &docs, order);
        // A Cassandra page with no rows keeps its header and says so under it.
        let empty_hint = cql.then(|| s.t("nosql-cql-empty-table"));
        egui::ScrollArea::both()
            .id_salt("nosql-results")
            .auto_shrink([false, false])
            .show(ui, |ui| match self.state.view {
                View::Table => {
                    // The key columns are marked.
                    let keys = summary.as_ref().map(|s| &s.keys[..]).unwrap_or(&[]);
                    let (columns, rows) = built.table();
                    let specs: Vec<ColumnSpec> = columns
                        .iter()
                        .map(|c| {
                            let title = if keys.iter().any(|k| k == top_level(c)) {
                                format!("{} {c}", ph::KEY)
                            } else {
                                c.clone()
                            };
                            ColumnSpec::new(title, 160.0)
                        })
                        .collect();
                    let table = DataTable {
                        theme,
                        columns: &specs,
                        rows,
                        row_height: hs_ui::table::row_height(),
                        show_filter: false,
                        copy_row_label: &s.t("nosql-copy-row"),
                        built_in_menu: true,
                        row_icons: None,
                        empty_hint: empty_hint.as_deref(),
                    };
                    let resp = table.show(ui, &mut self.table);
                    if let Some(text) = resp.copied {
                        ui.ctx().copy_text(text);
                    }
                    if let Some(i) = resp.clicked.or(resp.double_clicked)
                        && let Some(d) = docs.get(i)
                    {
                        self.editing = Some((d.clone(), flatten::pretty(&d.json)));
                        self.inserting = false;
                    }
                }
                View::Tree => {
                    for (i, d) in docs.iter().enumerate() {
                        let title = if d.id.is_empty() {
                            format!("#{}", i + 1)
                        } else {
                            d.id.clone()
                        };
                        egui::CollapsingHeader::new(title)
                            .id_salt(("nosql-doc", i))
                            .show(ui, |ui| {
                                for (path, value) in flatten::flatten(&d.json) {
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            egui::RichText::new(path)
                                                .small()
                                                .color(theme.text_muted),
                                        );
                                        ui.label(egui::RichText::new(value).small().monospace());
                                    });
                                }
                                if ui
                                    .button(format!("{} {}", ph::PENCIL_SIMPLE, s.t("nosql-edit")))
                                    .clicked()
                                {
                                    self.editing = Some((d.clone(), flatten::pretty(&d.json)));
                                    self.inserting = false;
                                }
                            });
                    }
                }
                View::Json => {
                    let (lines, widest) = built.json();
                    let font = egui::TextStyle::Monospace.resolve(ui.style());
                    let (row, wide) =
                        ui.fonts_mut(|f| (f.row_height(&font), f.glyph_width(&font, '0')));
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.set_min_width(*widest as f32 * wide);
                    hs_ui::table::visible_rows(ui, row, lines.len(), |ui, i| {
                        ui.add(
                            egui::Label::new(egui::RichText::new(&lines[i]).font(font.clone()))
                                .extend(),
                        );
                    });
                }
            });
    }

    /// Put the open document beside another; `false` when none is open.
    fn open_compare(&mut self) -> bool {
        let Some((doc, text)) = &self.editing else {
            return false;
        };
        let name = if doc.id.is_empty() {
            "#".to_string()
        } else {
            doc.id.clone()
        };
        let docs = self.shared.lock().docs.clone();
        self.comparing = Some(crate::compare_ui::CompareDialog::new(
            name,
            text.clone(),
            docs,
        ));
        true
    }

    /// The open document's JSON, in the column right of the results
    /// (owner, 2026-11-07): edit, save, delete or close it.
    fn editor_pane(&mut self, ui: &mut egui::Ui, theme: &Theme, cx: &mut ToolContext) {
        let s = cx.services;
        let Some((doc, text)) = &mut self.editing else {
            return;
        };
        ui.add_space(form::PANE_GAP);
        let doc = doc.clone();
        ui.horizontal(|ui| {
            let title = if self.inserting {
                if self.kind == Some(StoreKind::Cassandra) {
                    s.t("nosql-cql-new-row")
                } else if self.kind == Some(StoreKind::Dynamo) {
                    s.t("nosql-dynamo-new-item")
                } else {
                    s.t("nosql-new-document")
                }
            } else {
                doc.id.clone()
            };
            ui.label(egui::RichText::new(title).strong());
            // DynamoDB's is the whole item as it was read.
            if let Some(rev) = doc
                .rev
                .as_ref()
                .filter(|_| self.kind != Some(StoreKind::Dynamo))
            {
                ui.label(egui::RichText::new(rev).small().color(theme.text_muted));
            }
        });
        ui.add_space(form::PANE_GAP);
        let mut save = false;
        let mut delete = false;
        let mut close = false;
        let mut compare = false;
        let height = ui.available_height() - 36.0 - 2.0 * form::PANE_GAP;
        json_editor(ui, text, height);
        ui.add_space(form::PANE_GAP);
        ui.horizontal_wrapped(|ui| {
            // Proper buttons: the toolbar's padding, an icon each (CR-0039).
            ui.spacing_mut().button_padding = hs_ui::toolbar::BUTTON_PADDING;
            ui.spacing_mut().item_spacing.x = form::PANE_GAP;
            if form::primary_button(ui, theme, &format!("{} {}", ph::FLOPPY_DISK, s.t("save")))
                .clicked()
            {
                save = true;
            }
            if !self.inserting
                && form::danger_button(ui, theme, &format!("{} {}", ph::TRASH, s.t("nosql-delete")))
                    .clicked()
            {
                delete = true;
            }
            if form::button(ui, theme, ph::ARROWS_LEFT_RIGHT, &s.t("nosql-compare"))
                .tip(s.t("nosql-compare-tip"))
                .clicked()
            {
                compare = true;
            }
            if ui.button(format!("{} {}", ph::X, s.t("cancel"))).clicked() {
                close = true;
            }
        });
        if compare {
            self.open_compare();
        }
        if save {
            let text = self
                .editing
                .as_ref()
                .map(|(_, t)| t.clone())
                .unwrap_or_default();
            match serde_json::from_str::<serde_json::Value>(&text) {
                Ok(json) if self.kind.is_some_and(StoreKind::reviews_writes) => {
                    // The statement first, in a review; the editor stays
                    // open until it has run (nosql.md, *Cassandra*).
                    if let Some(c) = self.container() {
                        let edited = Document::new(json, doc.id.clone(), None);
                        let original = (!self.inserting).then(|| doc.clone());
                        self.guarded(
                            cx,
                            Cmd::Plan {
                                container: c,
                                original,
                                edited,
                            },
                        );
                    }
                }
                Ok(json) => {
                    let mode = if self.inserting {
                        PutMode::Insert
                    } else {
                        PutMode::Replace {
                            rev: doc.rev.clone(),
                        }
                    };
                    if let Some(c) = self.container() {
                        let doc = Document::new(json, doc.id.clone(), doc.rev.clone());
                        self.guarded(
                            cx,
                            Cmd::Save {
                                container: c,
                                doc,
                                mode,
                            },
                        );
                        self.editing = None;
                        self.inserting = false;
                    }
                }
                Err(e) => cx.toast(
                    ToastLevel::Error,
                    cx.services
                        .i18n
                        .t_args("nosql-bad-json", &[("error", &e.to_string())]),
                ),
            }
        }
        if delete {
            if self.kind.is_some_and(StoreKind::reviews_writes) {
                // The DELETE statement, in a review that is its
                // confirmation.
                if let Some(c) = self.container() {
                    self.guarded(cx, Cmd::PlanDelete { container: c, doc });
                }
            } else {
                self.popup = Some(Popup::Delete { doc });
            }
        }
        if close {
            self.editing = None;
            self.inserting = false;
        }
    }

    fn aggregate_tab(&mut self, ui: &mut egui::Ui, theme: &Theme, cx: &mut ToolContext) {
        let s = cx.services;
        if self.container().is_none() {
            form::note(ui, theme, ph::TABLE, &s.t(tree_words(self.kind).pick));
            return;
        }
        if self.kind != Some(StoreKind::Mongo) {
            form::note(ui, theme, ph::INFO, &s.t("nosql-aggregate-mongo-only"));
            return;
        }
        ui.add_space(form::PANE_GAP);
        form::hint(ui, theme, &s.t("nosql-pipeline-hint"));
        ui.add(
            egui::TextEdit::multiline(&mut self.state.pipeline)
                .code_editor()
                .hint_text(
                    r#"[{"$match": {"status": "failed"}}, {"$group": {"_id": "$customer"}}]"#,
                )
                .desired_width(f32::INFINITY)
                .desired_rows(6),
        );
        ui.add_space(form::PANE_GAP);
        if form::primary_button(ui, theme, &format!("{} {}", ph::PLAY, s.t("nosql-run"))).clicked()
            && let Some(c) = self.container()
        {
            self.editing = None;
            self.send(Cmd::Aggregate {
                container: c,
                pipeline: self.state.pipeline.clone(),
                limit: if self.state.limit > 0 {
                    self.state.limit
                } else {
                    DEFAULT_LIMIT
                },
            });
        }
        ui.add_space(form::PANE_GAP);
        self.results(ui, theme, cx);
    }

    /// A session of its own for a Job, on this tab's profile.
    fn second_session(&self, s: &Services) -> Result<crate::store::Opening, String> {
        let (Some(id), Some(kind)) = (&self.state.conn_id, self.kind) else {
            return Err(s.t("nosql-no-profile"));
        };
        let profile = s.connections.read().by_id(id).cloned();
        let Some(profile) = profile else {
            return Err(s.t("nosql-no-profile"));
        };
        let fields = NoSqlFields::from_table(&profile.kind, &profile.fields);
        crate::open::opening(s, &fields, kind, self.read_only(), profile.environment)
            .map_err(|e| crate::open::words(s, e))
    }

    fn schema_tab(&mut self, ui: &mut egui::Ui, theme: &Theme, cx: &mut ToolContext) {
        let s = cx.services;
        let (Some(c), Some(kind)) = (self.container(), self.kind) else {
            form::note(ui, theme, ph::TABLE, &s.t(tree_words(self.kind).pick));
            return;
        };
        match self.schema.show(ui, theme, s, kind, &c) {
            Some(Ask::Read) => self.read_schema(s, &c),
            Some(Ask::Export(sampled)) => {
                let text = flatten::pretty(&sampled.schema.json_schema(&c.name));
                let name = format!("{}.schema.json", c.name);
                self.file_ask.ask(FileFor::Schema(text), || {
                    hs_core::file_dialog::Dialog::new()
                        .set_file_name(name)
                        .add_filter("JSON", &["json"])
                        .save_file()
                });
            }
            None => {}
        }
    }

    /// Ask for a CouchDB database's design documents.
    fn read_designs(&self, db: &str) {
        if self.kind == Some(StoreKind::Couch)
            && self.send(Cmd::Couch(CouchCmd::Designs { db: db.into() }))
        {
            let mut sh = self.shared.lock();
            sh.couch.designs.insert(db.into(), Load::Loading);
        }
    }

    /// The views the tree lists under a database, and whether each reduces.
    fn known_views(&self, db: &str) -> Vec<(ViewRef, bool)> {
        let sh = self.shared.lock();
        let designs = sh.couch.designs.get(db).and_then(Load::ready);
        designs
            .into_iter()
            .flatten()
            .flat_map(|d| {
                d.views.iter().map(|v| {
                    let view = ViewRef {
                        db: db.into(),
                        design: d.name.clone(),
                        view: v.name.clone(),
                    };
                    (view, !v.reduce.is_empty())
                })
            })
            .collect()
    }

    /// Open a view in the Views tab, on the database it is of.
    fn pick_view(&mut self, view: ViewRef, has_reduce: bool) {
        if self.state.database.as_deref() != Some(view.db.as_str()) {
            self.pick_container(view.db.clone(), view.db.clone());
            self.run_find();
        }
        self.state.tab = Tab::Views;
        let cmd = self.views.pick(view, has_reduce);
        self.ask_couch(cmd);
    }

    /// Send, and show that it is on its way before the session has it.
    fn ask_couch(&mut self, cmd: CouchCmd) {
        let asked = cmd.clone();
        if !self.send(Cmd::Couch(cmd)) {
            return;
        }
        let mut sh = self.shared.lock();
        match asked {
            CouchCmd::Query { view, .. } => {
                sh.couch.page = Load::Loading;
                sh.couch.page_of = Some(view);
            }
            CouchCmd::Doc { .. } => sh.couch.doc = Load::Loading,
            CouchCmd::Designs { db } => {
                sh.couch.designs.insert(db, Load::Loading);
            }
            CouchCmd::SaveDesign { .. } => sh.couch.saving = true,
            CouchCmd::Replicate(_) => sh.couch.starting = true,
            CouchCmd::Replications | CouchCmd::StopReplication { .. } => {}
        }
    }

    fn views_tab(&mut self, ui: &mut egui::Ui, theme: &Theme, s: &Services) {
        let Some(db) = self.state.database.clone() else {
            form::note(ui, theme, ph::EYE, &s.t(tree_words(self.kind).pick));
            return;
        };
        if !self.shared.lock().couch.designs.contains_key(&db) {
            self.read_designs(&db);
        }
        let refusal = self.refusal_text(s);
        let shared = self.shared.clone();
        let ask = {
            let sh = shared.lock();
            self.views
                .show(ui, theme, s, &sh.couch, &db, refusal.as_deref())
        };
        match ask {
            Some(views_ui::Ask::Send(cmd)) => self.ask_couch(cmd),
            Some(views_ui::Ask::Cancel) => {
                if let Some(c) = &self.cancel {
                    c.cancel();
                }
            }
            Some(views_ui::Ask::New) => self.new_view(s),
            Some(views_ui::Ask::Edit(design, view)) => {
                self.clear_view_answer();
                self.popup = Some(Popup::View(Box::new(ViewForm::edit(s, db, design, view))));
            }
            Some(views_ui::Ask::Delete(design, view)) => {
                self.popup = Some(Popup::DropView(ViewDrop { db, design, view }));
            }
            None => {}
        }
    }

    fn replication_tab(&mut self, ui: &mut egui::Ui, theme: &Theme, s: &Services) {
        let refusal = self.refusal_text(s);
        let shared = self.shared.clone();
        let ask = {
            let sh = shared.lock();
            self.replications
                .show(ui, theme, s, &sh.couch, refusal.as_deref())
        };
        match ask {
            Some(replication_ui::Ask::Send(cmd)) => self.ask_couch(cmd),
            Some(replication_ui::Ask::New) => self.new_replication(s),
            Some(replication_ui::Ask::Stop(r)) => {
                self.popup = Some(Popup::StopReplication(ReplicationStop(r)));
            }
            None => {}
        }
    }

    fn new_replication(&mut self, s: &Services) {
        let Some(id) = self.state.conn_id.clone() else {
            return;
        };
        let databases = {
            let mut sh = self.shared.lock();
            // What a dialog closed before its answer left behind.
            sh.couch.started = false;
            sh.couch.start_error = None;
            sh.databases.ready().cloned().unwrap_or_default()
        };
        let open = self.state.database.clone();
        let form = ReplicationForm::new(s, id, databases, open);
        self.popup = Some(Popup::Replicate(Box::new(form)));
    }

    /// New View on the open database, in the design document being looked at.
    fn new_view(&mut self, s: &Services) {
        let Some(db) = self.state.database.clone() else {
            return;
        };
        self.clear_view_answer();
        let picked = self.views.picked.as_ref().filter(|p| p.db == db);
        let design = picked.map(|p| p.design.clone()).unwrap_or_default();
        self.popup = Some(Popup::View(Box::new(ViewForm::new(s, db, design))));
    }

    /// Forget what a dialog closed before its answer left behind.
    fn clear_view_answer(&mut self) {
        let mut sh = self.shared.lock();
        sh.couch.saved = false;
        sh.couch.save_error = None;
    }

    fn read_schema(&mut self, s: &Services, c: &ContainerRef) {
        let ask = (c.clone(), self.schema.size, self.schema.random);
        let open = self.second_session(s);
        let slot = self.schema.slot(c);
        match open {
            Ok(open) => {
                slot.job = Some(crate::sample::spawn(
                    &s.jobs,
                    s.i18n.t_args("nosql-schema-job", &[("name", &c.display())]),
                    s.t("nosql-cancelled"),
                    open,
                    ask,
                    slot.load.clone(),
                ));
            }
            Err(e) => *slot.load.lock() = Load::Failed(e),
        }
    }

    /// How many documents the tree says a container has.
    fn known_count(&self, c: &ContainerRef) -> Option<u64> {
        let sh = self.shared.lock();
        let list = sh.containers.get(&c.database)?.ready()?;
        list.iter().find(|i| i.name == c.name)?.count
    }

    /// Export…: the container on screen, or what its filter matches.
    fn ask_export(&mut self) {
        if let (Some(c), Some(kind)) = (self.container(), self.kind) {
            self.popup = Some(Popup::Export(ExportForm::new(kind, c, self.query())));
        }
    }

    fn export(&mut self, cx: &mut ToolContext, form: ExportForm, path: std::path::PathBuf) {
        let s = cx.services;
        let open = match self.second_session(s) {
            Ok(open) => open,
            Err(e) => return cx.toast(ToastLevel::Error, e),
        };
        let c = form.container.clone();
        // The tree's count is what a bar can be drawn against.
        let total = form.is_whole().then(|| self.known_count(&c)).flatten();
        let (i18n, shared) = (s.i18n.clone(), self.shared.clone());
        let title = s.i18n.t_args("nosql-export-job", &[("name", &c.display())]);
        s.jobs.spawn(title, "nosql", move |h| async move {
            let mut store = open.await?;
            let to = (path.as_path(), form.format);
            let r = crate::transfer::export(store.as_mut(), &c, &form.query(), to, total, &h).await;
            let shown = path.display().to_string();
            let (ok, text, end) = match r {
                Ok(o) => {
                    let key = if o.stopped {
                        "nosql-export-stopped"
                    } else {
                        "nosql-export-done"
                    };
                    let args = [("n", o.done.to_string()), ("path", shown)];
                    let args: Vec<(&str, &str)> =
                        args.iter().map(|(k, v)| (*k, v.as_str())).collect();
                    let text = i18n.t_args(key, &args);
                    let end = if o.stopped { Err(text.clone()) } else { Ok(()) };
                    (true, text, end)
                }
                Err(e) => {
                    let text = i18n.t_args("nosql-export-failed", &[("why", &e)]);
                    (false, text.clone(), Err(text))
                }
            };
            shared.lock().messages.push((ok, text));
            end
        });
    }

    /// Import…: a file first, then what to do with it. Refused before
    /// anything is picked where a write would be.
    fn ask_import(&mut self, cx: &mut ToolContext) {
        if let Some(why) = self.refusal_text(cx.services) {
            let name = self.container().map(|c| c.display());
            self.audit(cx.services)
                .refused("import", &name.unwrap_or_default(), "", &why);
            return cx.toast(ToastLevel::Error, why);
        }
        let (Some(c), Some(kind)) = (self.container(), self.kind) else {
            return;
        };
        let words = cx.services.t("nosql-import-files");
        self.file_ask.ask(FileFor::Import(kind, c), || {
            hs_core::file_dialog::Dialog::new()
                .add_filter(words, &["json", "jsonl", "ndjson", "csv", "tsv"])
                .pick_file()
        });
    }

    fn import(&mut self, cx: &mut ToolContext, form: &ImportForm) {
        let s = cx.services;
        // The environment may have been locked again since the file was
        // picked; a dry run writes nothing.
        let Some(ask) = form.import() else { return };
        if !ask.dry_run
            && let Some(why) = self.refusal_text(s)
        {
            let name = form.target().display();
            self.audit(s).refused("import", &name, "", &why);
            return cx.toast(ToastLevel::Error, why);
        }
        let open = match self.second_session(s) {
            Ok(open) => open,
            Err(e) => return cx.toast(ToastLevel::Error, e),
        };
        let (c, new) = (form.target(), form.is_new_target());
        let (i18n, shared) = (s.i18n.clone(), self.shared.clone());
        let title = s.i18n.t_args("nosql-import-job", &[("name", &c.display())]);
        let audit = (!ask.dry_run).then(|| self.audit(s));
        s.jobs.spawn(title, "nosql", move |h| async move {
            let run = async {
                let mut store = open.await?;
                if new && !ask.dry_run {
                    let made = store.make_container(&c).await;
                    made.map_err(|e| e.to_string())?;
                }
                crate::transfer::import(store.as_mut(), &c, &ask, &h).await
            };
            let r = run.await;
            if let Some(audit) = audit {
                let n = r.as_ref().map_or(String::new(), |o| o.done.to_string());
                audit.done("import", &c.display(), &n, &r);
            }
            let mut sh = shared.lock();
            // A failure may have come after whole batches were written.
            sh.imported = (!ask.dry_run).then_some(new);
            let (ok, text) = match r {
                Ok(o) => {
                    for bad in &o.bad {
                        h.log(format!("{}: {}", bad.row, bad.why));
                    }
                    let key = match (ask.dry_run, o.stopped) {
                        (true, _) => "nosql-import-checked",
                        (_, true) => "nosql-import-stopped",
                        _ => "nosql-import-done",
                    };
                    let (n, name) = (o.done.to_string(), c.display());
                    let mut text = i18n.t_args(key, &[("n", &n), ("name", &name)]);
                    if let Some(first) = o.bad.first() {
                        let (n, row) = (o.failed.to_string(), first.row.to_string());
                        let args = [("n", n.as_str()), ("row", &row), ("why", &first.why)];
                        text = format!("{text} {}", i18n.t_args("nosql-import-left", &args));
                    }
                    (o.failed == 0 && !o.stopped, text)
                }
                Err(e) => (false, i18n.t_args("nosql-import-failed", &[("why", &e)])),
            };
            sh.messages.push((ok, text.clone()));
            if ok { Ok(()) } else { Err(text) }
        });
    }

    /// Copy To…: a new form, or the one of the copy that stopped here.
    fn ask_copy(&mut self) {
        let (Some(c), Some(conn)) = (self.container(), self.state.conn_id.clone()) else {
            return;
        };
        let sh = self.shared.lock();
        let left = sh.copy_left.clone();
        let left = left.filter(|f| f.is_from(&conn, &c));
        let form = left.unwrap_or_else(|| {
            let docs: Vec<_> = sh.docs.iter().take(50).map(|d| d.json.clone()).collect();
            let databases = sh.databases.ready().cloned().unwrap_or_default();
            CopyForm::new(c, conn, databases, flatten::columns(&docs))
        });
        drop(sh);
        self.popup = Some(Popup::Copy(form));
    }

    fn copy(&mut self, cx: &mut ToolContext, form: CopyForm) {
        let s = cx.services;
        // The connection or its environment may have changed since the
        // form was drawn.
        let to = form.profile(s);
        let to = to.and_then(|p| Some((crate::copy_ui::kind_of(&p)?, p)));
        let (None, Some((to_kind, profile))) = (form.problem(s), to) else {
            self.popup = Some(Popup::Copy(form));
            return;
        };
        let fields = NoSqlFields::from_table(&profile.kind, &profile.fields);
        let opened = crate::open::opening(s, &fields, to_kind, false, profile.environment)
            .map_err(|e| crate::open::words(s, e));
        let (from, to) = match (self.second_session(s), opened) {
            (Ok(from), Ok(to)) => (from, to),
            (Err(e), _) | (_, Err(e)) => return cx.toast(ToastLevel::Error, e),
        };
        let ask = crate::copy::CopyAsk {
            from: form.container.clone(),
            to: form.target(to_kind),
            to_kind,
            changes: form.changes(),
            mode: form.mode(),
            after: form.after(to_kind),
            total: self.known_count(&form.container),
        };
        self.shared.lock().copy_left = None;
        let (i18n, shared) = (s.i18n.clone(), self.shared.clone());
        let name = format!("{} · {}", profile.name, ask.to.display());
        let title = s.i18n.t_args("nosql-copy-job", &[("name", &name)]);
        // The connection that is written to, which may be another one.
        let audit = s.audit_scope("nosql", &profile.id);
        s.jobs.spawn(title, "nosql", move |h| async move {
            let run = async {
                let (mut from, mut to) = (from.await?, to.await?);
                if ask.after.is_none() {
                    let made = to.make_container(&ask.to).await;
                    made.map_err(|e| e.to_string())?;
                }
                Ok(crate::copy::copy(from.as_mut(), to.as_mut(), &ask, &h).await)
            };
            let end = run.await.unwrap_or_else(|e| crate::copy::Copied {
                last: ask.after.clone(),
                error: Some(e),
                ..Default::default()
            });
            let r = end.error.as_ref().map_or(Ok(()), Err);
            let detail = format!("{} from {}", end.outcome.done, ask.from.display());
            audit.done("copy", &ask.to.display(), &detail, &r);
            for bad in &end.outcome.bad {
                h.log(&bad.why);
            }
            let n = end.outcome.done.to_string();
            let args = [("n", n.as_str()), ("name", &name)];
            let mut text = match &end.error {
                Some(why) => i18n.t_args("nosql-copy-failed", &[args[0], args[1], ("why", why)]),
                None if end.outcome.stopped => i18n.t_args("nosql-copy-stopped", &args),
                None => i18n.t_args("nosql-copy-done", &args),
            };
            if let Some(first) = end.outcome.bad.first() {
                let n = end.outcome.failed.to_string();
                let left = i18n.t_args("nosql-copy-left", &[("n", &n), ("why", &first.why)]);
                text = format!("{text} {left}");
            }
            let short = end.error.is_some() || end.outcome.stopped;
            let ok = !short && end.outcome.failed == 0;
            let mut sh = shared.lock();
            if form.to_same_connection() {
                sh.imported = Some(true);
            }
            if let (true, Some(last)) = (short, end.last) {
                sh.copy_left = Some(form.stopped_at(last, ask.to));
            }
            sh.messages.push((ok, text.clone()));
            if ok { Ok(()) } else { Err(text) }
        });
    }

    /// After an import: the tree's counts and the page on screen again.
    fn take_imported(&mut self) {
        let Some(new) = self.shared.lock().imported.take() else {
            return;
        };
        if new {
            self.send(Cmd::Databases);
        }
        for database in self.open_dbs.iter().cloned().collect::<Vec<_>>() {
            self.send(Cmd::Containers { database });
        }
        // Reading the page closes the open document, and what is typed in it.
        if self.editing.is_none() {
            self.find_page();
        }
    }

    /// Write what a file dialog was opened for, once a place is picked.
    fn write_picked(&mut self, cx: &mut ToolContext) {
        let Some((ask, path)) = self.file_ask.take_one() else {
            return;
        };
        let text = match ask {
            FileFor::Schema(text) => text,
            FileFor::Export(form) => return self.export(cx, form, path),
            FileFor::Import(kind, c) => {
                self.popup = Some(Popup::Import(ImportForm::new(kind, c, path)));
                return;
            }
        };
        let shown = path.display().to_string();
        match std::fs::write(&path, text) {
            Ok(()) => cx.toast(
                ToastLevel::Success,
                cx.services
                    .i18n
                    .t_args("nosql-schema-saved", &[("path", &shown)]),
            ),
            Err(e) => cx.toast(
                ToastLevel::Error,
                cx.services.i18n.t_args(
                    "nosql-schema-not-saved",
                    &[("path", &shown), ("why", &e.to_string())],
                ),
            ),
        }
    }

    fn indexes_tab(&mut self, ui: &mut egui::Ui, theme: &Theme, s: &Services) {
        if self.container().is_none() {
            form::note(ui, theme, ph::TABLE, &s.t(tree_words(self.kind).pick));
            return;
        }
        let indexes = self.open_indexes();
        ui.add_space(form::PANE_GAP);
        self.index_buttons(ui, theme, s, indexes.ready().map_or(&[][..], |v| v));
        match indexes {
            Load::Ready(list) => {
                // The indexes as the table every other list uses (CR-0039).
                let columns = [
                    ColumnSpec::new(s.t("nosql-index-name"), 200.0),
                    ColumnSpec::new(s.t("nosql-index-definition"), 360.0),
                    ColumnSpec::new(s.t("nosql-index-unique"), 80.0),
                ];
                let empty_label = s.t("nosql-indexes-none");
                let rows: Vec<Vec<String>> = list
                    .into_iter()
                    .map(|i| {
                        vec![
                            i.name,
                            i.definition,
                            // Nothing where the store has no such thing.
                            match i.unique {
                                Some(true) => s.t("nosql-index-yes"),
                                Some(false) => s.t("nosql-index-no"),
                                None => String::new(),
                            },
                        ]
                    })
                    .collect();
                let table = DataTable {
                    theme,
                    columns: &columns,
                    rows: &rows,
                    row_height: hs_ui::table::row_height(),
                    show_filter: rows.len() > 10,
                    copy_row_label: &s.t("nosql-copy-row"),
                    built_in_menu: true,
                    row_icons: None,
                    empty_hint: Some(&empty_label),
                };
                let r = ui
                    .push_id("nosql-indexes", |ui| {
                        table.show(ui, &mut self.indexes_table)
                    })
                    .inner;
                if let Some(text) = r.copied {
                    ui.ctx().copy_text(text);
                }
            }
            Load::Failed(e) => form::note(ui, theme, ph::WARNING, &load_error(s, &e)),
            Load::Loading => {
                ui.spinner();
            }
            Load::Idle => {
                ui.spinner();
                self.read_indexes();
            }
        }
    }

    /// The open container's indexes; `Idle` while the list at hand is
    /// another's.
    fn open_indexes(&self) -> Load<Vec<crate::store::IndexInfo>> {
        let sh = self.shared.lock();
        if sh.indexes_of == self.container() {
            sh.indexes.clone()
        } else {
            Load::Idle
        }
    }

    /// Ask for the open container's indexes, once.
    fn read_indexes(&mut self) {
        let Some(c) = self.container() else { return };
        self.indexes_table.selected = None;
        if self.send(Cmd::Indexes {
            container: c.clone(),
        }) {
            let mut sh = self.shared.lock();
            sh.indexes = Load::Loading;
            sh.indexes_of = Some(c);
        }
    }

    /// New Index, Drop Index and Refresh above the table.
    fn index_buttons(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        s: &Services,
        list: &[crate::store::IndexInfo],
    ) {
        let edits = self.kind.is_some_and(|k| k.edits_indexes());
        let picked = self
            .indexes_table
            .selected
            .and_then(|i| list.get(i))
            .and_then(|i| Some((i.name.clone(), i.handle.clone()?)));
        let refusal = self.refusal_text(s);
        let (mut new, mut drop, mut refresh) = (false, false, false);
        form::centred_row_wrapped(ui, |ui| {
            if edits {
                let why = |r: egui::Response, tip: &str| {
                    let text = refusal.clone().unwrap_or_else(|| s.t(tip));
                    r.tip_disabled(text.clone()).tip(text)
                };
                let r = ui.add_enabled(refusal.is_none(), |ui: &mut egui::Ui| {
                    form::button(ui, theme, ph::PLUS_SQUARE, &s.t("nosql-index-new"))
                });
                new = why(r, "nosql-index-new-tip").clicked();
                let r = ui.add_enabled(
                    refusal.is_none() && picked.is_some(),
                    |ui: &mut egui::Ui| {
                        form::button(ui, theme, ph::TRASH, &s.t("nosql-index-drop"))
                    },
                );
                drop = why(r, "nosql-index-drop-tip").clicked();
            }
            refresh = form::button(ui, theme, ph::ARROWS_CLOCKWISE, &s.t("nosql-index-refresh"))
                .clicked();
        });
        ui.add_space(form::PANE_GAP);
        if new {
            self.new_index();
        }
        if drop && let (Some((name, handle)), Some(c)) = (picked, self.container()) {
            self.popup = Some(Popup::DropIndex(DropAsk::new(c, name, handle)));
        }
        if refresh {
            self.read_indexes();
        }
    }

    /// Open New Index on the open container, offering the fields of the
    /// documents on screen.
    fn new_index(&mut self) {
        let (Some(kind), Some(c)) = (self.kind, self.container()) else {
            return;
        };
        if !kind.edits_indexes() {
            return;
        }
        let known = {
            let sh = self.shared.lock();
            match &sh.summary {
                // Cassandra says a table's columns, with no row to show too.
                Some(s) if !s.columns.is_empty() => s.columns.clone(),
                _ => {
                    let docs: Vec<_> = sh.docs.iter().take(50).map(|d| d.json.clone()).collect();
                    flatten::columns(&docs)
                }
            }
        };
        {
            // What a dialog closed before its answer left behind.
            let mut sh = self.shared.lock();
            sh.index_error = None;
            sh.index_made = false;
        }
        self.popup = Some(Popup::NewIndex(IndexForm::new(kind, c, known)));
    }

    fn dialogs(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        let s = cx.services;
        let theme = Theme::from_settings(&s.settings.read().appearance);
        if let Some(c) = &mut self.comparing
            && !c.show(ui.ctx(), s, &theme)
        {
            self.comparing = None;
        }
        // A planned write waits for its review; a reviewed write that ran
        // reads the page on screen again.
        let (review, written, last_write, unchanged) = {
            let mut sh = self.shared.lock();
            (
                sh.review.take(),
                sh.written,
                sh.last_write,
                std::mem::take(&mut sh.nothing_changed),
            )
        };
        if let Some(r) = review {
            self.popup = Some(Popup::Review(r));
        }
        if let Some(ask) = self.shared.lock().scan_ask.take() {
            self.popup = Some(Popup::Scan(ask));
        }
        if unchanged {
            cx.toast(ToastLevel::Info, s.t("nosql-cql-nothing-changed"));
        }
        if written != self.seen_written {
            self.seen_written = written;
            if let Some(what) = last_write {
                cx.toast(
                    ToastLevel::Success,
                    s.t(match what {
                        WriteKind::Insert => "nosql-cql-inserted",
                        WriteKind::Update => "nosql-cql-saved",
                        WriteKind::Delete => "nosql-cql-deleted",
                    }),
                );
            }
            self.find_page();
        }
        if let Some(r) = self.shared.lock().couch.stopped.take() {
            match r {
                Ok(()) => cx.toast(ToastLevel::Success, s.t("nosql-repl-stopped")),
                Err(e) => cx.toast(ToastLevel::Error, hs_core::fmt::sentence(&e)),
            }
        }
        if !matches!(self.popup, Some(Popup::View(_))) {
            let mut sh = self.shared.lock();
            if std::mem::take(&mut sh.couch.saved) {
                cx.toast(ToastLevel::Success, s.t("nosql-view-written"));
            }
            if let Some(e) = sh.couch.save_error.take() {
                cx.toast(ToastLevel::Error, hs_core::fmt::sentence(&e));
            }
        }
        let Some(popup) = self.popup.take() else {
            return;
        };
        let mut keep = Some(popup);
        match keep.as_mut().expect("just set") {
            Popup::Scan(ask) => {
                let (mut go, mut close) = (false, false);
                egui::Modal::new(egui::Id::new("nosql-scan")).show(ui.ctx(), |ui| {
                    ui.set_width(460.0);
                    ui.heading(s.t("nosql-dynamo-scan-title"));
                    ui.add_space(form::ROW_GAP);
                    // An eventually consistent read is half a unit for 4 KB.
                    ui.label(s.i18n.t_args(
                        "nosql-dynamo-scan-body",
                        &[
                            ("table", &ask.container.name),
                            ("mb", &(ask.bytes / (1024 * 1024)).to_string()),
                            ("units", &ask.bytes.div_ceil(8192).to_string()),
                        ],
                    ));
                    ui.add_space(form::ROW_GAP);
                    hs_ui::dialog::button_row(ui, |ui| {
                        go = form::primary_button(
                            ui,
                            &theme,
                            &format!("{} {}", ph::PLAY, s.t("nosql-dynamo-scan-go")),
                        )
                        .clicked();
                        close = form::button(ui, &theme, ph::X, &s.t("cancel")).clicked();
                    });
                });
                if go && let Some(Popup::Scan(ask)) = keep.take() {
                    self.send(Cmd::AgreeToScan {
                        container: ask.container,
                    });
                    self.send(ask.again);
                } else if close {
                    keep = None;
                }
            }
            Popup::Import(f) => match f.show(ui.ctx(), s, &theme) {
                Answer::Open => {}
                Answer::Cancel => keep = None,
                Answer::Create => {
                    if let Some(Popup::Import(f)) = keep.take() {
                        self.import(cx, &f);
                    }
                }
            },
            Popup::Copy(f) => match f.show(ui.ctx(), s, &theme) {
                Answer::Open => {}
                Answer::Cancel => keep = None,
                Answer::Create => {
                    if let Some(Popup::Copy(f)) = keep.take() {
                        self.copy(cx, f);
                    }
                }
            },
            Popup::Export(f) => match f.show(ui.ctx(), s, &theme) {
                Answer::Open => {}
                Answer::Cancel => keep = None,
                Answer::Create => {
                    let name = format!("{}.{}", f.container.name, f.format.extension());
                    let ends = f.format.extension();
                    if let Some(Popup::Export(f)) = keep.take() {
                        self.file_ask.ask(FileFor::Export(f), || {
                            hs_core::file_dialog::Dialog::new()
                                .set_file_name(name)
                                .add_filter(ends.to_uppercase(), &[ends])
                                .save_file()
                        });
                    }
                }
            },
            Popup::NewIndex(f) => {
                let busy = {
                    let mut sh = self.shared.lock();
                    if let Some(e) = sh.index_error.take() {
                        f.error = Some(e);
                    }
                    if std::mem::take(&mut sh.index_made) {
                        cx.toast(ToastLevel::Success, s.t("nosql-index-made"));
                        return;
                    }
                    sh.index_busy
                };
                match f.show(ui.ctx(), s, &theme, busy) {
                    Answer::Open => {}
                    Answer::Cancel => keep = None,
                    Answer::Create => {
                        f.error = None;
                        let cmd = Cmd::CreateIndex {
                            container: f.container.clone(),
                            spec: f.spec.clone(),
                        };
                        self.guarded(cx, cmd);
                    }
                }
            }
            Popup::View(f) => {
                let (designs, saved, busy) = {
                    let mut sh = self.shared.lock();
                    if let Some(e) = sh.couch.save_error.take() {
                        f.failed(e);
                    }
                    let designs = sh.couch.designs.get(&f.db).and_then(Load::ready);
                    let designs = designs.cloned().unwrap_or_default();
                    let saved = std::mem::take(&mut sh.couch.saved);
                    (designs, saved, sh.couch.saving)
                };
                if saved {
                    let view = f.saved_as();
                    let has_reduce = f.has_reduce();
                    cx.toast(ToastLevel::Success, s.t("nosql-view-saved"));
                    self.pick_view(view, has_reduce);
                    return;
                }
                match f.show(ui.ctx(), s, &theme, &designs, busy) {
                    Answer::Open => {}
                    Answer::Cancel => keep = None,
                    Answer::Create => {
                        if let Some(cmd) = f.command(&designs) {
                            match self.refusal_text(s) {
                                Some(why) => {
                                    self.note_refused(s, &Cmd::Couch(cmd), &why);
                                    f.failed(why);
                                }
                                None => self.ask_couch(cmd),
                            }
                        }
                    }
                }
            }
            Popup::DropView(ask) => match ask.show(ui.ctx(), s, &theme) {
                Answer::Open => {}
                Answer::Cancel => keep = None,
                Answer::Create => {
                    match (ask.command(), self.refusal_text(s)) {
                        (Ok(cmd), Some(why)) => {
                            self.note_refused(s, &Cmd::Couch(cmd), &why);
                            cx.toast(ToastLevel::Error, why);
                        }
                        (Ok(cmd), None) => self.ask_couch(cmd),
                        (Err(e), _) => cx.toast(ToastLevel::Error, e.to_string()),
                    }
                    keep = None;
                }
            },
            Popup::Replicate(f) => {
                let busy = {
                    let mut sh = self.shared.lock();
                    if let Some(e) = sh.couch.start_error.take() {
                        f.failed(e);
                    }
                    if std::mem::take(&mut sh.couch.started) {
                        cx.toast(ToastLevel::Success, s.t("nosql-repl-started"));
                        return;
                    }
                    sh.couch.starting
                };
                match f.show(ui.ctx(), s, &theme, busy) {
                    Answer::Open => {}
                    Answer::Cancel => keep = None,
                    Answer::Create => {
                        if let Some(cmd) = f.command(s) {
                            match self.refusal_text(s) {
                                Some(why) => {
                                    self.note_refused(s, &Cmd::Couch(cmd), &why);
                                    f.failed(why);
                                }
                                None => self.ask_couch(cmd),
                            }
                        }
                    }
                }
            }
            Popup::StopReplication(r) => match r.show(ui.ctx(), s, &theme) {
                Answer::Open => {}
                Answer::Cancel => keep = None,
                Answer::Create => {
                    let doc_id = r.0.doc_id.clone();
                    let cmd = CouchCmd::StopReplication { doc_id };
                    if let Some(why) = self.refusal_text(s) {
                        self.note_refused(s, &Cmd::Couch(cmd), &why);
                        cx.toast(ToastLevel::Error, why);
                    } else {
                        self.ask_couch(cmd);
                    }
                    keep = None;
                }
            },
            Popup::DropIndex(ask) => match ask.show(ui.ctx(), s, &theme) {
                Answer::Open => {}
                Answer::Cancel => keep = None,
                Answer::Create => {
                    let cmd = Cmd::DropIndex {
                        container: ask.container.clone(),
                        name: ask.name.clone(),
                        handle: ask.handle.clone(),
                    };
                    self.guarded(cx, cmd);
                    keep = None;
                }
            },
            Popup::Delete { doc } => {
                let doc = doc.clone();
                let mut go = false;
                let mut close = false;
                egui::Modal::new(egui::Id::new("nosql-delete")).show(ui.ctx(), |ui| {
                    ui.set_width(420.0);
                    ui.heading(s.t("nosql-delete"));
                    ui.add_space(6.0);
                    ui.label(s.i18n.t_args("nosql-delete-body", &[("id", &doc.id)]));
                    ui.add_space(12.0);
                    hs_ui::dialog::button_row(ui, |ui| {
                        if form::danger_button(
                            ui,
                            &theme,
                            &format!("{} {}", ph::TRASH, s.t("nosql-delete")),
                        )
                        .clicked()
                        {
                            go = true;
                        }
                        if ui.button(format!("{} {}", ph::X, s.t("cancel"))).clicked() {
                            close = true;
                        }
                    });
                });
                if go {
                    if let Some(c) = self.container() {
                        self.guarded(cx, Cmd::Delete { container: c, doc });
                    }
                    self.editing = None;
                    close = true;
                }
                if close {
                    keep = None;
                }
            }
            Popup::Review(review) => {
                let review = review.clone();
                let mut go = false;
                let mut close = false;
                egui::Modal::new(egui::Id::new("nosql-review")).show(ui.ctx(), |ui| {
                    ui.set_width(560.0);
                    ui.heading(s.t("nosql-cql-review"));
                    ui.add_space(form::ROW_GAP);
                    let body = match review.what {
                        WriteKind::Insert => "nosql-cql-review-insert",
                        WriteKind::Update => "nosql-cql-review-update",
                        WriteKind::Delete => "nosql-cql-review-delete",
                    };
                    ui.add(
                        egui::Label::new(
                            s.i18n
                                .t_args(body, &[("container", &review.container.display())]),
                        )
                        .wrap(),
                    );
                    ui.add_space(form::ROW_GAP);
                    let mut text = review.statement.clone();
                    form::well(ui, &theme, None, |ui| {
                        ui.add(
                            egui::TextEdit::multiline(&mut text)
                                .code_editor()
                                .interactive(false)
                                .desired_rows(3)
                                .desired_width(f32::INFINITY),
                        );
                    });
                    ui.add_space(form::ROW_GAP);
                    hs_ui::dialog::button_row(ui, |ui| {
                        let run = if review.what == WriteKind::Delete {
                            form::danger_button(
                                ui,
                                &theme,
                                &format!("{} {}", ph::TRASH, s.t("nosql-delete")),
                            )
                        } else {
                            form::primary_button(
                                ui,
                                &theme,
                                &format!("{} {}", ph::PLAY, s.t("nosql-cql-run")),
                            )
                        };
                        if run.clicked() {
                            go = true;
                        }
                        if ui.button(format!("{} {}", ph::X, s.t("cancel"))).clicked() {
                            close = true;
                        }
                    });
                });
                if go {
                    self.guarded(
                        cx,
                        Cmd::RunReviewed {
                            container: review.container,
                            statement: review.statement,
                            what: review.what,
                        },
                    );
                    self.editing = None;
                    self.inserting = false;
                    close = true;
                }
                if close {
                    keep = None;
                }
            }
            Popup::ConsoleAsk {
                statement,
                class,
                need,
                typed,
            } => {
                use crate::cassandra::console::Class;
                let mut go = false;
                let mut close = false;
                egui::Modal::new(egui::Id::new("nosql-cql-ask")).show(ui.ctx(), |ui| {
                    ui.set_width(560.0);
                    ui.heading(s.t("nosql-cql-review"));
                    ui.add_space(form::ROW_GAP);
                    let body = match class {
                        Class::Write => "nosql-cql-ask-write",
                        Class::Destroy => "nosql-cql-ask-destroy",
                        _ => "nosql-cql-ask-schema",
                    };
                    ui.add(
                        egui::Label::new(s.i18n.t_args(body, &[("env", &self.env_name)])).wrap(),
                    );
                    ui.add_space(form::ROW_GAP);
                    let mut text = statement.clone();
                    form::well(ui, &theme, None, |ui| {
                        ui.add(
                            egui::TextEdit::multiline(&mut text)
                                .code_editor()
                                .interactive(false)
                                .desired_rows(3)
                                .desired_width(f32::INFINITY),
                        );
                    });
                    if let Some(name) = need.as_deref() {
                        ui.add_space(form::ROW_GAP);
                        ui.label(s.i18n.t_args("nosql-cql-type-name", &[("name", name)]));
                        ui.add(form::line_edit(typed));
                    }
                    ui.add_space(form::ROW_GAP);
                    hs_ui::dialog::button_row(ui, |ui| {
                        let allowed = need.as_deref().is_none_or(|n| typed.trim() == n);
                        let label = format!("{} {}", ph::PLAY, s.t("nosql-cql-run"));
                        let run = ui.add_enabled_ui(allowed, |ui| {
                            if *class == Class::Write {
                                form::primary_button(ui, &theme, &label)
                            } else {
                                form::danger_button(ui, &theme, &label)
                            }
                        });
                        if run.inner.clicked() {
                            go = true;
                        }
                        if ui.button(format!("{} {}", ph::X, s.t("cancel"))).clicked() {
                            close = true;
                        }
                    });
                });
                if go {
                    let class = *class;
                    let statement = statement.clone();
                    // The guards again, at the moment it runs.
                    match console_decision(
                        class,
                        self.read_only_profile,
                        self.protected,
                        self.writes_unlocked,
                    ) {
                        Decision::Refuse(key) => {
                            let why = s.i18n.t_args(key, &[("env", &self.env_name)]);
                            self.audit(s).statement_refused(&statement, true, "", &why);
                            cx.toast(ToastLevel::Error, why);
                        }
                        _ => {
                            self.send(Cmd::Console {
                                statement,
                                limit: self.page_limit(),
                                page: None,
                                read: false,
                            });
                            // A schema change: completion and the tree read
                            // it again.
                            if class != Class::Write {
                                if let Some(c) = &mut self.console {
                                    c.schema_changed();
                                }
                                self.send(Cmd::Databases);
                                self.shared.lock().containers.clear();
                            }
                        }
                    }
                    close = true;
                }
                if close {
                    keep = None;
                }
            }
            Popup::DeleteMany { filter, typed } => {
                let bulk = self.shared.lock().bulk.clone();
                let mut go = false;
                let mut close = false;
                let filter = filter.clone();
                egui::Modal::new(egui::Id::new("nosql-delete-many")).show(ui.ctx(), |ui| {
                    ui.set_width(460.0);
                    ui.heading(s.t("nosql-delete-matching"));
                    ui.add_space(6.0);
                    match &bulk {
                        Some(b) => {
                            ui.label(s.i18n.t_args(
                                "nosql-delete-many-body",
                                &[
                                    ("n", &b.matched.to_string()),
                                    (
                                        "container",
                                        &self.container().map(|c| c.display()).unwrap_or_default(),
                                    ),
                                    ("env", &self.env_name),
                                ],
                            ));
                        }
                        None => {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(s.t("nosql-counting"));
                            });
                        }
                    }
                    if self.protected {
                        ui.add_space(8.0);
                        ui.label(s.i18n.t_args("nosql-type-env", &[("env", &self.env_name)]));
                        ui.add(form::line_edit(typed));
                    }
                    ui.add_space(12.0);
                    hs_ui::dialog::button_row(ui, |ui| {
                        let allowed = bulk.as_ref().is_some_and(|b| b.matched > 0)
                            && (!self.protected || typed.as_str() == self.env_name);
                        if ui
                            .add_enabled(
                                allowed,
                                egui::Button::new(format!("{} {}", ph::TRASH, s.t("nosql-delete"))),
                            )
                            .clicked()
                        {
                            go = true;
                        }
                        if ui.button(format!("{} {}", ph::X, s.t("cancel"))).clicked() {
                            close = true;
                        }
                    });
                });
                if go {
                    if let Some(c) = self.container() {
                        self.guarded(
                            cx,
                            Cmd::DeleteMany {
                                container: c,
                                filter,
                                dry_run: false,
                            },
                        );
                    }
                    close = true;
                }
                if close {
                    self.shared.lock().bulk = None;
                    keep = None;
                }
            }
        }
        self.popup = keep;
    }
}

/// The open document's JSON, filling `height` of its column. The editor
/// is as tall as the room it scrolls in: at eight rows it left the rest
/// of the column empty, and a click there reached no editor and took no
/// keyboard (BUG-0151).
fn json_editor(ui: &mut egui::Ui, text: &mut String, height: f32) {
    // A text field is as tall as its rows, so the rows are counted from
    // the room, less the field's own margin.
    let font = egui::TextStyle::Monospace.resolve(ui.style());
    let row = ui.fonts_mut(|f| f.row_height(&font));
    let rows = (((height - 8.0) / row).floor() as usize).max(8);
    egui::ScrollArea::vertical()
        .id_salt("nosql-editor")
        .max_height(height)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add(
                egui::TextEdit::multiline(text)
                    .code_editor()
                    .desired_width(f32::INFINITY)
                    .desired_rows(rows),
            );
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// BUG-0218: a page's rows and text are made once, and again when a
    /// document of it was saved.
    #[test]
    fn a_page_is_laid_out_once() {
        let doc = |n: i64| Document::new(serde_json::json!({ "n": n }), n.to_string(), None);
        let mut docs = Arc::new(vec![doc(1), doc(2)]);
        let mut kept = None;
        let first = Built::keep(&mut kept, &docs, &[]).table().1.as_ptr();
        let again = Built::keep(&mut kept, &docs, &[]);
        assert_eq!(again.table().1.as_ptr(), first);
        let (lines, widest) = again.json();
        assert_eq!(lines.join("\n"), "{\n  \"n\": 1\n},\n{\n  \"n\": 2\n}");
        assert_eq!(*widest, 8);
        Arc::make_mut(&mut docs)[0] = doc(9);
        let after = Built::keep(&mut kept, &docs, &[]);
        assert_eq!(after.table().1[0], ["9"]);
        assert!(after.json().0[1].ends_with('9'));
    }

    /// A click anywhere in the editor's column puts the keyboard in it,
    /// far below the document's last line too (BUG-0151).
    #[test]
    fn a_click_low_in_the_editor_column_takes_the_keyboard() {
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(420.0, 600.0))
            .build_ui_state(
                |ui, text: &mut String| json_editor(ui, text, ui.available_height()),
                "{\n}".to_owned(),
            );
        h.run();
        let low = egui::pos2(200.0, 520.0);
        h.hover_at(low);
        h.run();
        for pressed in [true, false] {
            h.event(egui::Event::PointerButton {
                pos: low,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
            h.run();
        }
        h.event(egui::Event::Text("x".to_owned()));
        h.run();
        assert!(h.state().contains('x'), "typed into {:?}", h.state());
    }

    /// CR-0111: the toolbar's unlock asks first. The click allows
    /// nothing; Allow Writes on the question does; Cancel does not; and
    /// a question that named one environment is dropped when the tab's
    /// environment changes.
    #[test]
    fn the_unlock_asks_before_it_allows_writes() {
        let mut t = NoSqlTool::new(State::default());
        t.follow("PROD".into(), true);
        t.ask_allow_writes();
        assert_eq!(t.allow_ask.asked(), Some("PROD"), "it asks");
        assert!(t.read_only(), "asking allows nothing");
        // Cancel takes the question away and nothing else.
        t.allow_ask.cancel();
        assert!(t.read_only());
        // Allow Writes unlocks.
        t.ask_allow_writes();
        assert!(t.allow_writes_confirmed());
        assert!(!t.read_only());
        // Unlocked, there is nothing to ask.
        t.ask_allow_writes();
        assert_eq!(t.allow_ask.asked(), None);
        // A question that named PROD is dropped when the environment
        // changes under it, and an answer to it allows nothing.
        t.follow("PROD".into(), true);
        t.ask_allow_writes();
        assert_eq!(t.allow_ask.asked(), Some("PROD"));
        t.follow("PROD-SUPPORT".into(), true);
        assert_eq!(t.allow_ask.asked(), None, "it named another environment");
        assert!(!t.allow_writes_confirmed());
        assert!(t.read_only());
        t.ask_allow_writes();
        t.follow(String::new(), false);
        assert_eq!(t.allow_ask.asked(), None);
        assert!(!t.allow_writes_confirmed(), "nothing is locked");
        assert!(!t.writes_unlocked);
        // A read-only profile has no unlock.
        t.follow("PROD".into(), true);
        t.read_only_profile = true;
        t.ask_allow_writes();
        assert_eq!(t.allow_ask.asked(), None);
        assert!(!t.allow_writes_confirmed());
        assert!(t.read_only());
        // And nothing else in the tab unlocks: the one place that does
        // is the question's answer, not the toolbar's click.
        let code = include_str!("ui.rs");
        let code = code.split("#[cfg(test)]").next().unwrap_or(code);
        assert_eq!(code.matches("writes_unlocked = true").count(), 1);
    }

    /// Every kind this activity claims must map to a store it can
    /// actually open, or the sidebar lists a connection that goes
    /// nowhere when clicked.
    #[test]
    fn every_kind_the_tool_lists_is_one_it_can_open() {
        assert_eq!(
            KINDS,
            &[
                "mongodb",
                "couchdb",
                "qdrant",
                "cassandra",
                "dynamodb",
                "elasticsearch"
            ]
        );
        assert_eq!(DESCRIPTOR.id, "nosql");
        // Elasticsearch is no document store: `connect` opens it in the
        // Search tab, and it has no `StoreKind` to open it any other way.
        assert_eq!(SEARCH_KIND, "elasticsearch");
        assert!(
            crate::profile::NoSqlFields {
                kind: SEARCH_KIND.to_string(),
                ..Default::default()
            }
            .store_kind()
            .is_none()
        );
        for k in KINDS.iter().filter(|k| **k != SEARCH_KIND) {
            let f = crate::profile::NoSqlFields {
                kind: (*k).to_string(),
                ..Default::default()
            };
            let store = f.store_kind().unwrap_or_else(|| panic!("{k} has no store"));
            assert_eq!(
                store.connection_kind(),
                *k,
                "the kind and the store must agree about the name"
            );
        }
    }

    /// A Cassandra tab speaks of keyspaces and tables; the other stores
    /// keep their words, and every key is in the bundled locale.
    #[test]
    fn a_cassandra_tab_names_keyspaces_and_the_others_keep_their_words() {
        let en = hs_core::i18n::I18n::load("en");
        let cql = tree_words(Some(StoreKind::Cassandra));
        assert_eq!(en.t(cql.heading), "Keyspaces");
        assert_eq!(en.t(cql.reload), "Reload Keyspaces");
        assert_eq!(en.t(cql.column), "Keyspaces");
        assert!(en.t(cql.pick).contains("table"), "{}", en.t(cql.pick));
        for k in [StoreKind::Mongo, StoreKind::Couch, StoreKind::Qdrant] {
            let w = tree_words(Some(k));
            assert_eq!(en.t(w.reload), "Reload Databases", "{k:?}");
            assert_eq!(en.t(w.column), "Databases", "{k:?}");
            assert_eq!(en.t(w.pick), "Pick a collection in the tree to query it.");
        }
        assert_eq!(tree_words(None), tree_words(Some(StoreKind::Mongo)));
        for w in [cql, tree_words(None)] {
            for key in [
                w.heading,
                w.reload,
                w.reload_tip,
                w.column,
                w.column_tip,
                w.pick,
            ] {
                assert_ne!(en.t(key), key, "{key} is in en.ftl");
            }
        }
    }

    /// Each store's filter box takes its own language; showing Mongo's
    /// example over a Qdrant box is an instruction that does not work.
    #[test]
    fn each_store_shows_its_own_filter_example() {
        use crate::store::StoreKind;
        let mut seen: Vec<&str> = [
            StoreKind::Mongo,
            StoreKind::Couch,
            StoreKind::Qdrant,
            StoreKind::Cassandra,
            StoreKind::Dynamo,
        ]
        .iter()
        .map(|k| k.filter_example())
        .collect();
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(seen.len(), 5, "no two stores share an example");
        assert!(StoreKind::Qdrant.filter_example().contains("must"));
        // Qdrant has neither a projection nor a sort.
        assert!(!StoreKind::Qdrant.has_projection_and_sort());
        assert!(StoreKind::Mongo.has_projection_and_sort());
    }

    /// BUG-0108: a tab that connected before its environment was
    /// protected refuses its writes from the frame the environment is,
    /// the CQL console's TRUNCATE and DROP with them, and Allow Writes
    /// does not survive the change.
    #[test]
    fn a_tab_open_before_its_environment_was_protected_is_guarded_too() {
        let mut t = NoSqlTool::new(State::default());
        t.kind = Some(StoreKind::Cassandra);
        let destroy = |t: &NoSqlTool| {
            console_decision(
                crate::cassandra::console::Class::Destroy,
                t.read_only_profile,
                t.protected,
                t.writes_unlocked,
            )
        };
        assert_eq!(t.write_refusal(), None, "not protected yet");
        assert!(
            t.follow("PROD".into(), true),
            "the session was opened writable: it reconnects"
        );
        assert_eq!(t.write_refusal(), Some("nosql-refused-protected"));
        assert_eq!(destroy(&t), Decision::Refuse("nosql-cql-destroy-protected"));
        t.writes_unlocked = true;
        assert!(t.follow("PROD-SUPPORT".into(), true));
        assert!(!t.writes_unlocked, "Allow Writes named another environment");
        assert_eq!(t.write_refusal(), Some("nosql-refused-protected"));
        assert_eq!(t.env_name, "PROD-SUPPORT");
        assert!(t.follow(String::new(), false));
        assert_eq!(t.write_refusal(), None);
    }

    /// BUG-0155: Allow Writes on Cassandra opens the session again. The
    /// row being typed, the open keyspaces and the picked table come
    /// back; only the unlock's own path reopens this way.
    #[test]
    fn allow_writes_keeps_the_row_being_typed() {
        let mut t = NoSqlTool::new(State::default());
        t.kind = Some(StoreKind::Cassandra);
        t.state.database = Some("hstest".into());
        t.state.container = Some("orders".into());
        t.open_dbs.insert("hstest".into());
        t.editing = Some((
            Document::new(serde_json::json!({}), "", None),
            "{\"customer_id\": 7}".to_string(),
        ));
        t.inserting = true;
        let kept = t.keep_view();
        // What `connect` leaves behind, with the new session's queue.
        assert!(t.editing.is_none() && t.open_dbs.is_empty());
        let (tx, mut rx) = tokio::sync::mpsc::channel(16);
        t.cmd = Some(tx);
        t.restore_view(kept);
        let text = t.editing.as_ref().map(|(_, text)| text.as_str());
        assert_eq!(text, Some("{\"customer_id\": 7}"), "the typed row");
        assert!(t.inserting, "still a new row");
        assert!(t.open_dbs.contains("hstest"), "the keyspace stays open");
        assert!(matches!(
            rx.try_recv(),
            Ok(Cmd::Containers { database }) if database == "hstest"
        ));
        assert!(matches!(
            rx.try_recv(),
            Ok(Cmd::Find { container, .. }) if container.display() == "hstest.orders"
        ));
        let code = include_str!("ui.rs");
        let code = code.split("#[cfg(test)]").next().unwrap_or(code);
        let ask = code
            .split("fn allow_writes_question")
            .nth(1)
            .and_then(|c| c.split("\n    fn ").next())
            .unwrap_or_default();
        assert!(ask.contains("self.reopen_for_writes(s)"));
        assert!(!ask.contains("self.connect(s)"));
    }

    /// Writes are refused on a read-only profile always, and on a
    /// protected environment until the tab's Allow Writes; the review's
    /// Run and the plan before it both ask this (FEAT-0173).
    #[test]
    fn a_protected_environment_refuses_writes_until_unlocked() {
        let mut t = NoSqlTool::new(State::default());
        t.kind = Some(StoreKind::Cassandra);
        assert_eq!(t.write_refusal(), None);
        t.protected = true;
        assert_eq!(t.write_refusal(), Some("nosql-refused-protected"));
        t.writes_unlocked = true;
        assert_eq!(t.write_refusal(), None);
        t.read_only_profile = true;
        assert_eq!(t.write_refusal(), Some("nosql-refused-read-only"));
    }

    /// DynamoDB pages by state and has a projection and a sort: every page is
    /// asked with them.
    #[test]
    fn a_walk_keeps_its_projection_and_its_sort() {
        let mut t = NoSqlTool::new(State::default());
        t.kind = Some(StoreKind::Dynamo);
        t.state.projection = r#"{"total": 1}"#.into();
        t.state.sort = r#"{"day": -1}"#.into();
        t.run_find();
        t.state.sort.clear();
        let q = t.query();
        assert_eq!(q.projection, r#"{"total": 1}"#);
        assert_eq!(q.sort, r#"{"day": -1}"#);
    }

    /// Cassandra pages by state: Next follows the state the page returned,
    /// Previous goes back over the walked pages, a new run starts again,
    /// and nothing of it is in the saved state (FEAT-0173).
    #[test]
    fn a_store_that_pages_by_state_walks_forwards_and_back() {
        let mut t = NoSqlTool::new(State::default());
        t.kind = Some(StoreKind::Cassandra);
        assert_eq!(t.query().page, None);
        let returned = |t: &NoSqlTool, next: Option<Vec<u8>>| {
            t.shared.lock().summary = Some(crate::store::FindSummary {
                next_page: next,
                ..Default::default()
            });
        };
        t.state.filter = "customer_id = 42".into();
        t.run_find();
        returned(&t, Some(vec![1]));
        t.next_page();
        assert_eq!((t.page_no, t.query().page), (2, Some(vec![1])));
        // The boxes edited mid-walk: the walk keeps its own query, since a
        // page state belongs to it; Run starts a new walk.
        t.state.filter = "customer_id = 7".into();
        t.state.limit = 5;
        assert_eq!(t.query().filter, "customer_id = 42");
        assert_eq!(t.query().limit, DEFAULT_LIMIT);
        returned(&t, Some(vec![2]));
        t.next_page();
        assert_eq!((t.page_no, t.query().page), (3, Some(vec![2])));
        // The last page: Next does nothing.
        returned(&t, None);
        t.next_page();
        assert_eq!(t.page_no, 3);
        t.previous_page();
        assert_eq!((t.page_no, t.query().page), (2, Some(vec![1])));
        t.previous_page();
        t.previous_page();
        assert_eq!((t.page_no, t.query().page), (1, None));
        assert_eq!(t.query().skip, 0, "no skip for this store");
        // Bounded: the oldest starts go first.
        for i in 0..(MAX_WALKED + 10) {
            returned(&t, Some(vec![i as u8]));
            t.next_page();
        }
        assert_eq!(t.pages.len(), MAX_WALKED);
        t.run_find();
        assert_eq!((t.page_no, t.query().page), (1, None));
        assert_eq!(t.query().filter, "customer_id = 7");
        assert_eq!(t.query().limit, 5);
        let saved = serde_json::to_string(&t.save_state()).unwrap();
        assert!(!saved.contains("page"), "{saved}");
        // Mongo keeps its skip.
        let mut m = NoSqlTool::new(State::default());
        m.kind = Some(StoreKind::Mongo);
        m.next_page();
        assert_eq!(m.state.skip, DEFAULT_LIMIT);
        m.previous_page();
        assert_eq!(m.state.skip, 0);
    }

    /// The table puts the store's columns first in its order (the key
    /// first), a column's flattened paths kept together (FEAT-0173).
    /// A filter belongs to its table: picking another table brings that
    /// table's own filter (or none), and coming back restores the first.
    /// TRUNCATE and DROP are refused on a protected environment whatever
    /// the tab's toggle says; other writes wait for it; reads always run;
    /// a read-only profile runs only reads.
    #[test]
    fn the_console_guard_follows_the_spec() {
        use crate::cassandra::console::Class;
        let d = console_decision;
        assert_eq!(d(Class::Read, true, true, false), Decision::Run);
        for unlocked in [false, true] {
            assert_eq!(
                d(Class::Destroy, false, true, unlocked),
                Decision::Refuse("nosql-cql-destroy-protected")
            );
        }
        assert_eq!(
            d(Class::Write, false, true, false),
            Decision::Refuse("nosql-refused-protected")
        );
        assert_eq!(d(Class::Write, false, true, true), Decision::Ask);
        assert_eq!(d(Class::Schema, false, false, false), Decision::Ask);
        assert_eq!(d(Class::Destroy, false, false, false), Decision::Ask);
        assert_eq!(
            d(Class::Schema, true, false, false),
            Decision::Refuse("nosql-refused-read-only")
        );
    }

    /// The console is not bound to the table last picked: its line names
    /// the session's keyspace, or nothing (FEAT-0174 fix round).
    #[test]
    fn the_console_names_its_keyspace_not_the_last_table() {
        let mut t = NoSqlTool::new(State::default());
        t.kind = Some(StoreKind::Cassandra);
        t.pick_container("hstest".into(), "orders".into());
        assert_eq!(t.breadcrumb().map(|b| b.0), Some("hstest.orders".into()));
        t.state.tab = Tab::Console;
        assert_eq!(t.breadcrumb(), None);
        t.cql_keyspace = "shop".into();
        assert_eq!(t.breadcrumb().map(|b| b.0), Some("shop".into()));
    }

    #[test]
    fn add_a_translation_travels_as_a_command() {
        let c = translate_command("01HZX5J9K2", "[::1]:9042");
        assert_eq!(
            parse_translate_command(&c),
            Some(("01HZX5J9K2".to_string(), "[::1]:9042".to_string()))
        );
        assert_eq!(parse_translate_command("settings:connection:01HZ"), None);
    }

    /// An import or a copy ends while a document is being typed: the page is
    /// not read again under it, which would close it.
    #[test]
    fn a_transfer_that_ends_keeps_the_document_being_typed() {
        let mut t = NoSqlTool::new(State::default());
        t.pick_container("shop".into(), "orders".into());
        let doc = Document::new(serde_json::json!({"_id": "a"}), "a", None);
        t.editing = Some((doc, "{ half typed".into()));
        t.shared.lock().imported = Some(true);
        t.take_imported();
        assert_eq!(t.editing.as_ref().unwrap().1, "{ half typed");
        assert_eq!(t.shared.lock().imported, None);
    }

    #[test]
    fn a_filter_stays_with_its_table() {
        let mut t = NoSqlTool::new(State::default());
        t.pick_container("shop".into(), "orders_by_customer".into());
        t.state.filter = "status = 'paid'".into();
        t.pick_container("shop".into(), "products".into());
        assert_eq!(t.state.filter, "");
        t.state.filter = "category = 'tools'".into();
        t.pick_container("shop".into(), "all_types".into());
        assert_eq!(t.state.filter, "");
        t.pick_container("shop".into(), "orders_by_customer".into());
        assert_eq!(t.state.filter, "status = 'paid'");
        t.pick_container("shop".into(), "products".into());
        assert_eq!(t.state.filter, "category = 'tools'");
        // Picking the open table again keeps what is typed.
        t.state.filter = "x = 1".into();
        t.pick_container("shop".into(), "products".into());
        assert_eq!(t.state.filter, "x = 1");
    }

    /// An empty page shows the table's header; a page with rows its
    /// flattened paths in the store's order.
    #[test]
    fn an_empty_page_keeps_its_header() {
        let order = vec!["customer_id".to_string(), "order_id".to_string()];
        assert_eq!(result_columns(&[], &order), order);
        let rows = [serde_json::json!({"order_id": "x", "customer_id": 1})];
        assert_eq!(result_columns(&rows, &order), order);
        assert!(result_columns(&[], &[]).is_empty());
    }

    /// Cassandra's status line counts rows, with the plural right.
    #[test]
    fn a_cassandra_page_counts_rows() {
        let en = hs_core::i18n::I18n::load("en");
        let line = |n: &str| en.t_args("nosql-cql-summary", &[("n", n), ("ms", "5")]);
        assert_eq!(line("1"), "1 row · 5 ms");
        assert_eq!(line("50"), "50 rows · 5 ms");
        assert_eq!(line("0"), "0 rows · 5 ms");
        assert_ne!(en.t("nosql-cql-no-rows"), "nosql-cql-no-rows");
        assert_ne!(en.t("nosql-cql-empty-table"), "nosql-cql-empty-table");
        assert_ne!(
            en.t("nosql-cql-allow-filtering-hint"),
            "nosql-cql-allow-filtering-hint"
        );
    }

    #[test]
    fn columns_follow_the_stores_order() {
        let mut cols: Vec<String> = ["c_udt.length_cm", "id", "label", "c_udt.width_cm", "extra"]
            .map(String::from)
            .to_vec();
        order_columns(&mut cols, &["id".into(), "c_udt".into(), "label".into()]);
        assert_eq!(
            cols,
            ["id", "c_udt.length_cm", "c_udt.width_cm", "label", "extra"]
        );
        assert_eq!(top_level("c_udt.width_cm"), "c_udt");
        let mut same = vec!["b".to_string(), "a".to_string()];
        order_columns(&mut same, &[]);
        assert_eq!(same, ["b", "a"]);
    }

    #[test]
    fn a_query_falls_back_to_the_default_page_size() {
        let mut t = NoSqlTool::new(State::default());
        assert_eq!(t.query().limit, DEFAULT_LIMIT);
        t.state.limit = 10;
        t.state.skip = -5;
        let q = t.query();
        assert_eq!(q.limit, 10);
        assert_eq!(q.skip, 0, "a negative skip is nonsense");
    }

    /// FEAT-0207: an index is dropped from the list on screen, so a list
    /// read from one collection is never shown under another.
    #[test]
    fn the_indexes_of_another_collection_are_not_shown() {
        let mut t = NoSqlTool::new(State::default());
        t.pick_container("shop".into(), "orders".into());
        {
            let mut sh = t.shared.lock();
            sh.indexes = Load::Ready(Vec::new());
            sh.indexes_of = Some(ContainerRef::new("shop", "orders"));
        }
        assert_eq!(t.open_indexes(), Load::Ready(Vec::new()));
        t.pick_container("shop".into(), "customers".into());
        assert_eq!(t.open_indexes(), Load::Idle);
    }

    #[test]
    fn a_container_needs_both_a_database_and_a_name() {
        let mut t = NoSqlTool::new(State::default());
        assert!(t.container().is_none());
        t.state.database = Some("shop".into());
        assert!(t.container().is_none());
        t.state.container = Some("orders".into());
        assert_eq!(t.container().unwrap().display(), "shop.orders");
    }

    #[test]
    fn writes_are_refused_while_the_profile_is_read_only() {
        let mut t = NoSqlTool::new(State::default());
        assert!(!t.read_only());
        t.read_only_profile = true;
        assert!(t.read_only());
        t.read_only_profile = false;
        t.protected = true;
        assert!(t.read_only(), "a protected environment locks writes");
        t.writes_unlocked = true;
        assert!(!t.read_only());
    }
}
