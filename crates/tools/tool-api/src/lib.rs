//! HyperStack API client (docs/tools/api-client.md): one tab is one request;
//! the sidebar holds the workspace's collections, folders and requests plus
//! the history. Collections are plain JSON files in `<workspace>/api/`,
//! Postman v2.1 collections and environments import and export, scripts
//! run in JavaScript with the `pm` API (`script`), and `{{variables}}`
//! resolve through collection variables, the active HyperStack
//! environment (secrets from the vault at send time) and globals.

pub mod assertions;
pub mod assist;
pub mod env_export;
pub mod importers;
pub mod model;
pub mod postman;
pub mod script;
pub mod searcher;
pub mod send;
mod ui;

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use hs_core::Services;
use hs_core::events::Event;
use hs_core::tool::{
    Accept, Action, CommandDescriptor, OpenRequest, Printable, QuickOpenItem, Speakable,
    ToastLevel, Tool, ToolCategory, ToolContext, ToolDescriptor, ToolFactory,
};
use hs_ui::icons::ph;
use hs_ui::theme::Theme;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use hs_ui::tip::TipExt;
use model::{
    Auth, AuthKind, Body, BodyKind, Collection, Globals, HistoryEntry, Item, Kv, PackageLibrary,
    Request,
};
use script::{Change, Scope, Scopes, TestResult};
use send::{BodyData, Exchange, Prepared};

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
    /// What this tab shows: a request (the default), a package library
    /// editor, or a collection's management page.
    mode: TabMode,
}

/// Where a background text fetch lands (a library's URL import).
pub(crate) type FetchSlot = Arc<Mutex<Option<Result<String, String>>>>;

/// What an import read off the UI thread: a collection in any format the
/// client reads, a Postman environment (its secret keys named so the vault
/// takes them), or neither.
pub(crate) enum ApiAsk {
    /// Where to write this collection's Postman export.
    Export(String),
    /// A collection file to import.
    Import,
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
pub(crate) type ExportSlot = Arc<Mutex<Option<Result<PathBuf, String>>>>;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TabMode {
    #[default]
    Request,
    Library(String),
    Manage(String),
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
    /// A Postman export being written off the UI thread.
    pub(crate) export_pending: Option<ExportSlot>,
    /// The file dialog asked for and what it was for; `poll` takes the
    /// answer (BUG-0098).
    pub(crate) file_ask: hs_core::file_dialog::FileAsk<ApiAsk>,
    api_dir: PathBuf,
    pub(crate) filter: String,
    pub(crate) pending: Option<(Pending, tokio::task::AbortHandle)>,
    pub(crate) last: Option<Outcome>,
    pub(crate) body_view: ui::BodyEditor,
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
    /// Text to copy on the next frame (commands have no `egui::Context`).
    pub(crate) copy_pending: Option<String>,
    /// A toast raised by a UI helper that had no `ToolContext`.
    pub(crate) copy_pending_toast: Option<(ToastLevel, String)>,
    pub(crate) assistant: hs_ui::ai_assistant::AssistantPanel,
    /// What the assistant's context was last built from, so the (long)
    /// context and schema strings are rebuilt only when something changed.
    assistant_key: Option<AssistantKey>,
    /// The category open on a Manage Collection tab.
    pub(crate) manage_page: ui::ManagePage,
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
            file_ask: Default::default(),
            api_dir,
            filter: String::new(),
            pending: None,
            last: None,
            body_view: ui::BodyEditor::new(s),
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
            copy_pending: None,
            copy_pending_toast: None,
            assistant: hs_ui::ai_assistant::AssistantPanel::default(),
            assistant_key: None,
            manage_page: ui::ManagePage::General,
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

    /// The code of the library called `name` (or with that id), when it is
    /// enabled.
    fn library_code(&self, name: &str) -> Option<String> {
        self.libraries
            .iter()
            .find(|l| l.enabled && (l.id == name || l.name.eq_ignore_ascii_case(name)))
            .map(|l| l.code.clone())
    }

    /// Package libraries a set of scripts and a collection ask for, each
    /// once, in first-mention order: the collection's own list first, then
    /// every `// @library <name>` directive.
    fn package_libraries(&self, collection: Option<&Collection>, scripts: &[&str]) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        if let Some(c) = collection {
            names.extend(c.library_refs.iter().cloned());
        }
        for s in scripts {
            names.extend(PackageLibrary::directives(s));
        }
        let mut out = Vec::new();
        let mut seen: Vec<String> = Vec::new();
        for n in names {
            let key = n.to_lowercase();
            if seen.contains(&key) {
                continue;
            }
            seen.push(key);
            if let Some(code) = self.library_code(&n) {
                out.push(code);
            }
        }
        out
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

    pub(crate) fn new_request(&mut self) {
        self.state.collection = None;
        self.state.request_id = None;
        self.saved = None;
        self.request = Request::default();
        self.body_view.set_text("", BodyKind::None);
        self.last = None;
    }

    /// Write every collection's place back, after a drag has moved one.
    pub(crate) fn save_order(&mut self, cx: &mut ToolContext) {
        let dir = self.collections_dir();
        for (i, c) in self.collections.iter_mut().enumerate() {
            c.order = i as i32;
            if let Err(e) = c.save(&dir) {
                cx.toast(hs_core::tool::ToastLevel::Error, e.to_string());
                return;
            }
        }
        self.announce(cx);
    }

    pub(crate) fn save_collection(&self, id: &str, cx: &mut ToolContext) {
        if let Some(c) = self.collections.iter().find(|c| c.id == id)
            && let Err(e) = c.save(&self.collections_dir())
        {
            cx.toast(ToastLevel::Error, e.to_string());
            return;
        }
        self.announce(cx);
    }

    /// Say that the collections on disk changed, so every other API tab
    /// reloads its own copy. Each tab holds the collections it read when it
    /// opened, so a request written from one tab was invisible in another
    /// until the workspace was switched. Owner's report, 2026-10-17.
    pub(crate) fn announce(&self, cx: &mut ToolContext) {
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
                self.save_collection(&cid, cx);
                self.saved = Some(req);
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
        let slot: ExportSlot = Arc::new(Mutex::new(None));
        let out = slot.clone();
        let waker = cx.services.runtime.waker();
        cx.services.runtime.spawn(async move {
            let r = tokio::task::spawn_blocking(move || {
                std::fs::write(&path, postman::export_collection(&c))
                    .map(|()| path)
                    .map_err(|e| e.to_string())
            })
            .await
            .unwrap_or_else(|e| Err(e.to_string()));
            *out.lock() = Some(r);
            waker.request_repaint();
        });
        self.export_pending = Some(slot);
    }

    /// Auth after inheritance: request → folders (innermost first) → collection.
    fn effective_auth(&self) -> Auth {
        if self.request.auth.kind != AuthKind::Inherit {
            return self.request.auth.clone();
        }
        if let (Some(cid), Some(rid)) = (&self.state.collection, &self.state.request_id)
            && let Some(c) = self.collections.iter().find(|c| &c.id == cid)
        {
            if let Some((_, folders)) = c.find(rid) {
                for f in folders.iter().rev() {
                    if f.auth.kind != AuthKind::Inherit {
                        return f.auth.clone();
                    }
                }
            }
            if c.auth.kind != AuthKind::Inherit {
                return c.auth.clone();
            }
        }
        Auth {
            kind: AuthKind::None,
            ..Default::default()
        }
    }

    /// Scripts and libraries above the request, outermost first.
    fn inherited_scripts(&self) -> (Vec<String>, Vec<String>, Vec<String>) {
        let mut pre = Vec::new();
        let mut post = Vec::new();
        let mut libs = Vec::new();
        let collection = self
            .state
            .collection
            .as_ref()
            .and_then(|cid| self.collections.iter().find(|c| &c.id == cid));
        if let Some(c) = collection {
            libs.extend(
                c.libraries
                    .iter()
                    .filter(|l| l.enabled)
                    .map(|l| l.code.clone()),
            );
            pre.push(c.pre_script.clone());
            post.push(c.post_script.clone());
            if let Some(rid) = &self.state.request_id
                && let Some((_, folders)) = c.find(rid)
            {
                for f in folders {
                    pre.push(f.pre_script.clone());
                    post.push(f.post_script.clone());
                }
            }
        }
        // Package libraries named by the collection or by any script in the
        // chain (collection, folders, the request itself) run first.
        let mut scripts: Vec<&str> = pre.iter().map(String::as_str).collect();
        scripts.extend(post.iter().map(String::as_str));
        scripts.push(&self.request.pre_script);
        scripts.push(&self.request.post_script);
        let packages = self.package_libraries(collection, &scripts);
        libs.splice(0..0, packages);
        (pre, post, libs)
    }

    fn scopes(&self, s: &Services) -> Scopes {
        let mut scopes = Scopes::default();
        for v in self.globals.values.iter().filter(|v| v.enabled) {
            scopes.globals.insert(v.key.clone(), v.value.clone());
        }
        if let Some(cid) = &self.state.collection
            && let Some(c) = self.collections.iter().find(|c| &c.id == cid)
        {
            for v in c.variables.iter().filter(|v| v.enabled) {
                scopes.collection.insert(v.key.clone(), v.value.clone());
            }
        }
        for (k, v) in s.environments.read().available_vars(None) {
            scopes.environment.insert(k, v);
        }
        scopes
    }

    /// `{{var}}` through the script scopes, then the HyperStack built-ins,
    /// then `secret:` references through the vault.
    fn resolve(
        &self,
        s: &Services,
        scopes: &Scopes,
        text: &str,
        missing: &mut Vec<String>,
    ) -> String {
        let extra: HashMap<String, String> = scopes
            .globals
            .iter()
            .chain(scopes.collection.iter())
            .chain(scopes.environment.iter())
            .chain(scopes.local.iter())
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let out = match s.environments.read().substitute(text, None, &[&extra]) {
            Ok(t) => t,
            Err(names) => {
                missing.extend(names);
                text.to_string()
            }
        };
        resolve_secrets(s, &out)
    }

    /// The enabled rows of the Assertions table, each with the name its
    /// result is shown under and its variables resolved. A variable that
    /// is not set stays as written, and the row fails saying what it got.
    fn named_assertions(
        &self,
        s: &Services,
        scopes: &Scopes,
    ) -> Vec<(String, assertions::Assertion)> {
        self.request
            .assertions
            .iter()
            .filter(|a| a.enabled)
            .map(|a| {
                let mut a = a.clone();
                let mut missing = Vec::new();
                a.target = self.resolve(s, scopes, &a.target, &mut missing);
                a.expected = self.resolve(s, scopes, &a.expected, &mut missing);
                let name = a.name(
                    &s.t(a.source.label_key()),
                    &s.t(a.op.label_key()).to_lowercase(),
                );
                (name, a)
            })
            .collect()
    }

    /// Everything resolved and ready to send, after the pre-request scripts.
    fn prepare(
        &self,
        s: &Services,
        scopes: &mut Scopes,
        logs: &mut Vec<String>,
        script_error: &mut Option<String>,
    ) -> Result<(Prepared, Vec<Change>), String> {
        let (pre, _, libs) = self.inherited_scripts();
        let mut req = self.request.clone();
        req.body.text = self.body_view.text();
        let auth = self.effective_auth();
        // Pre-request scripts see and may change the unresolved request.
        let mut changes = Vec::new();
        let code: String = pre
            .into_iter()
            .chain(std::iter::once(req.pre_script.clone()))
            .filter(|c| !c.trim().is_empty())
            .collect::<Vec<_>>()
            .join("\n;\n");
        if !code.trim().is_empty() {
            let headers: Vec<(String, String)> = req
                .headers
                .iter()
                .filter(|h| h.enabled)
                .map(|h| (h.key.clone(), h.value.clone()))
                .collect();
            let params: Vec<(String, String)> = req
                .params
                .iter()
                .filter(|p| p.enabled)
                .map(|p| (p.key.clone(), p.value.clone()))
                .collect();
            let form: Vec<(String, String)> = req
                .body
                .form
                .iter()
                .filter(|p| p.enabled)
                .map(|p| (p.key.clone(), p.value.clone()))
                .collect();
            let input = script::Input {
                request: script::request_value(
                    &req.name,
                    &req.method,
                    &req.url,
                    &headers,
                    &params,
                    &format!("{:?}", req.body.kind).to_lowercase(),
                    &req.body.text,
                    &form,
                ),
                response: None,
                scopes: scopes.clone(),
                libraries: libs,
            };
            let out = script::run(&code, input);
            logs.extend(out.logs);
            *scopes = out.scopes;
            changes = out.changes;
            if let Some(e) = out.error {
                *script_error = Some(e);
            }
            if let Some(v) = out.request {
                apply_script_request(&mut req, &v);
            }
        }
        let mut missing = Vec::new();
        let mut url = self.resolve(s, scopes, req.url.trim(), &mut missing);
        let query: Vec<String> = req
            .params
            .iter()
            .filter(|p| p.enabled && !p.key.is_empty())
            .map(|p| {
                format!(
                    "{}={}",
                    send::urlencode(&self.resolve(s, scopes, &p.key, &mut missing)),
                    send::urlencode(&self.resolve(s, scopes, &p.value, &mut missing))
                )
            })
            .collect();
        if !query.is_empty() {
            url.push(if url.contains('?') { '&' } else { '?' });
            url.push_str(&query.join("&"));
        }
        if !url.starts_with("http://") && !url.starts_with("https://") {
            url = format!("http://{url}");
        }
        let mut headers: Vec<(String, String)> = req
            .headers
            .iter()
            .filter(|h| h.enabled && !h.key.is_empty())
            .map(|h| {
                (
                    self.resolve(s, scopes, &h.key, &mut missing),
                    self.resolve(s, scopes, &h.value, &mut missing),
                )
            })
            .collect();
        match auth.kind {
            AuthKind::Basic => {
                use base64::Engine;
                let raw = format!(
                    "{}:{}",
                    self.resolve(s, scopes, &auth.username, &mut missing),
                    self.resolve(s, scopes, &auth.password, &mut missing)
                );
                headers.push((
                    "Authorization".into(),
                    format!(
                        "Basic {}",
                        base64::engine::general_purpose::STANDARD.encode(raw.as_bytes())
                    ),
                ));
            }
            AuthKind::Bearer => headers.push((
                "Authorization".into(),
                format!(
                    "Bearer {}",
                    self.resolve(s, scopes, &auth.token, &mut missing)
                ),
            )),
            AuthKind::ApiKey => {
                let k = self.resolve(s, scopes, &auth.key, &mut missing);
                let v = self.resolve(s, scopes, &auth.value, &mut missing);
                if auth.add_to == "query" {
                    url.push(if url.contains('?') { '&' } else { '?' });
                    url.push_str(&format!("{}={}", send::urlencode(&k), send::urlencode(&v)));
                } else {
                    headers.push((k, v));
                }
            }
            _ => {}
        }
        let dynamic = match auth.kind {
            AuthKind::OAuth2 => send::DynamicAuth::OAuth2 {
                token_url: self.resolve(s, scopes, &auth.token_url, &mut missing),
                grant: auth.grant.clone(),
                client_id: self.resolve(s, scopes, &auth.client_id, &mut missing),
                client_secret: self.resolve(s, scopes, &auth.client_secret, &mut missing),
                scope: self.resolve(s, scopes, &auth.scope, &mut missing),
                audience: self.resolve(s, scopes, &auth.audience, &mut missing),
                username: self.resolve(s, scopes, &auth.username, &mut missing),
                password: self.resolve(s, scopes, &auth.password, &mut missing),
                refresh_token: self.resolve(s, scopes, &auth.token, &mut missing),
            },
            AuthKind::AwsSigV4 => send::DynamicAuth::SigV4 {
                access_key: self.resolve(s, scopes, &auth.access_key, &mut missing),
                secret_key: self.resolve(s, scopes, &auth.secret_key, &mut missing),
                session_token: self.resolve(s, scopes, &auth.session_token, &mut missing),
                region: self.resolve(s, scopes, &auth.region, &mut missing),
                service: self.resolve(s, scopes, &auth.service, &mut missing),
            },
            _ => send::DynamicAuth::None,
        };
        let body = match req.body.kind {
            BodyKind::None => BodyData::None,
            BodyKind::Json | BodyKind::Text | BodyKind::Xml => BodyData::Text {
                content_type: req.body.kind.content_type().unwrap_or("text/plain").into(),
                text: self.resolve(s, scopes, &req.body.text, &mut missing),
            },
            BodyKind::Form => BodyData::Form(
                req.body
                    .form
                    .iter()
                    .filter(|f| f.enabled)
                    .map(|f| {
                        (
                            self.resolve(s, scopes, &f.key, &mut missing),
                            self.resolve(s, scopes, &f.value, &mut missing),
                        )
                    })
                    .collect(),
            ),
            BodyKind::Multipart => {
                let mut parts = Vec::new();
                for f in req.body.form.iter().filter(|f| f.enabled) {
                    if f.description.starts_with("file:") {
                        let path = self.resolve(s, scopes, &f.value, &mut missing);
                        let bytes = std::fs::read(&path).map_err(|e| format!("{path}: {e}"))?;
                        let name = std::path::Path::new(&path)
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_else(|| "file".into());
                        let ct = hs_core::sniff::sniff(&bytes).mime.to_string();
                        parts.push((f.key.clone(), Some(name), ct, bytes));
                    } else {
                        parts.push((
                            f.key.clone(),
                            None,
                            "text/plain".into(),
                            self.resolve(s, scopes, &f.value, &mut missing).into_bytes(),
                        ));
                    }
                }
                BodyData::Multipart(parts)
            }
            BodyKind::Binary => {
                let path = self.resolve(s, scopes, &req.body.file, &mut missing);
                let bytes = std::fs::read(&path).map_err(|e| format!("{path}: {e}"))?;
                BodyData::Binary {
                    content_type: hs_core::sniff::sniff(&bytes).mime.to_string(),
                    bytes,
                }
            }
        };
        if !missing.is_empty() {
            missing.sort();
            missing.dedup();
            return Err(s
                .i18n
                .t_args("api-missing-vars", &[("names", &missing.join(", "))]));
        }
        Ok((
            Prepared {
                method: req.method.clone(),
                url,
                headers,
                body,
                timeout_secs: 60,
                auth: dynamic,
            },
            changes,
        ))
    }

    /// Send the open request (after the protected-environment check).
    pub(crate) fn send(&mut self, cx: &mut ToolContext) {
        let s = cx.services;
        if self.pending.is_some() {
            return;
        }
        let mut scopes = self.scopes(s);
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
                });
                return;
            }
        };
        let (prepared, pre_changes) = prepared;
        self.apply_changes(s, &pre_changes, cx);
        self.sent_title = format!("{} {}", prepared.method, prepared.url);
        let (_, post, libs) = self.inherited_scripts();
        let post_code: String = post
            .into_iter()
            .chain(std::iter::once(self.request.post_script.clone()))
            .filter(|c| !c.trim().is_empty())
            .collect::<Vec<_>>()
            .join("\n;\n");
        let asserts = self.named_assertions(s, &scopes);
        let req_name = self.request.name.clone();
        let pending: Pending = Arc::new(Mutex::new(None));
        let out = pending.clone();
        let waker = s.runtime.waker();
        let client = hs_core::ai::http_client();
        let p2 = prepared.clone();
        let task = s.runtime.spawn(async move {
            let exchange = send::send(&client, &p2).await;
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
            };
            // The table's checks first, then the scripts' tests.
            if let Ok(ex) = &outcome.exchange
                && !asserts.is_empty()
            {
                let (status, millis) = (ex.status, ex.millis);
                let (headers, body) = (ex.headers.clone(), ex.body.clone());
                outcome.tests = tokio::task::spawn_blocking(move || {
                    let text = String::from_utf8_lossy(&body);
                    let reply = assertions::Reply {
                        status,
                        headers: &headers,
                        body: &text,
                        millis,
                        size: body.len(),
                    };
                    assertions::evaluate(&asserts, &reply)
                })
                .await
                .unwrap_or_default();
            }
            if let Ok(ex) = &outcome.exchange
                && !post_code.trim().is_empty()
            {
                let body = String::from_utf8_lossy(&ex.body).into_owned();
                let headers: Vec<(String, String)> = p2.headers.clone();
                let input = script::Input {
                    request: script::request_value(
                        &req_name,
                        &p2.method,
                        &p2.url,
                        &headers,
                        &[],
                        "",
                        "",
                        &[],
                    ),
                    response: Some(script::response_value(
                        ex.status,
                        &ex.status_text,
                        &ex.headers,
                        &body,
                        ex.millis,
                    )),
                    scopes,
                    libraries: libs,
                };
                let r = tokio::task::spawn_blocking(move || script::run(&post_code, input))
                    .await
                    .unwrap_or_default();
                outcome.logs.extend(r.logs);
                outcome.tests.extend(r.tests);
                outcome.changes = r.changes;
                outcome.scopes = r.scopes;
                if r.error.is_some() {
                    outcome.script_error = r.error;
                }
            }
            outcome.log_levels = log_levels(&outcome.logs);
            // Read the body for the viewer here, on the blocking pool: it
            // is work in proportion to the body (BUG-0128).
            if let Ok(ex) = std::mem::replace(&mut outcome.exchange, Err(String::new())) {
                let read = tokio::task::spawn_blocking(move || {
                    let shown = ui::BodyShown::of(&ex);
                    (ex, shown)
                })
                .await;
                match read {
                    Ok((ex, shown)) => {
                        outcome.exchange = Ok(ex);
                        outcome.shown = Some(shown);
                    }
                    Err(e) => outcome.exchange = Err(e.to_string()),
                }
            }
            *out.lock() = Some(outcome);
            waker.request_repaint();
        });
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
            Some((ApiAsk::Import, path)) => self.import_postman_file(&path, cx),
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
                Ok(path) => cx.toast(
                    ToastLevel::Success,
                    cx.services
                        .i18n
                        .t_args("api-exported", &[("path", &path.display().to_string())]),
                ),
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
            if let Ok(ex) = &outcome.exchange {
                let entry = HistoryEntry {
                    at: chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
                    method: self.request.method.clone(),
                    url: outcome
                        .prepared
                        .as_ref()
                        .map(|p| p.url.clone())
                        .unwrap_or_default(),
                    status: ex.status,
                    millis: ex.millis,
                    request: {
                        let mut r = self.request.clone();
                        r.body.text = self.body_view.text();
                        r
                    },
                };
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
            self.last = Some(outcome);
        }
    }

    pub(crate) fn cancel(&mut self) {
        if let Some((_, abort)) = self.pending.take() {
            abort.abort();
        }
    }
}

/// A `pm.request` object back into the request: method, url, headers,
/// params, body text (a script may add or remove any of them).
fn apply_script_request(req: &mut Request, v: &serde_json::Value) {
    if let Some(m) = v.get("method").and_then(|m| m.as_str()) {
        req.method = m.to_uppercase();
    }
    if let Some(u) = v.get("url").and_then(|u| u.as_str()) {
        req.url = u.to_string();
    }
    if let Some(h) = v.get("headers").and_then(|h| h.as_object()) {
        req.headers = h
            .iter()
            .map(|(k, val)| Kv::new(k, val.as_str().unwrap_or(&val.to_string())))
            .collect();
    }
    if let Some(p) = v.get("params").and_then(|p| p.as_object()) {
        req.params = p
            .iter()
            .map(|(k, val)| Kv::new(k, val.as_str().unwrap_or(&val.to_string())))
            .collect();
    }
    if let Some(t) = v
        .get("body")
        .and_then(|b| b.get("text"))
        .and_then(|t| t.as_str())
    {
        req.body.text = t.to_string();
    }
}

/// Replace every `secret:<id>` with its vault value (when unlocked).
fn resolve_secrets(s: &Services, text: &str) -> String {
    if !text.contains("secret:") || s.secrets.is_locked() {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find("secret:") {
        out.push_str(&rest[..i]);
        let after = &rest[i..];
        let end = after[7..]
            .find(|c: char| !c.is_ascii_alphanumeric())
            .map(|e| e + 7)
            .unwrap_or(after.len());
        let token = &after[..end];
        match hs_core::secrets::SecretRef::parse(token).and_then(|r| s.secrets.get(&r).ok()) {
            Some(v) => out.push_str(secrecy::ExposeSecret::expose_secret(&v)),
            None => out.push_str(token),
        }
        rest = &after[end..];
    }
    out.push_str(rest);
    out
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
            TabMode::Request => {}
        }
        // The shared split, like every other tool: the column shrinks to
        // keep room for the request and steps aside in a narrow window.
        let (mut main_ui, panel) =
            hs_ui::ai_assistant::split_for_assistant(ui, self.assistant.open);
        ui::main(self, &mut main_ui, cx, &theme);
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
            c(
                "api.import",
                "API: Import Postman Collection or Environment…",
                None,
            ),
            c("api.curl", "API: Import curl Command…", None),
            c("api.copy_curl", "API: Copy as curl", None),
            c("api.ai", "AI: Toggle Assistant", None),
        ]
    }

    fn run_command(&mut self, id: &str, cx: &mut ToolContext) -> bool {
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
            "api.copy_curl" => {
                let mut scopes = self.scopes(cx.services);
                let mut logs = Vec::new();
                let mut err = None;
                match self.prepare(cx.services, &mut scopes, &mut logs, &mut err) {
                    Ok((p, _)) => {
                        cx.actions.push(Action::Toast {
                            level: ToastLevel::Success,
                            text: cx.services.t("api-curl-copied"),
                        });
                        self.copy_pending = Some(send::as_curl(&p));
                    }
                    Err(e) => cx.toast(ToastLevel::Error, e),
                }
                true
            }
            _ => false,
        }
    }

    fn quick_open_items(&self) -> Vec<QuickOpenItem> {
        self.collections
            .iter()
            .flat_map(|c| {
                c.requests()
                    .into_iter()
                    .map(move |(path, r)| QuickOpenItem {
                        id: format!("api://{}/{}", c.id, r.id),
                        title: format!("{} {}", r.method, r.name),
                        subtitle: std::iter::once(c.name.clone())
                            .chain(path)
                            .collect::<Vec<_>>()
                            .join(" / "),
                    })
            })
            .collect()
    }

    /// The request, collection or library this tab shows, so deleting it
    /// closes the tab; a collection's key holds its requests' (BUG-0139).
    fn saved_item(&self) -> Option<String> {
        match &self.state.mode {
            TabMode::Library(id) => Some(library_item(id)),
            TabMode::Manage(cid) => Some(collection_item(cid)),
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

    fn open(&mut self, item: OpenRequest, cx: &mut ToolContext) -> bool {
        match item {
            OpenRequest::File { uri, .. } if uri.starts_with("api://") => {
                let rest = &uri[6..];
                // A library editor or a collection's management page takes
                // the whole tab; ids are ulids, so these words cannot be
                // mistaken for a collection id.
                if let Some(id) = rest.strip_prefix("library/") {
                    self.state.mode = TabMode::Library(id.to_string());
                    return true;
                }
                if let Some(cid) = rest.strip_prefix("manage/") {
                    self.state.mode = TabMode::Manage(cid.to_string());
                    return true;
                }
                if let Some((c, r)) = rest.split_once('/') {
                    let (c, r) = (c.to_string(), r.to_string());
                    self.open_request(&c, &r);
                    return true;
                }
                false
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
            mode: TabMode::Request,
        };
        serde_json::to_value(st).unwrap_or(serde_json::Value::Null)
    }

    fn save_state(&self) -> serde_json::Value {
        let mut st = self.state.clone();
        if st.request_id.is_none() {
            let mut d = self.request.clone();
            d.body.text = self.body_view.text();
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
        if let Some(env) = protected
            && !matches!(self.request.method.as_str(), "GET" | "HEAD" | "OPTIONS")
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
