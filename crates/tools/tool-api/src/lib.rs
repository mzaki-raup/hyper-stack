//! HyperStack API client (docs/tools/api-client.md): one tab is one request;
//! the sidebar holds the workspace's collections, folders and requests plus
//! the history. Collections are plain JSON files in `<workspace>/api/`,
//! Postman v2.1 collections and environments import and export, scripts
//! run in JavaScript with the `pm` API (`script`), and `{{variables}}`
//! resolve through collection variables, the active HyperStack
//! environment (secrets from the vault at send time) and globals.

pub mod assertions;
pub mod assist;
pub mod client;
pub mod codegen;
mod compare_tab;
pub mod cookies;
mod cookies_tab;
pub mod env_export;
pub mod from_page;
mod gql_tab;
pub mod graphql;
pub mod grpc;
mod grpc_tab;
#[cfg(feature = "testserver")]
pub mod grpc_testserver;
pub mod importers;
pub mod mock;
mod mock_tab;
pub mod model;
pub mod openapi_export;
pub(crate) mod plan;
pub mod postman;
pub mod runbook;
pub mod runner;
mod runner_tab;
pub mod script;
pub mod searcher;
pub mod send;
mod sse;
pub mod tls;
mod ui;
mod undo;
pub mod ws;
mod ws_tab;

use std::borrow::Cow;
use std::path::PathBuf;
use std::sync::Arc;

use hs_core::Services;
use hs_core::events::Event;
use hs_core::tool::{
    Accept, CommandDescriptor, DragItem, HTTP_REQUEST_MIME, OpenRequest, Printable, SavedItem,
    SavedReader, Speakable, ToastLevel, Tool, ToolCategory, ToolContext, ToolDescriptor,
    ToolFactory,
};
use hs_ui::icons::ph;
use hs_ui::theme::Theme;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use hs_ui::tip::TipExt;
use model::{Body, BodyKind, Collection, Globals, HistoryEntry, Item, Kv, PackageLibrary, Request};
use script::{Change, Scope, Scopes, TestResult};
use send::{Exchange, Prepared};

pub static DESCRIPTOR: ToolDescriptor = ToolDescriptor {
    id: "api",
    title_key: "tool-api",
    icon: ph::PAPER_PLANE_TILT,
    category: ToolCategory::Network,
    accepts: &[Accept::Text],
};

/// The API Client's colour in the rail, on its dashboard, on its request
/// tabs and in their header band: one value, which the shell's
/// `activity_colour("api")` reads too, so the two cannot drift.
/// What opens the Cookies tab.
pub(crate) const COOKIES_URI: &str = "api://cookies";

pub const ACTIVITY_COLOUR: egui::Color32 = egui::Color32::from_rgb(0xfb, 0xbf, 0x24);

pub struct ApiFactory;

impl ToolFactory for ApiFactory {
    fn descriptor(&self) -> &ToolDescriptor {
        &DESCRIPTOR
    }
    fn create(&self, services: &Services, restore: Option<serde_json::Value>) -> Box<dyn Tool> {
        let state: State = restore
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        Box::new(ApiTool::new(services, state))
    }
    /// The requests of every collection.
    fn saved_items(&self, s: &Services) -> Option<SavedReader> {
        let dir = s.workspace.read().root().join("api").join("collections");
        Some(Box::new(move || {
            let mut out = Vec::new();
            for c in Collection::load_all(&dir) {
                for (path, r) in c.requests() {
                    out.push(SavedItem {
                        title: format!("{} {}", r.method, r.name),
                        subtitle: std::iter::once(c.name.clone())
                            .chain(path)
                            .collect::<Vec<_>>()
                            .join(" / "),
                        icon: ph::PAPER_PLANE_TILT,
                        like: "request.http",
                        request: OpenRequest::File {
                            uri: format!("api://{}/{}", c.id, r.id),
                            line: None,
                        },
                    });
                }
            }
            out
        }))
    }
}

/// The topic every API tab listens on for "the collections changed".
pub(crate) const COLLECTIONS_CHANGED: &str = "api.collections";

/// Persisted per tab: which saved request is open, or the unsaved draft.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct State {
    collection: Option<String>,
    request_id: Option<String>,
    draft: Option<Request>,
    req_tab: usize,
    resp_tab: usize,
    /// The language a request was last copied as.
    code_lang: codegen::Lang,
    /// What this tab shows: a request (the default), a package library
    /// editor, or a collection's management page.
    mode: TabMode,
    /// The port of this tab's mock server, once it is not the usual one.
    #[serde(skip_serializing_if = "Option::is_none")]
    mock_port: Option<u16>,
}

impl State {
    fn mock_port(&self) -> u16 {
        self.mock_port.unwrap_or(mock::DEFAULT_PORT)
    }
}

/// Where a background text fetch lands (a library's URL import).
pub(crate) type FetchSlot = Arc<Mutex<Option<Result<String, String>>>>;

/// What an import read off the UI thread: a collection in any format the
/// client reads, a Postman environment (its secret keys named so the vault
/// takes them), or neither.
pub(crate) enum ApiAsk {
    /// Where to write this collection's Postman export.
    Export(String),
    /// Where to write this collection, or its folder, as OpenAPI.
    ExportOpenApi {
        collection: String,
        folder: Option<String>,
    },
    /// A collection file to import.
    Import,
    /// An OpenAPI file to serve.
    MockFile,
    /// A run's data file.
    RunData,
    /// Where to write a run's report as a page.
    RunReport,
}

pub(crate) enum ImportDone {
    Collection(Box<Collection>),
    Environment {
        name: String,
        vars: Vec<model::Kv>,
        secret: Vec<String>,
    },
    Failed(String),
}
pub(crate) type ImportSlot = Arc<Mutex<Option<ImportDone>>>;
/// A library file being read off the UI thread: its path and text, or why
/// not (BUG-0164).
pub(crate) type LibraryRead = hs_core::runtime::Offload<Result<(PathBuf, String), String>>;
/// A file written, and what of the collection it could not hold as it is.
pub(crate) struct Exported {
    path: PathBuf,
    left_out: usize,
    merged: usize,
}
pub(crate) type ExportSlot = Arc<Mutex<Option<Result<Exported, String>>>>;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TabMode {
    #[default]
    Request,
    Library(String),
    Manage(String),
    /// The runner of a collection, or of one of its folders.
    Runner {
        collection: String,
        folder: Option<String>,
    },
    /// The cookie jar's manager.
    Cookies,
    /// The mock server of a collection or an OpenAPI file.
    Mock(mock_tab::MockSource),
}

/// The outcome of a send: the exchange or the error, plus what the scripts
/// said, delivered from the background task.
pub struct Outcome {
    pub exchange: Result<Exchange, String>,
    pub prepared: Option<Prepared>,
    pub logs: Vec<String>,
    /// Where each of `logs` names its level, read once when the outcome
    /// is made so the console does not search every line each frame.
    pub log_levels: Vec<Option<hs_ui::loglevel::Span>>,
    pub tests: Vec<TestResult>,
    pub script_error: Option<String>,
    pub changes: Vec<Change>,
    pub scopes: Scopes,
    /// The body as the viewer shows it, read in the task that fetched it
    /// so the frame that takes the response in reads none of it
    /// (BUG-0128). Taken by the viewer; `None` after that and for a send
    /// that failed.
    pub(crate) shown: Option<ui::BodyShown>,
    /// What a GraphQL answer's `errors` say.
    pub(crate) gql_errors: Vec<String>,
}

/// The level each script log line names, for its colour (CR-0077).
fn log_levels(logs: &[String]) -> Vec<Option<hs_ui::loglevel::Span>> {
    logs.iter()
        .map(|l| hs_core::loglevel::level_span(l))
        .collect()
}

type Pending = Arc<Mutex<Option<Outcome>>>;

pub struct ApiTool {
    /// This tab is the activity's home, told by the shell each frame.
    /// `title` and the tab's icon are asked for outside `ui`, where there
    /// is nothing to ask. Owner's requirement, 2026-10-17.
    is_home: bool,
    /// The workspace's name and logo, for the home tab.
    home_name: String,
    pub(crate) state: State,
    /// The request being edited (a copy of the saved one, or a draft).
    pub(crate) request: Request,
    /// The saved version, to show the dirty dot.
    saved: Option<Request>,
    pub(crate) collections: Vec<Collection>,
    pub(crate) globals: Globals,
    /// Where the globals live, and which edition of them this copy is.
    globals_file: PathBuf,
    globals_seen: u64,
    pub(crate) history: Vec<HistoryEntry>,
    /// The workspace's package libraries (`api/libraries/*.json`).
    pub(crate) libraries: Vec<PackageLibrary>,
    /// A URL import in flight for the library tab: the library id and the
    /// slot the runtime fills with the fetched text.
    pub(crate) library_fetch: Option<(String, FetchSlot)>,
    /// A library's Import File being read off the UI thread (BUG-0164):
    /// the library id and the file's path and text, or why not.
    pub(crate) library_reading: Option<(String, LibraryRead)>,
    /// A collection or environment import being read and parsed off the UI
    /// thread; `poll` applies it.
    pub(crate) import_pending: Option<ImportSlot>,
    /// An export being written off the UI thread.
    pub(crate) export_pending: Option<ExportSlot>,
    /// The saved example open under the Examples table.
    pub(crate) example_open: usize,
    /// The file dialog asked for and what it was for; `poll` takes the
    /// answer (BUG-0098).
    pub(crate) file_ask: hs_core::file_dialog::FileAsk<ApiAsk>,
    api_dir: PathBuf,
    pub(crate) filter: String,
    pub(crate) pending: Option<(Pending, tokio::task::AbortHandle)>,
    pub(crate) last: Option<Outcome>,
    /// The socket of a WebSocket request, its conversation and composer.
    pub(crate) ws: ws_tab::WsView,
    /// The Body tab's schema explorer.
    pub(crate) gql: gql_tab::GqlView,
    /// A gRPC request's services (FEAT-0227).
    pub(crate) grpc: grpc_tab::GrpcView,
    pub(crate) body_view: ui::BodyEditor,
    /// A dropped body that waits for the question, because the request has
    /// one already (FEAT-0223).
    body_drop: Option<(String, bool)>,
    pub(crate) resp_view: ui::ResponseView,
    pub(crate) rename: Option<(String, String)>,
    pub(crate) save_to: Option<ui::SaveTo>,
    pub(crate) confirm_send: Option<String>,
    /// A sidebar Delete waiting for its confirmation: the collection id
    /// and, for a folder or request, its id.
    pub(crate) confirm_delete: Option<(String, Option<String>)>,
    /// A package library delete waiting for its confirmation.
    pub(crate) confirm_delete_library: Option<String>,
    /// A history change waiting for its confirmation (CR-0067):
    /// `Some(None)` clears the history, `Some(Some(i))` removes entry `i`.
    pub(crate) confirm_history: Option<Option<usize>>,
    pub(crate) curl_import: Option<String>,
    pub(crate) new_collection: Option<String>,
    pub(crate) show_history: bool,
    pub(crate) sent_title: String,
    /// The request came from a page (FEAT-0257): until it is saved it is
    /// written nowhere, not in the tab's state and not in History.
    from_page: bool,
    /// The value of every vault secret the request in flight refers to,
    /// taken when it was sent: History keeps its URL without them
    /// (BUG-0184).
    sent_secrets: Vec<String>,
    /// Text to copy on the next frame (commands have no `egui::Context`).
    pub(crate) copy_pending: Option<String>,
    /// A toast raised by a UI helper that had no `ToolContext`.
    pub(crate) answers: compare_tab::Answers,
    pub(crate) copy_pending_toast: Option<(ToastLevel, String)>,
    pub(crate) assistant: hs_ui::ai_assistant::AssistantPanel,
    /// What the assistant's context was last built from, so the (long)
    /// context and schema strings are rebuilt only when something changed.
    assistant_key: Option<AssistantKey>,
    /// The category open on a Manage Collection tab.
    pub(crate) manage_page: ui::ManagePage,
    /// A Runner tab's options, run and results.
    pub(crate) runner: runner_tab::RunnerView,
    pub(crate) cookies: cookies_tab::CookiesView,
    /// A Mock tab's routes, server and log.
    pub(crate) mock: mock_tab::MockView,
}

/// Cheap fingerprint of everything the assistant context is built from.
#[derive(PartialEq, Eq, Clone)]
struct AssistantKey {
    request: Request,
    body_version: u64,
    collections: Vec<(String, usize)>,
    last: Option<(u16, u64)>,
    location: String,
}

impl ApiTool {
    /// A tool bound to the workspace's `api/` folder, for tests and hosts
    /// that drive it without a tab.
    pub fn new_in(s: &Services) -> Self {
        Self::new(s, State::default())
    }

    /// The request being edited.
    pub fn request(&self) -> &Request {
        &self.request
    }

    /// The workspace's collections.
    pub fn collections(&self) -> &[Collection] {
        &self.collections
    }

    /// Apply an assistant action block (`hs-api` JSON) as the Apply button
    /// does.
    pub fn apply_assistant_block(
        &mut self,
        block: &str,
        cx: &mut ToolContext,
    ) -> Result<assist::Report, String> {
        let actions = assist::parse(block)?;
        Ok(self.apply_actions(&actions, cx))
    }

    /// Write the globals and let every `{{name}}` in the app see them.
    pub(crate) fn save_globals(&mut self, s: &Services) -> hs_core::storage::Result<()> {
        self.globals.save(&self.globals_file)?;
        self.globals.apply_to(&mut s.environments.write());
        self.globals_seen = hs_core::globals::version();
        Ok(())
    }

    /// Pick up a save made elsewhere - Settings -> Environments, or
    /// another API tab - so this tab's copy never goes stale.
    fn refresh_globals(&mut self) {
        let now = hs_core::globals::version();
        if now != self.globals_seen {
            self.globals = Globals::load(&self.globals_file);
            self.globals_seen = now;
        }
    }

    fn new(s: &Services, state: State) -> Self {
        let api_dir = s.workspace.read().root().join("api");
        let collections = Collection::load_all(&api_dir.join("collections"));
        let globals_file = s.paths.globals_file();
        let globals = Globals::load(&globals_file);
        let history = model::load_history(&api_dir.join("history.jsonl"), 200);
        let mut t = Self {
            is_home: false,
            home_name: String::new(),
            request: Request::default(),
            saved: None,
            collections,
            globals,
            globals_file,
            globals_seen: hs_core::globals::version(),
            history,
            libraries: PackageLibrary::load_all(&api_dir.join("libraries")),
            library_fetch: None,
            library_reading: None,
            import_pending: None,
            export_pending: None,
            example_open: 0,
            file_ask: Default::default(),
            api_dir,
            filter: String::new(),
            pending: None,
            last: None,
            ws: Default::default(),
            gql: Default::default(),
            grpc: Default::default(),
            body_view: ui::BodyEditor::new(s),
            body_drop: None,
            resp_view: ui::ResponseView::new(s),
            rename: None,
            save_to: None,
            confirm_send: None,
            confirm_delete: None,
            confirm_delete_library: None,
            confirm_history: None,
            curl_import: None,
            new_collection: None,
            show_history: false,
            sent_title: String::new(),
            from_page: false,
            sent_secrets: Vec::new(),
            copy_pending: None,
            answers: Default::default(),
            copy_pending_toast: None,
            assistant: hs_ui::ai_assistant::AssistantPanel::default(),
            assistant_key: None,
            manage_page: ui::ManagePage::General,
            runner: Default::default(),
            cookies: Default::default(),
            mock: Default::default(),
            state,
        };
        // Reopen the saved request, else the draft.
        if let (Some(cid), Some(rid)) = (t.state.collection.clone(), t.state.request_id.clone()) {
            if let Some(r) = t
                .collections
                .iter()
                .find(|c| c.id == cid)
                .and_then(|c| c.find(&rid).map(|(r, _)| r.clone()))
            {
                t.saved = Some(r.clone());
                t.request = r;
            } else {
                t.state.collection = None;
                t.state.request_id = None;
            }
        } else if let Some(d) = t.state.draft.clone() {
            t.request = d;
        }
        t.body_view
            .set_text(&t.request.body.text, t.request.body.kind);
        t
    }

    pub(crate) fn collections_dir(&self) -> PathBuf {
        self.api_dir.join("collections")
    }

    pub(crate) fn libraries_dir(&self) -> PathBuf {
        self.api_dir.join("libraries")
    }

    pub(crate) fn reload(&mut self, s: &Services) {
        self.api_dir = s.workspace.read().root().join("api");
        self.collections = Collection::load_all(&self.collections_dir());
        self.libraries = PackageLibrary::load_all(&self.libraries_dir());
        self.refresh_globals();
        self.history = model::load_history(&self.api_dir.join("history.jsonl"), 200);
        self.mock.fresh.set(false);
    }

    pub(crate) fn save_library(&self, id: &str, cx: &mut ToolContext) {
        if let Some(l) = self.libraries.iter().find(|l| l.id == id)
            && let Err(e) = l.save(&self.libraries_dir())
        {
            cx.toast(ToastLevel::Error, e.to_string());
            return;
        }
        self.announce(cx);
    }

    pub(crate) fn delete_library(&mut self, id: &str, cx: &mut ToolContext) {
        let _ = PackageLibrary::delete(&self.libraries_dir(), id);
        self.libraries.retain(|l| l.id != id);
        for c in &mut self.collections {
            c.library_refs.retain(|r| r != id);
        }
        self.announce(cx);
        // Its tab goes with it (BUG-0139).
        cx.actions.push(hs_core::tool::Action::CloseTabsShowing {
            item: library_item(id),
        });
    }

    pub(crate) fn is_dirty(&self) -> bool {
        match &self.saved {
            Some(saved) => *saved != self.request,
            None => !self.request.url.is_empty() || !self.request.body.text.is_empty(),
        }
    }

    /// Open a saved request in this tab.
    pub(crate) fn open_request(&mut self, collection: &str, id: &str) {
        if let Some(r) = self
            .collections
            .iter()
            .find(|c| c.id == collection)
            .and_then(|c| c.find(id).map(|(r, _)| r.clone()))
        {
            self.state.collection = Some(collection.to_string());
            self.state.request_id = Some(id.to_string());
            self.state.draft = None;
            self.saved = Some(r.clone());
            self.body_view.set_text_pretty(&r.body.text, r.body.kind);
            self.request = r;
            self.last = None;
            self.answers = Default::default();
            self.ws = Default::default();
        }
    }

    /// A fresh unsaved request in this tab.
    /// The names already used in one collection folder, so a new or
    /// renamed request can be numbered against them.
    pub(crate) fn sibling_names(&self, collection: &str, folder: Option<&str>) -> Vec<String> {
        self.collections
            .iter()
            .find(|c| c.id == collection)
            .and_then(|c| c.items(folder))
            .map(|items| items.iter().map(|i| i.name().to_string()).collect())
            .unwrap_or_default()
    }

    /// The names beside a request, not counting the request itself, so
    /// renaming it to what it is already called is not a clash.
    pub(crate) fn sibling_names_excluding(&self, collection: &str, id: &str) -> Vec<String> {
        let folder = self
            .collections
            .iter()
            .find(|c| c.id == collection)
            .and_then(|c| c.find(id))
            .and_then(|(_, folders)| folders.last().map(|f| f.id.clone()));
        self.collections
            .iter()
            .find(|c| c.id == collection)
            .and_then(|c| c.items(folder.as_deref()))
            .map(|items| {
                items
                    .iter()
                    .filter(|i| i.id() != id)
                    .map(|i| i.name().to_string())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Where a request made from the sidebar's New Request button should
    /// go: beside the one that is open, else the first collection. `None`
    /// when there are no collections yet and one has to be made first.
    pub(crate) fn home_for_new_request(&self) -> Option<(String, Option<String>)> {
        if let Some(c) = self.state.collection.clone()
            && self.collections.iter().any(|x| x.id == c)
        {
            let folder = self.state.request_id.as_ref().and_then(|id| {
                self.collections
                    .iter()
                    .find(|x| x.id == c)
                    .and_then(|x| x.find(id))
                    .and_then(|(_, folders)| folders.last().map(|f| f.id.clone()))
            });
            return Some((c, folder));
        }
        self.collections.first().map(|c| (c.id.clone(), None))
    }

    /// Whether what is edited here may not be written to disk.
    fn unkept(&self) -> bool {
        self.from_page && self.state.request_id.is_none()
    }

    pub(crate) fn new_request(&mut self) {
        self.state.collection = None;
        self.state.request_id = None;
        self.from_page = false;
        self.saved = None;
        self.request = Request::default();
        self.body_view.set_text("", BodyKind::None);
        self.last = None;
        self.answers = Default::default();
        self.ws = Default::default();
    }

    /// Open the request's WebSocket.
    fn ws_connect(&mut self, s: &Services, scopes: &Scopes) {
        if self.ws.is_live() {
            return;
        }
        // A URL a variable gave its ws:// shows as one from here on.
        self.request.method = model::WS.into();
        let request = self.plan_request();
        match self.plan(&request).prepare_ws(s, scopes) {
            Ok(p) => self.ws.connect(s, p),
            Err(e) => self.ws.fail(e),
        }
    }

    /// Put a dropped value in the request's body and show it.
    fn use_as_body(&mut self, text: &str, json: bool) {
        let kind = if json { BodyKind::Json } else { BodyKind::Text };
        self.request.body.kind = kind;
        self.body_view.set_text_pretty(text, kind);
        self.request.body.text = self.body_view.text();
        self.set_req_tab(2);
    }

    fn body_drop_question(&mut self, ctx: &egui::Context, s: &Services, theme: &Theme) {
        if self.body_drop.is_none() {
            return;
        }
        match hs_ui::dialog::confirm(
            ctx,
            theme,
            "api-body-replace",
            &s.t("api-body-replace-title"),
            &s.t("api-body-replace"),
            &s.t("api-body-replace-ok"),
            &s.t("cancel"),
            true,
        ) {
            hs_ui::dialog::DialogResult::Ok => {
                if let Some((text, json)) = self.body_drop.take() {
                    self.use_as_body(&text, json);
                }
            }
            hs_ui::dialog::DialogResult::Cancel => self.body_drop = None,
            hs_ui::dialog::DialogResult::Open => {}
        }
    }

    /// Whether Send opens a WebSocket: the request says so, or its URL
    /// does once its variables are in.
    fn is_ws(&self, s: &Services, scopes: &Scopes) -> bool {
        self.request.method == model::WS
            || ws::is_ws(&plan::resolve(
                s,
                scopes,
                &self.request.url,
                &mut Vec::new(),
            ))
    }

    /// Whether Send makes a gRPC call: as [`Self::is_ws`].
    fn is_grpc(&self, s: &Services, scopes: &Scopes) -> bool {
        self.request.method == model::GRPC
            || grpc::is_grpc(&plan::resolve(
                s,
                scopes,
                &self.request.url,
                &mut Vec::new(),
            ))
    }

    /// Write every collection's place back, after a drag has moved one.
    pub(crate) fn save_order(&mut self, cx: &mut ToolContext) {
        let dir = self.collections_dir();
        for (i, c) in self.collections.iter_mut().enumerate() {
            c.order = i as i32;
            // Only the place changed: secrets a file has from before stay as
            // they are until the collection itself is saved.
            if let Err(e) = c.save(&dir) {
                cx.toast(hs_core::tool::ToastLevel::Error, e.to_string());
                return;
            }
        }
        self.announce(cx);
    }

    /// Write a collection, its typed secrets moved to the vault first
    /// (BUG-0205). `false` when it was not written; the reason is a toast.
    pub(crate) fn save_collection(&mut self, id: &str, cx: &mut ToolContext) -> bool {
        let dir = self.collections_dir();
        if let Some(c) = self.collections.iter_mut().find(|c| c.id == id) {
            match c.seal(&dir, cx.services.secrets.as_ref()) {
                Ok(0) => {}
                Ok(n) => cx.toast(
                    ToastLevel::Info,
                    cx.services
                        .i18n
                        .t_args("api-secrets-sealed", &[("n", &n.to_string())]),
                ),
                Err(e) => {
                    cx.toast(ToastLevel::Error, seal_error(cx.services, &e));
                    return false;
                }
            }
            if let Err(e) = c.save(&dir) {
                cx.toast(ToastLevel::Error, e.to_string());
                return false;
            }
        }
        self.announce(cx);
        true
    }

    /// Say that the collections on disk changed, so every other API tab
    /// reloads its own copy. Each tab holds the collections it read when it
    /// opened, so a request written from one tab was invisible in another
    /// until the workspace was switched. Owner's report, 2026-10-17.
    pub(crate) fn announce(&self, cx: &mut ToolContext) {
        self.mock.fresh.set(false);
        cx.services.events.publish(hs_core::events::Event::Custom {
            topic: COLLECTIONS_CHANGED.into(),
            // The tab that wrote them already has them; the payload lets it
            // skip the reload rather than re-reading what it just saved.
            payload: cx.tab_id.to_string(),
        });
    }

    /// Save the open request into its collection (or ask where to put it).
    pub(crate) fn save(&mut self, cx: &mut ToolContext) {
        self.request.body.text = self.body_view.text();
        match (self.state.collection.clone(), self.state.request_id.clone()) {
            (Some(cid), Some(rid)) => {
                let req = self.request.clone();
                if let Some(c) = self.collections.iter_mut().find(|c| c.id == cid)
                    && let Some(slot) = c.find_mut(&rid)
                {
                    *slot = req.clone();
                }
                if !self.save_collection(&cid, cx) {
                    return;
                }
                // As it was written: a typed secret is a reference now.
                let written = self
                    .collections
                    .iter()
                    .find(|c| c.id == cid)
                    .and_then(|c| c.find(&rid))
                    .map(|(r, _)| r.clone());
                self.request = written.unwrap_or(req);
                self.saved = Some(self.request.clone());
                cx.toast(ToastLevel::Success, cx.services.t("api-saved"));
            }
            _ => {
                if self.collections.is_empty() {
                    self.new_collection = Some(String::new());
                } else {
                    self.save_to = Some(ui::SaveTo {
                        collection: self.collections[0].id.clone(),
                        folder: None,
                        name: self.request.name.clone(),
                    });
                }
            }
        }
    }

    /// Put the open request into `collection`/`folder` as a new item.
    pub(crate) fn save_as(
        &mut self,
        collection: &str,
        folder: Option<&str>,
        name: &str,
        cx: &mut ToolContext,
    ) {
        self.request.body.text = self.body_view.text();
        let mut req = self.request.clone();
        let label = format!("API: {name}");
        let sealed = match req.auth.typed_secrets().is_empty() {
            true => Ok(()),
            false => req.auth.seal(
                &label,
                cx.services.secrets.as_ref(),
                &mut Default::default(),
            ),
        };
        if let Err(e) = sealed {
            cx.toast(ToastLevel::Error, seal_error(cx.services, &e));
            return;
        }
        req.id = hs_core::new_id();
        req.name = name.to_string();
        let id = req.id.clone();
        if let Some(c) = self.collections.iter_mut().find(|c| c.id == collection)
            && let Some(items) = c.items_mut(folder)
        {
            items.push(Item::Request(req.clone()));
        }
        self.save_collection(collection, cx);
        self.state.collection = Some(collection.to_string());
        self.state.request_id = Some(id);
        self.state.draft = None;
        self.saved = Some(req.clone());
        self.request = req;
        cx.toast(ToastLevel::Success, cx.services.t("api-saved"));
    }

    pub(crate) fn add_collection(&mut self, name: &str, cx: &mut ToolContext) -> String {
        let c = Collection {
            name: unique_name(name, self.collections.iter().map(|c| c.name.clone())),
            ..Default::default()
        };
        let id = c.id.clone();
        self.collections.push(c);
        self.save_collection(&id, cx);
        id
    }

    /// Read and parse an import off the UI thread (a large collection or a
    /// Bruno folder takes a while); `poll` applies the result.
    pub(crate) fn import_postman_file(&mut self, path: &std::path::Path, cx: &mut ToolContext) {
        if self.import_pending.is_some() {
            cx.toast(ToastLevel::Info, cx.services.t("api-import-busy"));
            return;
        }
        let slot: ImportSlot = Arc::new(Mutex::new(None));
        let out = slot.clone();
        let path = path.to_path_buf();
        let waker = cx.services.runtime.waker();
        cx.services.runtime.spawn(async move {
            let done = tokio::task::spawn_blocking(move || {
                // A collection in any format the client reads, or a Postman
                // environment.
                match importers::import_file(&path) {
                    Ok(c) => ImportDone::Collection(Box::new(c)),
                    Err(collection_err) => {
                        let text = match std::fs::read_to_string(&path) {
                            Ok(t) => t,
                            Err(e) => return ImportDone::Failed(e.to_string()),
                        };
                        match postman::import_environment_document(&text) {
                            Ok((name, vars)) => ImportDone::Environment {
                                name,
                                vars,
                                secret: postman::secret_keys(&text),
                            },
                            Err(_) => ImportDone::Failed(collection_err),
                        }
                    }
                }
            })
            .await
            .unwrap_or_else(|e| ImportDone::Failed(e.to_string()));
            *out.lock() = Some(done);
            waker.request_repaint();
        });
        self.import_pending = Some(slot);
    }

    /// Apply what the import task produced.
    fn finish_import(&mut self, done: ImportDone, cx: &mut ToolContext) {
        let s = cx.services;
        match done {
            ImportDone::Collection(c) => {
                let n = c.requests().len();
                let id = c.id.clone();
                self.collections.push(*c);
                self.save_collection(&id, cx);
                cx.toast(
                    ToastLevel::Success,
                    s.i18n
                        .t_args("api-imported-collection", &[("count", &n.to_string())]),
                );
            }
            ImportDone::Environment { name, vars, secret } => {
                {
                    let mut env = hs_core::environments::Environment {
                        name: if name.is_empty() {
                            s.t("api-imported-environment-name")
                        } else {
                            name
                        },
                        ..Default::default()
                    };
                    // Postman marks tokens and passwords `"type": "secret"`;
                    // those go into the vault and the environment keeps
                    // only the reference, like a secret typed in Settings.
                    let mut skipped = 0;
                    for v in vars.iter().filter(|v| v.enabled) {
                        if !v.value.is_empty() && secret.contains(&v.key) {
                            if s.secrets.is_locked() {
                                skipped += 1;
                                continue;
                            }
                            match s.secrets.create(
                                &format!("{}: {}", env.name, v.key),
                                &secrecy::SecretString::from(v.value.clone()),
                            ) {
                                Ok(r) => {
                                    env.variables.insert(v.key.clone(), r.to_string_ref());
                                }
                                Err(_) => skipped += 1,
                            }
                        } else {
                            env.variables.insert(v.key.clone(), v.value.clone());
                        }
                    }
                    if skipped > 0 {
                        cx.toast(
                            ToastLevel::Warning,
                            s.i18n.t_args(
                                "api-imported-secrets-skipped",
                                &[("count", &skipped.to_string())],
                            ),
                        );
                    }
                    let n = env.variables.len();
                    let name = env.name.clone();
                    match s.environments.write().upsert(env) {
                        Ok(()) => {
                            s.events.publish(Event::EnvironmentsChanged);
                            cx.toast(
                                ToastLevel::Success,
                                s.i18n.t_args(
                                    "api-imported-environment",
                                    &[("name", &name), ("count", &n.to_string())],
                                ),
                            );
                        }
                        Err(e) => cx.toast(ToastLevel::Error, e.to_string()),
                    }
                }
            }
            ImportDone::Failed(collection_err) => cx.toast(
                ToastLevel::Error,
                if collection_err == "unknown" {
                    s.t("api-import-unknown")
                } else {
                    collection_err
                },
            ),
        }
    }

    /// The collection this tab is about, whatever the tab shows.
    fn current_collection(&self) -> Option<String> {
        match &self.state.mode {
            TabMode::Manage(c)
            | TabMode::Runner { collection: c, .. }
            | TabMode::Mock(mock_tab::MockSource::Collection(c)) => Some(c.clone()),
            _ => self.state.collection.clone(),
        }
    }

    /// Ask where to put the export, then serialise and write it off the UI
    /// thread; `poll` reports the outcome.
    pub(crate) fn export_postman(&mut self, collection: &str) {
        let Some(c) = self.collections.iter().find(|c| c.id == collection) else {
            return;
        };
        let name = format!(
            "{}.postman_collection.json",
            hs_core::storage::slug(&c.name)
        );
        self.file_ask
            .ask(ApiAsk::Export(collection.to_string()), || {
                hs_core::file_dialog::Dialog::new()
                    .set_file_name(name)
                    .add_filter("Postman collection", &["json"])
                    .save_file()
            });
    }

    /// The export, once its place is picked.
    fn export_postman_to(&mut self, collection: &str, path: PathBuf, cx: &mut ToolContext) {
        let Some(c) = self.collections.iter().find(|c| c.id == collection) else {
            return;
        };
        let c = c.clone();
        self.write_export(cx, move || {
            std::fs::write(&path, postman::export_collection(&c)).map_err(|e| e.to_string())?;
            Ok(Exported {
                path,
                left_out: 0,
                merged: 0,
            })
        });
    }

    /// The collection's OpenAPI export, or one folder's: ask where to.
    pub(crate) fn export_openapi(&mut self, collection: &str, folder: Option<&str>) {
        let Some(c) = self.collections.iter().find(|c| c.id == collection) else {
            return;
        };
        let title = folder.and_then(|f| c.folder_name(f)).unwrap_or(&c.name);
        let name = format!("{}.openapi.yaml", hs_core::storage::slug(title));
        let ask = ApiAsk::ExportOpenApi {
            collection: collection.to_string(),
            folder: folder.map(str::to_string),
        };
        self.file_ask.ask(ask, || {
            hs_core::file_dialog::Dialog::new()
                .set_file_name(name)
                .add_filter("OpenAPI YAML", &["yaml", "yml"])
                .add_filter("OpenAPI JSON", &["json"])
                .save_file()
        });
    }

    /// The OpenAPI export, once its place is picked.
    fn export_openapi_to(
        &mut self,
        collection: &str,
        folder: Option<String>,
        path: PathBuf,
        cx: &mut ToolContext,
    ) {
        let Some(c) = self.collections.iter().find(|c| c.id == collection) else {
            return;
        };
        let c = c.clone();
        self.write_export(cx, move || {
            let e = openapi_export::export(&c, folder.as_deref());
            std::fs::write(&path, e.text(&path)?).map_err(|e| e.to_string())?;
            Ok(Exported {
                path,
                left_out: e.left_out,
                merged: e.merged,
            })
        });
    }

    /// Keep the response on screen with the request (FEAT-0225); Save
    /// writes it, as it does every other field.
    pub(crate) fn save_example(&mut self, s: &Services) {
        let answer = self.last.as_ref().and_then(|o| o.exchange.as_ref().ok());
        let toast = match answer {
            None => (ToastLevel::Info, "api-example-none"),
            Some(ex) => {
                let status = format!("{} {}", ex.status, ex.status_text);
                let name = unique_example_name(status.trim(), &self.request.examples);
                match model::Example::of(&name, ex.status, &ex.headers, &ex.body) {
                    Some(e) => {
                        self.example_open = self.request.examples.len();
                        self.request.examples.push(e);
                        self.set_req_tab(ui::EXAMPLES_TAB);
                        (ToastLevel::Success, "api-example-saved")
                    }
                    None => (ToastLevel::Warning, "api-example-refused"),
                }
            }
        };
        self.copy_pending_toast = Some((toast.0, s.t(toast.1)));
    }

    /// Copy the open request as a curl command, or as code.
    fn copy_request(&mut self, cx: &mut ToolContext, lang: Option<codegen::Lang>) {
        let s = cx.services;
        let mut scopes = self.scopes(s);
        // A WebSocket or gRPC call is not a request these can send.
        if lang.is_some() && (self.is_ws(s, &scopes) || self.is_grpc(s, &scopes)) {
            cx.toast(ToastLevel::Info, s.t("api-code-http-only"));
            return;
        }
        let (mut logs, mut err) = (Vec::new(), None);
        match self.prepare(s, &mut scopes, &mut logs, &mut err) {
            Ok((p, _)) => {
                let (code, said) = match lang {
                    Some(l) => (
                        codegen::generate(l, &p),
                        s.i18n.t_args("api-code-copied", &[("lang", l.name())]),
                    ),
                    None => (send::as_curl(&p), s.t("api-curl-copied")),
                };
                cx.toast(ToastLevel::Success, said);
                self.copy_pending = Some(code);
            }
            Err(e) => cx.toast(ToastLevel::Error, e),
        }
    }

    /// Write an export off the UI thread; `poll` reports the outcome.
    fn write_export(
        &mut self,
        cx: &mut ToolContext,
        write: impl FnOnce() -> Result<Exported, String> + Send + 'static,
    ) {
        let slot: ExportSlot = Arc::new(Mutex::new(None));
        let out = slot.clone();
        let waker = cx.services.runtime.waker();
        cx.services.runtime.spawn(async move {
            let r = tokio::task::spawn_blocking(write)
                .await
                .unwrap_or_else(|e| Err(e.to_string()));
            *out.lock() = Some(r);
            waker.request_repaint();
        });
        self.export_pending = Some(slot);
    }

    /// The open request as it is to be sent: the body editor's text is its
    /// body.
    fn plan_request(&self) -> Request {
        let mut r = self.request.clone();
        r.body.text = self.body_view.text();
        r
    }

    /// `request` with what stands above the open request.
    fn plan<'a>(&'a self, request: &'a Request) -> plan::Plan<'a> {
        let collection = self
            .state
            .collection
            .as_ref()
            .and_then(|cid| self.collections.iter().find(|c| &c.id == cid));
        let folders = match (collection, &self.state.request_id) {
            (Some(c), Some(rid)) => c.find(rid).map(|(_, f)| f).unwrap_or_default(),
            _ => Vec::new(),
        };
        plan::Plan {
            request,
            collection,
            folders,
            saved: self.state.request_id.is_some(),
            libraries: &self.libraries,
        }
    }

    fn scopes(&self, s: &Services) -> Scopes {
        let collection = self
            .state
            .collection
            .as_ref()
            .and_then(|cid| self.collections.iter().find(|c| &c.id == cid));
        plan::scopes(&self.globals, collection, s)
    }

    /// Everything resolved and ready to send, after the pre-request scripts.
    fn prepare(
        &self,
        s: &Services,
        scopes: &mut Scopes,
        logs: &mut Vec<String>,
        script_error: &mut Option<String>,
    ) -> Result<(Prepared, Vec<Change>), String> {
        let request = self.plan_request();
        self.plan(&request).prepare(s, scopes, logs, script_error)
    }

    /// Send the open request (after the protected-environment check).
    pub(crate) fn send(&mut self, cx: &mut ToolContext) {
        let s = cx.services;
        if self.pending.is_some() || self.ws.is_following() {
            return;
        }
        let mut scopes = self.scopes(s);
        if self.is_ws(s, &scopes) {
            self.ws_connect(s, &scopes);
            return;
        }
        if self.is_grpc(s, &scopes) {
            self.grpc_call(s, &scopes);
            return;
        }
        let mut logs = Vec::new();
        let mut script_error = None;
        let prepared = match self.prepare(s, &mut scopes, &mut logs, &mut script_error) {
            Ok(p) => p,
            Err(e) => {
                self.last = Some(Outcome {
                    exchange: Err(e),
                    prepared: None,
                    log_levels: log_levels(&logs),
                    logs,
                    tests: Vec::new(),
                    script_error,
                    changes: Vec::new(),
                    scopes,
                    shown: None,
                    gql_errors: Vec::new(),
                });
                return;
            }
        };
        let (prepared, pre_changes) = prepared;
        let request = self.plan_request();
        let plan = self.plan(&request);
        let (post_code, libs) = plan.post_code();
        let asserts = plan.named_assertions(s, &scopes);
        // The request as written and what stands above it, with the
        // variables as the scripts left them.
        let mut written = vec![serde_json::to_string(&request).unwrap_or_default()];
        written.extend(
            plan.collection
                .map(|c| serde_json::to_string(c).unwrap_or_default()),
        );
        let mut sent_secrets = plan::secret_values_in(s, written, &scopes);
        for typed in plan.effective_auth().typed_secrets() {
            sent_secrets.push(send::urlencode(&typed));
            sent_secrets.push(typed);
        }
        self.sent_secrets = sent_secrets;
        self.apply_changes(s, &pre_changes, cx);
        self.sent_title = format!("{} {}", prepared.method, prepared.url);
        let req_name = self.request.name.clone();
        let gql = self.request.body.kind == BodyKind::GraphQl;
        let pending: Pending = Arc::new(Mutex::new(None));
        let out = pending.clone();
        let waker = s.runtime.waker();
        let p2 = prepared.clone();
        let i18n = s.i18n.clone();
        let talk = Arc::new(Mutex::new(ws::Talk::default()));
        let tell = ws::Tell::new(s, talk.clone());
        let task = s.runtime.spawn(async move {
            let (exchange, stream) = match send::open(&p2, &i18n).await {
                Ok(send::Answer::Whole(ex)) => (Ok(ex), None),
                Ok(send::Answer::Events { head, client, resp }) => (Ok(head), Some((client, resp))),
                Err(e) => (Err(e), None),
            };
            // What the response set, kept for the next start.
            if let Some(jar) = &p2.client.cookies
                && let Err(e) = jar.0.flush()
            {
                tracing::warn!("the cookie jar could not be stored: {e}");
            }
            let mut outcome = Outcome {
                exchange,
                prepared: Some(p2.clone()),
                logs,
                log_levels: Vec::new(),
                tests: Vec::new(),
                script_error,
                changes: Vec::new(),
                scopes: scopes.clone(),
                shown: None,
                gql_errors: Vec::new(),
            };
            // An event stream has no finished answer to test: its head
            // goes to History, and its events to the conversation.
            if let Some((client, resp)) = stream {
                outcome.log_levels = log_levels(&outcome.logs);
                tell.events();
                *out.lock() = Some(outcome);
                sse::follow(resp, &client, &p2, &i18n, &tell).await;
                return;
            }
            if let Ok(ex) = &outcome.exchange {
                let after =
                    plan::after_response(ex, &p2, &req_name, asserts, post_code, libs, scopes)
                        .await;
                outcome.tests = after.tests;
                outcome.logs.extend(after.logs);
                outcome.changes = after.changes;
                outcome.scopes = after.scopes;
                if after.error.is_some() {
                    outcome.script_error = after.error;
                }
            }
            outcome.log_levels = log_levels(&outcome.logs);
            // Read the body for the viewer here, on the blocking pool: it
            // is work in proportion to the body (BUG-0128).
            match std::mem::replace(&mut outcome.exchange, Err(String::new())) {
                Ok(ex) => {
                    let read = tokio::task::spawn_blocking(move || {
                        let shown = ui::BodyShown::of(&ex);
                        let errors = if gql {
                            graphql::errors(&serde_json::from_slice(&ex.body).unwrap_or_default())
                        } else {
                            Vec::new()
                        };
                        (ex, shown, errors)
                    })
                    .await;
                    match read {
                        Ok((ex, shown, errors)) => {
                            outcome.gql_errors = errors;
                            outcome.exchange = Ok(ex);
                            outcome.shown = Some(shown);
                        }
                        Err(e) => outcome.exchange = Err(e.to_string()),
                    }
                }
                // Why the send failed goes back as it was (BUG-0185).
                Err(e) => outcome.exchange = Err(e),
            }
            *out.lock() = Some(outcome);
            waker.request_repaint();
        });
        self.ws.expect(talk, task.abort_handle());
        self.pending = Some((pending, task.abort_handle()));
        self.last = None;
    }

    /// Variable changes from scripts, written where they belong: globals to
    /// `globals.json`, collection variables to the collection, environment
    /// variables to the active HyperStack environment (or globals when
    /// none is active).
    fn apply_changes(&mut self, s: &Services, changes: &[Change], cx: &mut ToolContext) {
        if changes.is_empty() {
            return;
        }
        let mut globals_dirty = false;
        let mut collection_dirty = false;
        let mut env_dirty = false;
        for ch in changes {
            match ch.scope {
                Scope::Local => {}
                Scope::Globals => {
                    match &ch.value {
                        Some(v) => self.globals.set(&ch.key, v),
                        None => self.globals.unset(&ch.key),
                    }
                    globals_dirty = true;
                }
                Scope::Collection => {
                    if let Some(cid) = &self.state.collection
                        && let Some(c) = self.collections.iter_mut().find(|c| &c.id == cid)
                    {
                        match &ch.value {
                            Some(v) => match c.variables.iter_mut().find(|k| k.key == ch.key) {
                                Some(k) => k.value = v.clone(),
                                None => c.variables.push(Kv::new(&ch.key, v)),
                            },
                            None => c.variables.retain(|k| k.key != ch.key),
                        }
                        collection_dirty = true;
                    } else {
                        if let Some(v) = &ch.value {
                            self.globals.set(&ch.key, v);
                        }
                        globals_dirty = true;
                    }
                }
                Scope::Environment => {
                    let active = s.environments.read().active.clone();
                    match active {
                        Some(_) => {
                            let r = match &ch.value {
                                Some(v) => s.environments.write().set_var(None, &ch.key, v),
                                None => s.environments.write().set_var(None, &ch.key, ""),
                            };
                            if let Err(e) = r {
                                cx.toast(ToastLevel::Error, e.to_string());
                            }
                            env_dirty = true;
                        }
                        None => {
                            if let Some(v) = &ch.value {
                                self.globals.set(&ch.key, v);
                            }
                            globals_dirty = true;
                        }
                    }
                }
            }
        }
        if globals_dirty && let Err(e) = self.save_globals(s) {
            cx.toast(ToastLevel::Error, e.to_string());
        }
        if collection_dirty && let Some(cid) = self.state.collection.clone() {
            self.save_collection(&cid, cx);
        }
        if env_dirty {
            s.events.publish(Event::EnvironmentsChanged);
        }
    }

    fn poll(&mut self, cx: &mut ToolContext) {
        match self.file_ask.take_one() {
            Some((ApiAsk::Export(collection), path)) => {
                self.export_postman_to(&collection, path, cx)
            }
            Some((ApiAsk::ExportOpenApi { collection, folder }, path)) => {
                self.export_openapi_to(&collection, folder, path, cx)
            }
            Some((ApiAsk::Import, path)) => self.import_postman_file(&path, cx),
            Some((ApiAsk::MockFile, path)) => {
                self.mock.clear();
                self.state.mode = TabMode::Mock(mock_tab::MockSource::File(path));
            }
            Some((ApiAsk::RunData, path)) => self.runner.read_data(path, cx),
            Some((ApiAsk::RunReport, path)) => self.runner.export(path, cx),
            None => {}
        }
        // An import finished reading and parsing: apply it here, where the
        // vault and the environments are.
        let imported = self.import_pending.as_ref().and_then(|s| s.lock().take());
        if let Some(done) = imported {
            self.import_pending = None;
            self.finish_import(done, cx);
        }
        let exported = self.export_pending.as_ref().and_then(|s| s.lock().take());
        if let Some(r) = exported {
            self.export_pending = None;
            match r {
                Ok(e) => {
                    let i18n = &cx.services.i18n;
                    let path = e.path.display().to_string();
                    let mut text = i18n.t_args("api-exported", &[("path", &path)]);
                    for (key, n) in [
                        ("api-export-left-out", e.left_out),
                        ("api-export-merged", e.merged),
                    ] {
                        if n > 0 {
                            text.push(' ');
                            text.push_str(&i18n.t_args(key, &[("n", &n.to_string())]));
                        }
                    }
                    cx.toast(ToastLevel::Success, text)
                }
                Err(e) => cx.toast(ToastLevel::Error, e),
            }
        }
        // A library's URL import landed: keep the text and the source.
        let fetched = self
            .library_fetch
            .as_ref()
            .and_then(|(id, slot)| slot.lock().take().map(|r| (id.clone(), r)));
        if let Some((id, result)) = fetched {
            self.library_fetch = None;
            match result {
                Ok(text) => {
                    if let Some(l) = self.libraries.iter_mut().find(|l| l.id == id) {
                        l.code = text;
                        l.kind = model::LibraryKind::Uploaded;
                    }
                    self.save_library(&id, cx);
                    cx.toast(ToastLevel::Success, cx.services.t("api-library-imported"));
                }
                Err(e) => cx.toast(ToastLevel::Error, e),
            }
        }
        // A library's file import was read: keep the text and the path.
        let read = self
            .library_reading
            .as_ref()
            .and_then(|(id, w)| w.take().map(|r| (id.clone(), r)));
        if let Some((id, result)) = read {
            self.library_reading = None;
            match result {
                Ok((path, text)) => {
                    if let Some(l) = self.libraries.iter_mut().find(|l| l.id == id) {
                        l.code = text;
                        l.kind = model::LibraryKind::Imported;
                        l.source = path.display().to_string();
                    }
                    self.save_library(&id, cx);
                    cx.toast(ToastLevel::Success, cx.services.t("api-library-imported"));
                }
                Err(e) => cx.toast(ToastLevel::Error, e),
            }
        }
        let done = self.pending.as_ref().and_then(|(p, _)| p.lock().take());
        if let Some(mut outcome) = done {
            self.pending = None;
            let changes = outcome.changes.clone();
            self.apply_changes(cx.services, &changes, cx);
            if let Ok(ex) = &outcome.exchange
                && !self.unkept()
            {
                let entry = HistoryEntry {
                    at: chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
                    method: self.request.method.clone(),
                    // As it was sent, less the vault's values: a key
                    // sent as a query parameter is not kept (BUG-0184).
                    url: outcome
                        .prepared
                        .as_ref()
                        .map(|p| hs_core::secrets::redact(&p.url, &self.sent_secrets))
                        .unwrap_or_default(),
                    status: ex.status,
                    millis: ex.millis,
                    request: {
                        let mut r = self.request.clone();
                        r.body.text = self.body_view.text();
                        r
                    },
                }
                .without_typed();
                // The list here has the entry at once; the file is read
                // and written back on the blocking pool (BUG-0128).
                let path = self.api_dir.join("history.jsonl");
                let stored = entry.clone();
                cx.services
                    .runtime
                    .spawn_blocking(move || model::append_history(&path, &stored, 200));
                self.history.push(entry);
                if self.history.len() > 200 {
                    self.history.remove(0);
                }
            }
            if let Some(shown) = outcome.shown.take() {
                self.resp_view.set(shown);
            }
            if let Ok(ex) = &outcome.exchange {
                self.answers.add(cx.services, ex);
            }
            self.last = Some(outcome);
        }
    }

    pub(crate) fn cancel(&mut self) {
        if let Some((_, abort)) = self.pending.take() {
            abort.abort();
        }
    }
}

impl Tool for ApiTool {
    fn wants_home_tab(&self) -> bool {
        true
    }

    fn home_is_dashboard(&self) -> bool {
        true
    }

    fn descriptor(&self) -> &ToolDescriptor {
        &DESCRIPTOR
    }

    /// Known before the first frame, so the home tab reads as the
    /// workspace even while it has never been opened. The logo needs an
    /// egui context and is loaded in `ui`.
    fn set_home_tab(&mut self, home: bool, services: &Services) {
        self.is_home = home;
        if home {
            self.home_name = services.workspace.read().meta.name.clone();
        }
    }

    /// The collection, the folders the request sits in, and the request
    /// itself under its method.
    ///
    /// No version here: an API client has nothing to report a version
    /// of (owner's decision, 2026-10-27).
    fn header(&self) -> Option<hs_core::tool::ToolHeader> {
        if self.is_home {
            return None;
        }
        let cid = self.state.collection.as_ref()?;
        let c = self.collections.iter().find(|c| &c.id == cid)?;
        // `find` gives the folder chain from the collection down, which
        // is exactly the path the band shows.
        let folders = self
            .state
            .request_id
            .as_ref()
            .and_then(|rid| c.find(rid))
            .map(|(_, fs)| {
                fs.iter()
                    .map(|f| f.name.clone())
                    .collect::<Vec<_>>()
                    .join("/")
            })
            .unwrap_or_default();
        let r = self.request();
        let method = r.method.to_uppercase();
        // Led by the glyph and colour the request's tab wears (ui.md,
        // "The work-pane header wears the tab's mark").
        let h = hs_core::tool::ToolHeader::new(DESCRIPTOR.icon, c.name.clone())
            .icon_hex(hs_ui::theme::to_hex(ACTIVITY_COLOUR))
            .plain(folders);
        // The method keeps the colour the sidebar gives it - green GET,
        // red DELETE - because that colour is part of what it says. Only
        // the method: the request's own name stays in the ordinary text
        // colour, light on a dark theme and dark on a light one (owner's
        // requirement, 2026-10-27). A method the sidebar does not colour
        // (HEAD, OPTIONS, TRACE) takes the band's ordinary one.
        Some(match crate::ui::method_rgb(&method) {
            Some(c) => h.tinted_prefix("", method, hs_ui::theme::to_hex(c), r.name.clone()),
            None => h.plain(format!("{method} {}", r.name)),
        })
    }

    fn title(&self) -> Cow<'_, str> {
        // The home tab is the workspace's, not a request's.
        if self.is_home {
            return if self.home_name.is_empty() {
                Cow::Borrowed("API Client")
            } else {
                Cow::Borrowed(&self.home_name)
            };
        }
        match &self.state.mode {
            TabMode::Library(id) => {
                return self
                    .libraries
                    .iter()
                    .find(|l| &l.id == id)
                    .map(|l| Cow::Owned(l.name.clone()))
                    .unwrap_or(Cow::Borrowed("Library"));
            }
            TabMode::Manage(cid) => {
                return self
                    .collections
                    .iter()
                    .find(|c| &c.id == cid)
                    .map(|c| Cow::Owned(format!("Manage Collection - {}", c.name)))
                    .unwrap_or(Cow::Borrowed("Manage Collection"));
            }
            TabMode::Runner { collection, .. } => {
                return self
                    .collections
                    .iter()
                    .find(|c| &c.id == collection)
                    .map(|c| Cow::Owned(format!("Run - {}", c.name)))
                    .unwrap_or(Cow::Borrowed("Run Collection"));
            }
            TabMode::Cookies => return Cow::Borrowed("Cookies"),
            TabMode::Mock(source) => return Cow::Owned(mock_tab::title(self, source)),
            TabMode::Request => {}
        }
        if self.request.name.is_empty() {
            Cow::Borrowed("Request")
        } else {
            Cow::Borrowed(&self.request.name)
        }
    }

    /// The method, in the colour it is shown in everywhere else, so a
    /// strip of request tabs can be read by colour. A method with no
    /// colour of its own is left to the tab's own text colour.
    fn tab_title_prefix(&self) -> Option<(String, egui::Color32)> {
        // No method on the home tab, a library or a management page: none
        // of them holds a request (owner's report, 2026-10-22).
        if self.is_home || self.state.mode != TabMode::Request {
            return None;
        }
        let colour = ui::method_rgb(&self.request.method)?;
        Some((self.request.method.clone(), colour))
    }

    /// The workspace's logo on the home tab, so it reads as the project's
    /// API client rather than as another request. The shell loads it when
    /// the workspace changes; this tab used to read the file on every
    /// frame it was drawn (CR-0043).
    fn tab_wears_workspace_logo(&self) -> bool {
        self.is_home
    }

    fn tab_icon(&self) -> Option<&'static str> {
        if self.is_home {
            return Some(hs_ui::icons::WORKSPACE);
        }
        match self.state.mode {
            TabMode::Manage(_) => Some(hs_ui::icons::ph::GEAR_SIX),
            TabMode::Library(_) => Some(hs_ui::icons::ph::PACKAGE),
            TabMode::Runner { .. } => Some(hs_ui::icons::ph::PLAY),
            TabMode::Cookies => Some(hs_ui::icons::ph::COOKIE),
            TabMode::Mock(_) => Some(mock_tab::ICON),
            TabMode::Request => None,
        }
    }

    /// A library tab wears its row's colour (CR-0048).
    fn tab_icon_colour(&self) -> Option<egui::Color32> {
        if self.is_home {
            return None;
        }
        match &self.state.mode {
            TabMode::Library(id) => self
                .libraries
                .iter()
                .find(|l| &l.id == id)
                .and_then(|l| library_icon(l.kind).brand()),
            // A request tab wears the API Client's own colour, as its rail
            // entry does; the method keeps its colour in the title prefix.
            // Every other API tab (a request, a collection's Manage page,
            // …) wears the API Client's own colour, as its rail entry does;
            // a request's method keeps its colour in the title prefix
            // (owner, 2026-11-07).
            _ => Some(ACTIVITY_COLOUR),
        }
    }

    fn dirty(&self) -> bool {
        self.is_dirty()
    }

    fn ui(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        self.refresh_globals();
        self.poll(cx);
        let theme = Theme::from_settings(&cx.services.settings.read().appearance);
        // `title` and the tab's icon are asked for outside `ui`, where
        // nothing says which tab this is; remember it while we are told.
        self.is_home = cx.is_home;
        if cx.is_home {
            self.home_name = cx.services.workspace.read().meta.name.clone();
            ui::home(self, ui, cx, &theme);
            return;
        }
        match self.state.mode.clone() {
            TabMode::Library(id) => {
                ui::library_tab(self, &id, ui, cx, &theme);
                return;
            }
            TabMode::Manage(cid) => {
                ui::manage_tab(self, &cid, ui, cx, &theme);
                return;
            }
            TabMode::Runner { collection, folder } => {
                runner_tab::show(self, &collection, folder.as_deref(), ui, cx, &theme);
                return;
            }
            TabMode::Cookies => {
                cookies_tab::show(self, ui, cx, &theme);
                return;
            }
            TabMode::Mock(source) => {
                mock_tab::show(self, &source, ui, cx, &theme);
                return;
            }
            TabMode::Request => {}
        }
        // The shared split, like every other tool: the column shrinks to
        // keep room for the request and steps aside in a narrow window.
        let (mut main_ui, panel) =
            hs_ui::ai_assistant::split_for_assistant(ui, self.assistant.open);
        ui::main(self, &mut main_ui, cx, &theme);
        self.body_drop_question(main_ui.ctx(), cx.services, &theme);
        if let Some(panel) = panel {
            let s = cx.services;
            let location = match (&self.state.collection, &self.state.request_id) {
                (Some(cid), Some(_)) => self
                    .collections
                    .iter()
                    .find(|c| &c.id == cid)
                    .map(|c| format!("in collection \"{}\"", c.name))
                    .unwrap_or_else(|| "unsaved".into()),
                _ => "unsaved".into(),
            };
            let key = AssistantKey {
                request: self.request.clone(),
                body_version: self.body_view.version(),
                collections: self
                    .collections
                    .iter()
                    .map(|c| (c.name.clone(), c.request_count()))
                    .collect(),
                last: self.last.as_ref().and_then(|o| match &o.exchange {
                    Ok(ex) => Some((ex.status, ex.millis)),
                    Err(_) => None,
                }),
                location,
            };
            if self.assistant_key.as_ref() != Some(&key) {
                let mut context = format!(
                    "Request: {} {}\nHeaders: {}\nBody ({:?}):\n{}",
                    self.request.method,
                    self.request.url,
                    self.request
                        .headers
                        .iter()
                        .filter(|h| h.enabled)
                        .map(|h| format!("{}: {}", h.key, h.value))
                        .collect::<Vec<_>>()
                        .join(", "),
                    self.request.body.kind,
                    self.body_view.text()
                );
                if let Some(Outcome {
                    exchange: Ok(ex),
                    tests,
                    script_error,
                    ..
                }) = &self.last
                {
                    // 4000 characters are at most 16,000 bytes: the rest
                    // of a large body is not read for them.
                    let head = &ex.body[..ex.body.len().min(16_000)];
                    let body = String::from_utf8_lossy(head);
                    let shown: String = body.chars().take(4000).collect();
                    context.push_str(&format!(
                        "\n\nLast response: {} {} in {} ms\n{}\nTests: {} passed / {}\nScript error: {}",
                        ex.status,
                        ex.status_text,
                        ex.millis,
                        shown,
                        tests.iter().filter(|t| t.passed).count(),
                        tests.len(),
                        script_error.clone().unwrap_or_else(|| "none".into())
                    ));
                }
                self.assistant
                    .set_context("API request and response", context);
                self.assistant.extra_system =
                    assist::system_prompt(&self.collections, &self.request, &key.location);
                self.assistant.action_lang = Some(assist::LANG.to_string());
                self.assistant_key = Some(key);
            }
            if self.assistant.quick_actions.is_empty() {
                self.assistant.quick_actions =
                    hs_ui::ai_assistant::QuickAction::for_activity(s, "api");
            }
            let mut child = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(panel)
                    .layout(egui::Layout::top_down(egui::Align::Min)),
            );
            child.set_clip_rect(panel.intersect(ui.clip_rect()));
            egui::Frame::new()
                .fill(theme.panel_bg)
                .stroke(egui::Stroke::new(1.0, theme.border))
                .show(&mut child, |ui| {
                    ui.set_min_width(260.0);
                    self.assistant.can_insert = true;
                    let mut out = self.assistant.ui(ui, s, &theme, "API client");
                    let is_action = out.use_block_lang.eq_ignore_ascii_case(assist::LANG);
                    if let Some(block) = out.use_block.take_if(|_| is_action) {
                        // An action block: edit the request and collections
                        // as the user would by hand (never sends).
                        match assist::parse(&block) {
                            Ok(actions) => {
                                let rep = self.apply_actions(&actions, cx);
                                let (level, text) = assist::summary(cx, &rep);
                                cx.toast(level, text);
                                self.assistant_key = None;
                            }
                            Err(e) => cx.toast(ToastLevel::Error, e),
                        }
                    } else if let Some(block) = out.use_block {
                        // Into what the user is editing: a script tab takes
                        // the block as script, anything else as the body.
                        match self.state.req_tab {
                            4 => {
                                let target = &mut self.request.post_script;
                                if !target.is_empty() && !target.ends_with('\n') {
                                    target.push('\n');
                                }
                                target.push_str(&block);
                            }
                            _ => {
                                let kind = if block.trim_start().starts_with('{')
                                    || block.trim_start().starts_with('[')
                                {
                                    BodyKind::Json
                                } else {
                                    BodyKind::Text
                                };
                                if self.request.body.kind == BodyKind::None {
                                    self.request.body.kind = kind;
                                }
                                self.body_view
                                    .set_text_pretty(&block, self.request.body.kind);
                                self.state.req_tab = 2;
                            }
                        }
                    }
                });
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        let s = cx.services;
        let theme = hs_ui::theme::Theme::from_settings(&s.settings.read().appearance);
        hs_ui::toolbar::hard_right(ui, |ui| {
            // The assistant is the same control in every tool, so it sits in
            // the same place: hard right of the toolbar.
            if hs_ui::toolbar::btn(ui, &theme, ph::SPARKLE, &s.t("ai-assistant"))
                .tip(s.t("ai-shared-button-tip"))
                .clicked()
            {
                self.assistant.toggle("API client");
            }
        });
    }

    fn sidebar(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) -> bool {
        let theme = Theme::from_settings(&cx.services.settings.read().appearance);
        ui::sidebar(self, ui, cx, &theme);
        true
    }

    fn commands(&self) -> Vec<CommandDescriptor> {
        let c = |id: &str, title: &str, sc: Option<&str>| CommandDescriptor {
            id: id.into(),
            title: title.into(),
            shortcut_action: sc.map(str::to_string),
        };
        vec![
            c("api.send", "API: Send Request", Some("run.alt")),
            c("file.save", "API: Save Request", Some("file.save")),
            c("api.new", "API: New Request", None),
            c("api.new_ws", "API: New WebSocket Request", None),
            c("api.new_grpc", "API: New gRPC Request", None),
            c("api.grpc_services", "API: Load gRPC Services", None),
            c("api.grpc_fill", "API: Fill gRPC Example Message", None),
            c("api.grpc_cancel", "API: Cancel gRPC Call", None),
            c("api.ws_disconnect", "API: Disconnect WebSocket", None),
            c("api.sse_stop", "API: Stop Event Stream", None),
            c("api.fetch_schema", "API: Fetch GraphQL Schema", None),
            c(
                "api.import",
                "API: Import Postman Collection or Environment…",
                None,
            ),
            c("api.curl", "API: Import curl Command…", None),
            c(
                "api.compare_response",
                "API: Compare Response",
                Some("api.compare_response"),
            ),
            c("api.copy_curl", "API: Copy as curl", None),
            c("api.copy_java", "API: Copy as Java", None),
            c("api.copy_javascript", "API: Copy as JavaScript", None),
            c("api.copy_python", "API: Copy as Python", None),
            c("api.copy_go", "API: Copy as Go", None),
            c(
                "api.copy_code",
                "API: Copy as Code Again",
                Some("api.copy_code"),
            ),
            c(
                "api.run_collection",
                "API: Run Collection",
                Some("api.run_collection"),
            ),
            c(
                "api.export_openapi",
                "API: Export Collection as OpenAPI…",
                Some("api.export_openapi"),
            ),
            c(
                "api.save_example",
                "API: Save Response as Example",
                Some("api.save_example"),
            ),
            c("api.mock", "API: Mock Server", Some("api.mock")),
            c(
                "api.mock_toggle",
                "API: Start or Stop the Mock Server",
                Some("api.mock_toggle"),
            ),
            c("api.cookies", "API: Manage Cookies", None),
            c("api.ai", "AI: Toggle Assistant", None),
        ]
    }

    fn run_command(&mut self, id: &str, cx: &mut ToolContext) -> bool {
        if let Some(token) = id.strip_prefix("api.undo:") {
            ui::undo_delete(self, token, cx);
            return true;
        }
        match id {
            "api.send" => {
                self.request_send(cx);
                true
            }
            "file.save" => {
                self.save(cx);
                true
            }
            "api.new" => {
                self.new_request();
                true
            }
            "api.new_ws" => {
                self.new_request();
                self.request.method = model::WS.into();
                self.request.url = "wss://".into();
                true
            }
            "api.new_grpc" => {
                self.new_request();
                self.request.method = model::GRPC.into();
                self.request.url = "grpcs://".into();
                true
            }
            "api.grpc_services" | "api.grpc_fill" if self.request.method != model::GRPC => {
                cx.toast(ToastLevel::Info, cx.services.t("api-grpc-open-first"));
                true
            }
            "api.grpc_services" => {
                self.load_services(cx.services);
                true
            }
            "api.grpc_fill" => {
                self.grpc_fill(cx.services);
                true
            }
            "api.grpc_cancel" => {
                if self.ws.is_calling() {
                    self.ws.disconnect();
                }
                true
            }
            "api.ws_disconnect" => {
                if self.ws.is_live() {
                    self.ws.disconnect();
                }
                true
            }
            "api.fetch_schema" => {
                if self.request.body.kind == BodyKind::GraphQl {
                    self.set_req_tab(2);
                    self.fetch_schema(cx.services);
                }
                true
            }
            "api.sse_stop" => {
                if self.ws.is_following() {
                    self.ws.disconnect();
                }
                true
            }
            "api.import" => {
                self.file_ask.ask(ApiAsk::Import, || {
                    hs_core::file_dialog::Dialog::new()
                        .add_filter("Postman JSON", &["json"])
                        .pick_file()
                });
                true
            }
            "api.curl" => {
                self.curl_import = Some(String::new());
                true
            }
            "api.ai" => {
                self.assistant.toggle("API client");
                true
            }
            "api.cookies" => {
                cx.open(
                    "api",
                    Some(OpenRequest::File {
                        uri: COOKIES_URI.to_string(),
                        line: None,
                    }),
                );
                true
            }
            "api.mock" => {
                let source = match self.current_collection() {
                    Some(c) => mock_tab::MockSource::Collection(c),
                    None => mock_tab::MockSource::None,
                };
                cx.open(
                    "api",
                    Some(OpenRequest::File {
                        uri: source.uri(),
                        line: None,
                    }),
                );
                true
            }
            "api.mock_toggle" => {
                match self.state.mode {
                    TabMode::Mock(_) => mock_tab::toggle(self, cx),
                    _ => cx.toast(ToastLevel::Info, cx.services.t("api-mock-open-first")),
                }
                true
            }
            "api.export_openapi" => {
                match self.current_collection() {
                    Some(c) => self.export_openapi(&c, None),
                    None => cx.toast(ToastLevel::Info, cx.services.t("api-export-pick")),
                }
                true
            }
            "api.save_example" => {
                self.save_example(cx.services);
                true
            }
            "api.run_collection" => {
                match self.current_collection() {
                    Some(c) => cx.open(
                        "api",
                        Some(OpenRequest::File {
                            uri: run_uri(&c, None),
                            line: None,
                        }),
                    ),
                    None => cx.toast(ToastLevel::Info, cx.services.t("api-run-none")),
                }
                true
            }
            "api.copy_curl" => {
                self.copy_request(cx, None);
                true
            }
            "api.compare_response" => {
                if self.last.is_some() {
                    self.state.resp_tab = ui::COMPARE_TAB;
                } else {
                    cx.toast(ToastLevel::Info, cx.services.t("api-response-empty"));
                }
                true
            }
            "api.copy_code" => {
                self.copy_request(cx, Some(self.state.code_lang));
                true
            }
            id => match codegen::Lang::ALL.into_iter().find(|l| l.command() == id) {
                Some(lang) => {
                    self.state.code_lang = lang;
                    self.copy_request(cx, Some(lang));
                    true
                }
                None => false,
            },
        }
    }

    /// The request, collection or library this tab shows, so deleting it
    /// closes the tab; a collection's key holds its requests' (BUG-0139).
    fn saved_item(&self) -> Option<String> {
        match &self.state.mode {
            TabMode::Library(id) => Some(library_item(id)),
            TabMode::Manage(cid) => Some(collection_item(cid)),
            TabMode::Runner { collection, .. } => Some(collection_item(collection)),
            TabMode::Mock(mock_tab::MockSource::Collection(c)) => Some(collection_item(c)),
            TabMode::Cookies | TabMode::Mock(_) => None,
            TabMode::Request => match (&self.state.collection, &self.state.request_id) {
                (Some(c), Some(r)) => Some(request_item(c, r)),
                _ => None,
            },
        }
    }

    fn current_uri(&self) -> Option<String> {
        match &self.state.mode {
            TabMode::Library(id) => return Some(format!("api://library/{id}")),
            TabMode::Manage(cid) => return Some(format!("api://manage/{cid}")),
            TabMode::Runner { collection, folder } => {
                return Some(run_uri(collection, folder.as_deref()));
            }
            TabMode::Cookies => return Some(COOKIES_URI.to_string()),
            TabMode::Mock(source) => return Some(source.uri()),
            TabMode::Request => {}
        }
        match (&self.state.collection, &self.state.request_id) {
            (Some(c), Some(r)) => Some(format!("api://{c}/{r}")),
            _ => None,
        }
    }

    fn uri_affinity(&self, uri: &str) -> Option<u8> {
        if !uri.starts_with("api://") || self.state.mode != TabMode::Request {
            return None;
        }
        // One tab per request: a tab that already holds one keeps it, and
        // the shell opens another. A tab with nothing open takes the
        // request rather than leaving a blank tab behind. The exact URI is
        // matched before affinity is asked, so reopening a request focuses
        // the tab that has it. Owner's requirement, 2026-10-17.
        (self.state.request_id.is_none() && !self.is_dirty()).then_some(50)
    }

    /// A result becomes the body of an ordinary request; a GraphQL one's
    /// body is its query, and a WebSocket has none.
    fn drop_hint(&self, item: &DragItem, services: &Services) -> Option<String> {
        let takes = matches!(item, DragItem::Text { .. })
            && self.state.mode == TabMode::Request
            && self.request.body.kind != BodyKind::GraphQl
            && !self.is_ws(services, &self.scopes(services));
        takes.then(|| services.t("drop-body-hint"))
    }

    fn take_drop(&mut self, item: DragItem, _cx: &mut ToolContext) {
        let DragItem::Text { body, json } = item else {
            return;
        };
        if self.request.body.kind == BodyKind::None || self.body_view.text().trim().is_empty() {
            self.use_as_body(&body, json);
        } else {
            self.body_drop = Some((body, json));
        }
    }

    fn open(&mut self, item: OpenRequest, cx: &mut ToolContext) -> bool {
        match item {
            OpenRequest::File { uri, .. } if uri.starts_with("api://") => {
                let rest = &uri[6..];
                // A library editor or a collection's management page takes
                // the whole tab; ids are ulids, so these words cannot be
                // mistaken for a collection id.
                if rest == "cookies" {
                    self.state.mode = TabMode::Cookies;
                    return true;
                }
                if let Some(source) = mock_tab::MockSource::of(rest) {
                    self.mock.clear();
                    self.state.mode = TabMode::Mock(source);
                    return true;
                }
                if let Some(id) = rest.strip_prefix("library/") {
                    self.state.mode = TabMode::Library(id.to_string());
                    return true;
                }
                if let Some(cid) = rest.strip_prefix("manage/") {
                    self.state.mode = TabMode::Manage(cid.to_string());
                    return true;
                }
                if let Some(what) = rest.strip_prefix("run/") {
                    let (collection, folder) = match what.split_once('/') {
                        Some((c, f)) => (c.to_string(), Some(f.to_string())),
                        None => (what.to_string(), None),
                    };
                    self.state.mode = TabMode::Runner { collection, folder };
                    return true;
                }
                if let Some((c, r)) = rest.split_once('/') {
                    let (c, r) = (c.to_string(), r.to_string());
                    self.open_request(&c, &r);
                    return true;
                }
                false
            }
            OpenRequest::Text { mime, body } if mime == HTTP_REQUEST_MIME => {
                let Ok(r) = serde_json::from_str(&body) else {
                    return false;
                };
                let p = from_page::read(r);
                self.state.mode = TabMode::Request;
                self.new_request();
                self.from_page = true;
                self.request = p.request;
                self.body_view.set_text(&p.body, self.request.body.kind);
                let s = cx.services;
                if p.left_out.is_empty() {
                    cx.toast(ToastLevel::Info, s.t("api-from-page"));
                } else {
                    let names = p.left_out.join(", ");
                    let text = s.i18n.t_args("api-from-page-less", &[("names", &names)]);
                    cx.toast(ToastLevel::Info, text);
                }
                true
            }
            OpenRequest::Text { body, .. } => {
                if let Some((m, u, h, b)) = send::parse_curl(&body) {
                    self.new_request();
                    self.request.method = m;
                    self.request.url = u;
                    self.request.headers = h.into_iter().map(|(k, v)| Kv::new(&k, &v)).collect();
                    if let Some(b) = b {
                        self.request.body.kind = if b.trim_start().starts_with('{') {
                            BodyKind::Json
                        } else {
                            BodyKind::Text
                        };
                        self.body_view.set_text_pretty(&b, self.request.body.kind);
                    }
                    true
                } else {
                    let _ = cx;
                    false
                }
            }
            _ => false,
        }
    }

    /// Duplicating an API tab makes a second *request*, not a second
    /// window onto the one request: a numbered copy beside the original,
    /// in the same collection and folder, which the new tab then opens.
    /// Owner's requirement, 2026-10-17.
    fn duplicate_state(&mut self, cx: &mut ToolContext) -> serde_json::Value {
        let here = self
            .state
            .collection
            .clone()
            .zip(self.state.request_id.clone());
        let Some((collection, id)) = here else {
            // An unsaved draft has nothing to copy beside; the new tab
            // gets the same draft, which is what the default would do.
            return self.save_state();
        };
        let found = self
            .collections
            .iter()
            .find(|x| x.id == collection)
            .and_then(|x| {
                x.find(&id)
                    .map(|(r, folders)| (r.clone(), folders.last().map(|f| f.id.clone())))
            });
        let Some((mut copy, folder)) = found else {
            return self.save_state();
        };
        copy.id = hs_core::new_id();
        let mut new_id = None;
        if let Some(col) = self.collections.iter_mut().find(|x| x.id == collection)
            && let Some(items) = col.items_mut(folder.as_deref())
        {
            let taken: Vec<String> = items.iter().map(|i| i.name().to_string()).collect();
            copy.name = crate::model::next_copy_name(&copy.name, &taken);
            new_id = Some(copy.id.clone());
            items.push(Item::Request(copy));
        }
        let Some(new_id) = new_id else {
            return self.save_state();
        };
        self.save_collection(&collection, cx);
        let st = State {
            collection: Some(collection),
            request_id: Some(new_id),
            draft: None,
            req_tab: self.state.req_tab,
            resp_tab: self.state.resp_tab,
            code_lang: self.state.code_lang,
            mode: TabMode::Request,
            mock_port: None,
        };
        serde_json::to_value(st).unwrap_or(serde_json::Value::Null)
    }

    fn save_state(&self) -> serde_json::Value {
        let mut st = self.state.clone();
        if self.unkept() {
            st.draft = None;
        } else if st.request_id.is_none() {
            let mut d = self.request.clone();
            d.body.text = self.body_view.text();
            d.auth = d.auth.without_typed();
            st.draft = Some(d);
        }
        serde_json::to_value(st).unwrap_or(serde_json::Value::Null)
    }

    fn on_event(&mut self, ev: &Event, cx: &mut ToolContext) {
        match ev {
            Event::WorkspaceSwitched { .. } => self.reload(cx.services),
            Event::Custom { topic, payload } if topic == COLLECTIONS_CHANGED => {
                if payload == &cx.tab_id.to_string() {
                    return;
                }
                // Only the collections: the request being edited in this
                // tab is this tab's business and must not be replaced.
                self.collections = Collection::load_all(&self.collections_dir());
                self.mock.fresh.set(false);
                // And the package libraries, or a library made or renamed in
                // another tab is missing from this tab's sidebar (BUG-0113).
                let editing = match &self.state.mode {
                    TabMode::Library(id) => Some(id.as_str()),
                    _ => None,
                };
                self.libraries = libraries_after_change(
                    PackageLibrary::load_all(&self.libraries_dir()),
                    &self.libraries,
                    editing,
                );
            }
            _ => {}
        }
    }

    fn speakable(&self) -> Vec<Speakable> {
        let mut out = Vec::new();
        if let Some(a) = self.assistant.last_answer() {
            out.push(Speakable::new("Assistant's last answer", a));
        }
        if let Some(Outcome {
            exchange: Ok(ex), ..
        }) = &self.last
        {
            let body = String::from_utf8_lossy(&ex.body);
            if !body.trim().is_empty() {
                out.push(Speakable::new("Response body", body.into_owned()));
            }
        }
        out
    }

    fn printable(&self) -> Option<Printable> {
        let mut html = String::new();
        html.push_str("<h2>Request</h2>");
        html.push_str(&hs_core::html::pre(&format!(
            "{} {}",
            self.request.method,
            self.sent_title
                .split_once(' ')
                .map(|(_, u)| u.to_string())
                .unwrap_or_else(|| self.request.url.clone())
        )));
        if let Some(Outcome {
            exchange: Ok(ex), ..
        }) = &self.last
        {
            html.push_str(&format!(
                "<h2>Response · {} {} · {} ms</h2>",
                ex.status,
                hs_core::html::escape(&ex.status_text),
                ex.millis
            ));
            let headers: Vec<Vec<String>> = ex
                .headers
                .iter()
                .map(|(k, v)| vec![k.clone(), v.clone()])
                .collect();
            html.push_str(&hs_core::html::table(
                &["Header".into(), "Value".into()],
                &headers,
            ));
            let body = String::from_utf8_lossy(&ex.body);
            let pretty = serde_json::from_str::<serde_json::Value>(&body)
                .ok()
                .and_then(|v| serde_json::to_string_pretty(&v).ok())
                .unwrap_or_else(|| body.into_owned());
            html.push_str(&hs_core::html::pre(&pretty));
        }
        Some(Printable {
            title: self.title().to_string(),
            subtitle: "API client".into(),
            html,
        })
    }
}

impl ApiTool {
    /// Send, unless the active environment is protected and the method
    /// writes: then ask first.
    pub(crate) fn request_send(&mut self, cx: &mut ToolContext) {
        let protected = cx
            .services
            .environments
            .read()
            .active_env()
            .filter(|e| e.protected)
            .map(|e| e.name.clone());
        // Anything can be sent over an open WebSocket, so opening one asks;
        // and a gRPC method does not say whether it writes.
        if let Some(env) = protected
            && (!matches!(self.request.method.as_str(), "GET" | "HEAD" | "OPTIONS")
                || self.is_ws(cx.services, &self.scopes(cx.services))
                || self.is_grpc(cx.services, &self.scopes(cx.services)))
        {
            self.confirm_send = Some(env);
            return;
        }
        self.send(cx);
    }
}

#[allow(dead_code)]
fn _assert_types(_: Body) {}

/// `base`, or the next numbered form, until it does not collide. One rule
/// for every path (new, rename, duplicate, drag): `model::free_name`.
pub(crate) fn unique_name(base: &str, existing: impl Iterator<Item = String>) -> String {
    let taken: Vec<String> = existing.collect();
    model::free_name(base.trim(), &taken)
}

/// Why a secret typed into Auth could not be kept (BUG-0205).
fn seal_error(s: &Services, e: &hs_core::secrets::SecretError) -> String {
    match e {
        hs_core::secrets::SecretError::Locked => s.t("api-secrets-locked"),
        e => e.to_string(),
    }
}

/// What a package library wears in the sidebar and on its tab (CR-0048):
/// a library the user wrote here is marked in amber, so it reads apart
/// from the ones imported from a file or fetched from a URL.
pub(crate) fn library_icon(kind: crate::model::LibraryKind) -> hs_ui::icons::ConnIcon {
    match kind {
        crate::model::LibraryKind::Custom => {
            hs_ui::icons::branded(hs_ui::icons::ph::PACKAGE, [0xf5, 0xa6, 0x23])
        }
        _ => hs_ui::icons::ConnIcon::glyph(hs_ui::icons::ph::PACKAGE),
    }
}

/// A tab's package libraries after another tab changed them: what is on
/// disk, except the library this tab is editing, whose unsaved text stays
/// (unless it was deleted meanwhile).
fn libraries_after_change(
    mut on_disk: Vec<PackageLibrary>,
    mine: &[PackageLibrary],
    editing: Option<&str>,
) -> Vec<PackageLibrary> {
    if let Some(id) = editing
        && let Some(slot) = on_disk.iter_mut().find(|l| l.id == id)
        && let Some(own) = mine.iter().find(|l| l.id == id)
    {
        *slot = own.clone();
    }
    on_disk
}

/// The saved-item key of a collection (its Manage tab), under which its
/// requests' keys lie, so deleting it closes them all (BUG-0139).
/// The address of the Runner tab of a collection or of one of its folders.
pub(crate) fn run_uri(collection: &str, folder: Option<&str>) -> String {
    match folder {
        Some(f) => format!("api://run/{collection}/{f}"),
        None => format!("api://run/{collection}"),
    }
}

fn collection_item(c: &str) -> String {
    format!("api://{c}")
}

/// The saved-item key of the request `r` of collection `c`.
fn request_item(c: &str, r: &str) -> String {
    format!("{}/{r}", collection_item(c))
}

/// The saved-item key of a package library's tab.
fn library_item(id: &str) -> String {
    format!("api://library/{id}")
}

/// `200 OK`, then `200 OK 2`: the export's examples go by their names.
fn unique_example_name(name: &str, taken: &[model::Example]) -> String {
    let mut out = name.to_string();
    let mut n = 2;
    while taken.iter().any(|e| e.name == out) {
        out = format!("{name} {n}");
        n += 1;
    }
    out
}

#[cfg(test)]
mod unique_name_tests {
    use super::unique_name;

    #[test]
    fn free_name_is_kept_and_conflicts_get_001() {
        assert_eq!(unique_name("New Folder", std::iter::empty()), "New Folder");
        assert_eq!(
            unique_name("New Folder", ["new folder".to_string()].into_iter()),
            "New Folder 001"
        );
        assert_eq!(
            unique_name(
                "New Folder",
                ["New Folder".to_string(), "New Folder 001".to_string()].into_iter()
            ),
            "New Folder 002"
        );
    }
}

#[cfg(test)]
mod library_reload_tests {
    use super::{PackageLibrary, libraries_after_change};

    fn lib(id: &str, name: &str, code: &str) -> PackageLibrary {
        PackageLibrary {
            id: id.into(),
            name: name.into(),
            code: code.into(),
            ..Default::default()
        }
    }

    /// BUG-0113: a tab opened before a library was made, or renamed, listed
    /// none of it until a restart.
    #[test]
    fn a_library_saved_in_another_tab_reaches_this_tab() {
        let disk = vec![lib("a", "Bench Helpers", "x()")];
        let got = libraries_after_change(disk.clone(), &[], None);
        assert_eq!(got, disk, "made elsewhere");
        let stale = [lib("a", "New Library", "")];
        let got = libraries_after_change(disk.clone(), &stale, None);
        assert_eq!(got[0].name, "Bench Helpers", "renamed elsewhere");
    }

    #[test]
    fn the_library_a_tab_is_editing_keeps_its_unsaved_text() {
        let disk = vec![lib("a", "Helpers", "old()"), lib("b", "Other", "")];
        let mine = [lib("a", "Helpers", "typed()")];
        let got = libraries_after_change(disk, &mine, Some("a"));
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].code, "typed()");
        // Deleted in another tab: it does not come back.
        let got = libraries_after_change(vec![lib("b", "Other", "")], &mine, Some("a"));
        assert_eq!(got.len(), 1);
    }
}
