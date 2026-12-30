//! The ETL activity's screens (docs/tools/etl.md §3): the dashboard on the
//! home tab, the saved Hop projects in the sidebar, and one tab per project
//! with its header band, toolbar, browse column and item page.

mod canvas;
mod dashboard;
mod detail;
mod export;
mod lineage;
mod metadata;
mod page;
mod picture;
mod server;
mod sidebar;
mod tab;
mod tree;
mod variables;

use std::path::PathBuf;
use std::sync::Arc;

use hs_core::Services;
use hs_core::jobs::{JobHandle, JobId, Progress};
use hs_core::tool::{
    CommandDescriptor, OpenRequest, Tool, ToolCategory, ToolContext, ToolDescriptor, ToolFactory,
};
use hs_ui::icons::ph;
use hs_ui::theme::Theme;
use hs_ui::tree::TreeIcon;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::hopfile::Kind;
use crate::metadata::Metadata;
use crate::project::{self, Walk};
use crate::search::Index;
use crate::tree::{Item, Labels, Node, Pick, Tree};

pub static DESCRIPTOR: ToolDescriptor = ToolDescriptor {
    id: "etl",
    title_key: "tool-etl",
    icon: ph::SHUFFLE,
    category: ToolCategory::Data,
    accepts: &[],
};

/// The mark every Hop project wears: its sidebar row, its tab and its
/// header band (owner, 2026-11-06).
pub(crate) fn mark() -> hs_ui::icons::ConnIcon {
    hs_ui::icons::conn_icon("hop", "")
}

/// What a request to open the project `id` carries, and what its tab
/// answers to, so the shell focuses the tab a project already has.
pub fn project_uri(id: &str) -> String {
    format!("etl://project/{id}")
}

/// What a request to open one file of the project `id` carries: the
/// project's own address, then the file's path from its folder. The
/// project's tab answers to it (`uri_affinity`), so a recent file opens in
/// the tab its project already has.
pub fn file_uri(id: &str, path: &str) -> String {
    format!("etl://project/{id}/file/{path}")
}

/// A request's address taken apart: the project's id, and the file's path
/// when it names one.
fn parse_uri(uri: &str) -> Option<(&str, Option<&str>)> {
    let rest = uri.strip_prefix("etl://project/")?;
    Some(match rest.split_once("/file/") {
        Some((id, path)) => (id, Some(path)),
        None => (rest, None),
    })
}

/// A row's, a result's or a page's picture: a Material picture when those
/// are on for this activity, else a glyph in that picture's colour
/// (CR-0065, CR-0068).
pub(crate) struct Art {
    pub icon: TreeIcon,
    /// The glyph the picture stands in for, and the colour it is drawn in.
    pub glyph: &'static str,
    pub colour: egui::Color32,
}

impl Art {
    /// The mark a page title wears: the picture, or the glyph in the
    /// picture's colour - never a glyph in the control's own colour.
    pub fn mark(self) -> hs_ui::form::Mark {
        match self.icon {
            TreeIcon::Image(_) => hs_ui::form::Mark::tree(self.icon),
            TreeIcon::Glyph(_) => hs_ui::form::Mark::glyph(self.glyph, Some(self.colour)),
        }
    }

    /// The glyph in the picture's colour, for a row or a card that takes a
    /// product's icon.
    pub fn tinted(&self) -> hs_ui::icons::ConnIcon {
        hs_ui::icons::ConnIcon {
            glyph: self.glyph,
            image: None,
            tint: hs_ui::icons::ConnTint::Brand(self.colour),
        }
    }
}

fn art(
    picture: Option<egui::ImageSource<'static>>,
    glyph: &'static str,
    material: bool,
    theme: &Theme,
) -> Art {
    let colour = picture
        .as_ref()
        .and_then(hs_ui::fileicons::picture_colour)
        .unwrap_or(theme.accent);
    Art {
        icon: match picture {
            Some(src) if material => TreeIcon::Image(src),
            _ => TreeIcon::Glyph(glyph.to_string()),
        },
        glyph,
        colour,
    }
}

fn kind_art(kind: &str, glyph: &'static str, material: bool, theme: &Theme) -> Art {
    art(hs_ui::fileicons::for_kind(kind), glyph, material, theme)
}

fn folder_art(name: &str, material: bool, theme: &Theme) -> Art {
    art(
        Some(hs_ui::fileicons::for_folder(name)),
        ph::FOLDER,
        material,
        theme,
    )
}

/// A pipeline's or a workflow's picture, the two told apart, the same in
/// the tree, in a search result, on the page and on the dashboard.
pub(crate) fn file_art(kind: Kind, material: bool, theme: &Theme) -> Art {
    match kind {
        Kind::Pipeline => kind_art("pipeline", ph::SHUFFLE, material, theme),
        Kind::Workflow => kind_art("workflow", ph::GEAR_SIX, material, theme),
    }
}

/// A metadata kind's picture, by its folder's name.
pub(crate) fn metadata_art(folder: &str, material: bool, theme: &Theme) -> Art {
    let (kind, glyph) = match folder {
        "rdbms" => ("database", ph::DATABASE),
        "pipeline-run-configuration" | "workflow-run-configuration" => {
            ("run-configuration", ph::GEAR)
        }
        "dataset" => ("dataset", ph::TABLE),
        "unit-test" => ("unit-test", ph::FLASK),
        _ => ("metadata", ph::TAG),
    };
    kind_art(kind, glyph, material, theme)
}

pub(crate) fn variables_art(material: bool, theme: &Theme) -> Art {
    kind_art("variable", ph::SLIDERS_HORIZONTAL, material, theme)
}

pub(crate) fn tables_art(material: bool, theme: &Theme) -> Art {
    kind_art("table", ph::TABLE, material, theme)
}

/// The picture of one row of the tree.
pub(crate) fn row_art(node: &Node, material: bool, theme: &Theme) -> Art {
    match (node.item, &node.pick) {
        (Item::Pipelines, _) => folder_art("pipelines", material, theme),
        (Item::Workflows, _) => folder_art("workflows", material, theme),
        (Item::Folder, _) => folder_art(&node.label, material, theme),
        (Item::File(kind), _) => file_art(kind, material, theme),
        (Item::MetadataKind, Some(Pick::Metadata(folder))) => metadata_art(folder, material, theme),
        (Item::Metadata | Item::MetadataKind, _) => {
            kind_art("metadata", ph::DATABASE, material, theme)
        }
        (Item::Variables, _) => variables_art(material, theme),
        (Item::Tables, _) => tables_art(material, theme),
    }
}

/// What a metadata folder is called: Hop's five known kinds by their names
/// here, any other by its folder's own name in Title Case
/// (`neo4j-connection` is "Neo4j Connection").
pub(crate) fn kind_label(s: &Services, folder: &str) -> String {
    match folder {
        "rdbms"
        | "pipeline-run-configuration"
        | "workflow-run-configuration"
        | "dataset"
        | "unit-test" => s.t(&format!("etl-kind-{folder}")),
        other => other
            .split('-')
            .map(|word| {
                let mut letters = word.chars();
                match letters.next() {
                    Some(first) => first.to_uppercase().chain(letters).collect::<String>(),
                    None => String::new(),
                }
            })
            .collect::<Vec<_>>()
            .join(" "),
    }
}

pub struct EtlFactory;

impl ToolFactory for EtlFactory {
    fn descriptor(&self) -> &ToolDescriptor {
        &DESCRIPTOR
    }
    fn create(&self, services: &Services, restore: Option<serde_json::Value>) -> Box<dyn Tool> {
        let state: State = restore
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        let mut tool = EtlTool::default();
        tool.state = state;
        if let Some(id) = tool.state.server_id.clone() {
            tool.server = Some(Box::new(server::ServerView::open(services, &id)));
        } else if tool.state.project_id.is_some() {
            tool.load(services);
        }
        Box::new(tool)
    }
}

/// What the workspace restores: which project, whether its browse column
/// is shown, and what was picked in it. No credential exists to keep out
/// of it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub project_id: Option<String>,
    pub browse: bool,
    pub picked: Option<Pick>,
    /// A Hop Server's tab (§4.9.3): the connection's id. Its credential
    /// is the profile's `secret:<ulid>`, never kept here.
    pub server_id: Option<String>,
}

impl Default for State {
    fn default() -> Self {
        State {
            project_id: None,
            browse: true,
            picked: None,
            server_id: None,
        }
    }
}

/// A project as read: what the walk found, the search index over its
/// files, and the tree built from both. Made once per walk.
pub(crate) struct Project {
    pub walk: Walk,
    pub index: Index,
    pub tree: Tree,
    /// Every metadata kind's entries, read in the walk's Job (§4.5).
    pub metadata: Metadata,
}

/// Where the project's walk stands.
#[derive(Default)]
pub(crate) enum Loaded {
    #[default]
    Idle,
    Walking(JobId),
    Ready(Box<Project>),
    Failed(String),
}

/// A walk's answer, with the number of the walk it answers.
type Inbox = Arc<Mutex<Option<(u64, Result<(Walk, Index, Metadata), String>)>>>;

/// A screen's strings by their Fluent key and arguments. The canvas takes
/// them this way, so it is drawn in a test without the app's services.
pub(crate) type Words<'a> = &'a dyn Fn(&str, &[(&str, &str)]) -> String;

/// Leave Job `no`'s answer for the UI. A cancelled Job still finishes - a
/// walk may be inside one large file - and by then a newer one's answer
/// can be waiting: that one is kept, or the tab would wait for ever on an
/// answer the older Job wrote over.
fn deliver<T>(inbox: &Mutex<Option<(u64, T)>>, no: u64, answer: T) {
    let mut slot = inbox.lock();
    if slot.as_ref().is_none_or(|(held, _)| *held <= no) {
        *slot = Some((no, answer));
    }
}

/// What the assistant's context describes: the project's name, the pick,
/// the selected node, and how many nodes the file on screen has.
type ContextKey = (String, Option<Pick>, Option<String>, Option<u64>, bool);

#[derive(Default)]
pub struct EtlTool {
    state: State,
    name: String,
    root: PathBuf,
    env_id: Option<String>,
    /// The project is no longer in the list (deleted while its tab was open).
    missing: bool,
    loaded: Loaded,
    /// Bumped by every walk and cancel; an older walk's answer is dropped.
    walk_no: u64,
    inbox: Inbox,
    /// The running walk's Job, so a tab that closes stops it (`Drop`).
    job: Option<JobHandle>,
    /// The sidebar's Delete, waiting for its confirmation: the project's id.
    confirm_delete: Option<String>,
    /// The browse column: the tree, its filter, Search and its results.
    browse: tree::Browse,
    /// The transform or action a search result pointed at, in the picked
    /// file.
    picked_node: Option<String>,
    /// The page's table, built when the pick changes and not per frame.
    page: page::Page,
    /// The picked file's canvas: its graph, read in a Job, and the view.
    canvas: canvas::Canvas,
    /// A Recent change on the dashboard, waiting for its confirmation
    /// (CR-0067): `Some(None)` clears the list, `Some(Some(..))` removes
    /// that project's file.
    confirm_recent: Option<Option<(String, String)>>,
    assistant: hs_ui::ai_assistant::AssistantPanel,
    /// Copy Path was asked: done on the next frame, with the clipboard.
    copy_path: bool,
    /// What the assistant's context was last built from.
    context_for: Option<ContextKey>,
    /// A Hop Server's tab, in place of a project's (§4.9.3).
    server: Option<Box<server::ServerView>>,
    /// Run on Server… (§4.9.4): the dialog and the chosen server's id.
    run_on: Option<(server::RunDialog, String)>,
}

impl EtlTool {
    /// Read the project's entry and walk its folder, as a Job that can be
    /// cancelled (§7). Refresh calls this again.
    fn load(&mut self, s: &Services) {
        self.cancel(s);
        let Some(id) = self.state.project_id.clone() else {
            return;
        };
        let entry = project::list(s).read().by_id(&id).cloned();
        let Some(entry) = entry else {
            self.missing = true;
            self.loaded = Loaded::Failed(s.t("etl-no-project"));
            return;
        };
        self.missing = false;
        self.name = entry.label();
        self.root = entry.root.clone();
        self.env_id = entry.environment.clone();
        self.walk_no += 1;
        let (no, root, inbox) = (self.walk_no, entry.root, self.inbox.clone());
        let max_mb = s.settings.read().etl.max_file_mb;
        let handle = s.jobs.spawn(
            format!("Reading {}", self.name),
            "etl",
            move |h| async move {
                let token = h.cancel_token();
                let job = h.clone();
                // The walk, the metadata, then every file's outline for the
                // tree and Search: one Job, and a cancel stops it between
                // files.
                let read = tokio::task::spawn_blocking(move || {
                    let cancelled = || token.is_cancelled();
                    let walk = project::walk(&root, &cancelled)?;
                    let metadata = crate::metadata::read(&walk.config.metadata_folder, &cancelled)?;
                    let index = Index::build(&root, &walk, max_mb, &cancelled, &|done, of| {
                        job.set_progress(Progress::Fraction(done as f32 / of.max(1) as f32));
                    })?;
                    Ok((walk, index, metadata))
                })
                .await
                .unwrap_or_else(|e| Err(format!("The walk stopped unexpectedly: {e}")));
                let outcome = read.as_ref().map(|_| ()).map_err(Clone::clone);
                deliver(&inbox, no, read);
                outcome
            },
        );
        self.loaded = Loaded::Walking(handle.id());
        self.job = Some(handle);
    }

    /// Stop a running walk: the Job is cancelled and its answer dropped.
    fn cancel(&mut self, s: &Services) {
        if let Loaded::Walking(id) = self.loaded {
            s.jobs.cancel(id);
            self.walk_no += 1;
            self.loaded = Loaded::Idle;
        }
    }

    /// Take what the walk delivered since the last frame, and build the
    /// tree from it: once per walk, not per frame.
    fn drain(&mut self, s: &Services) {
        let Some((no, result)) = self.inbox.lock().take() else {
            return;
        };
        if no != self.walk_no {
            return;
        }
        self.loaded = match result {
            Ok((walk, index, metadata)) => {
                if let Some(id) = &self.state.project_id {
                    dashboard::FIGURES
                        .lock()
                        .insert(id.clone(), (walk.pipelines.len(), walk.workflows.len()));
                }
                let kind = |folder: &str| kind_label(s, folder);
                let mut tree = Tree::build(
                    &walk,
                    &Labels {
                        pipelines: s.t("etl-section-pipelines"),
                        workflows: s.t("etl-section-workflows"),
                        metadata: s.t("etl-section-metadata"),
                        variables: s.t("etl-section-variables"),
                        kind: &kind,
                    },
                );
                tree.add_tables(s.t("etl-section-tables"), index.lineage().tables.len());
                self.browse.reset(&tree);
                if let Some(pick) = &self.state.picked {
                    self.browse.reveal(&tree, pick);
                }
                self.page.reset();
                Loaded::Ready(Box::new(Project {
                    walk,
                    index,
                    tree,
                    metadata,
                }))
            }
            Err(e) => Loaded::Failed(e),
        };
        // Refresh reads the picked file again; unchanged bytes keep the
        // graph and the view on it.
        self.read_canvas(s);
    }

    /// Read the picked file for the canvas, when the project is read and
    /// the file is one its index could read; otherwise there is no canvas.
    fn read_canvas(&mut self, s: &Services) {
        let file = match (&self.loaded, &self.state.picked) {
            (Loaded::Ready(project), Some(Pick::File(path))) => project
                .index
                .get(path)
                .filter(|f| f.problem.is_none())
                .map(|f| (f.path.clone(), f.kind)),
            _ => None,
        };
        match file {
            Some((path, kind)) => self.canvas.request(s, &self.root, &path, kind),
            None => self.canvas.clear(),
        }
    }

    /// Show an item on the page. A file the user opened is remembered for
    /// the dashboard's Recent; one restored with the tab is not opened
    /// again.
    fn pick(&mut self, s: &Services, pick: Pick, node: Option<String>) {
        if let (Pick::File(path), Some(id)) = (&pick, &self.state.project_id)
            && let Some(kind) = Kind::of(path)
        {
            let recents = crate::recent::shared(s);
            if recents.write().touch(id, path, kind) {
                crate::recent::save(s, &recents);
            }
        }
        if let Loaded::Ready(project) = &self.loaded {
            self.browse.reveal(&project.tree, &pick);
        }
        self.state.picked = Some(pick);
        self.picked_node = node;
        self.page.reset();
        self.read_canvas(s);
    }
}

impl Drop for EtlTool {
    /// A closed tab's walk stops with it: left running, it would go on to
    /// read every file of a project nobody is looking at (§7). So does the
    /// read of the file on its canvas.
    fn drop(&mut self) {
        if let Some(job) = self.job.take() {
            job.cancel_token().cancel();
        }
        self.canvas.stop();
    }
}

impl Tool for EtlTool {
    fn wants_home_tab(&self) -> bool {
        true
    }

    fn home_is_dashboard(&self) -> bool {
        true
    }

    fn descriptor(&self) -> &ToolDescriptor {
        &DESCRIPTOR
    }

    fn title(&self) -> std::borrow::Cow<'_, str> {
        if let Some(server) = self.server.as_ref().filter(|v| !v.name.is_empty()) {
            return std::borrow::Cow::Borrowed(&server.name);
        }
        if self.name.is_empty() {
            std::borrow::Cow::Borrowed("ETL")
        } else {
            std::borrow::Cow::Borrowed(&self.name)
        }
    }

    fn subtitle(&self) -> Option<String> {
        if let Some(server) = &self.server {
            return Some(server.address.clone());
        }
        (!self.root.as_os_str().is_empty()).then(|| self.root.display().to_string())
    }

    fn current_uri(&self) -> Option<String> {
        if let Some(server) = &self.server {
            return Some(server::server_uri(&server.conn_id));
        }
        self.state.project_id.as_deref().map(project_uri)
    }

    fn current_connection(&self) -> Option<&str> {
        self.server.as_ref().map(|v| v.conn_id.as_str())
    }

    /// A project's tab, so deleting the project closes it (BUG-0139).
    fn saved_item(&self) -> Option<String> {
        if self.server.is_some() {
            return None;
        }
        self.state.project_id.as_deref().map(project_uri)
    }

    fn header(&self) -> Option<hs_core::tool::ToolHeader> {
        if let Some(server) = &self.server {
            return server.header();
        }
        if self.name.is_empty() {
            return None;
        }
        let mut h = mark()
            .header(self.name.clone())
            .plain("Apache Hop".to_string())
            .fact("Folder", self.root.display().to_string());
        if let Loaded::Ready(p) = &self.loaded {
            h = h
                .fact("Pipelines", p.walk.pipelines.len().to_string())
                .fact("Workflows", p.walk.workflows.len().to_string());
        }
        Some(h)
    }

    fn tab_icon(&self) -> Option<&'static str> {
        (self.state.project_id.is_some() || self.server.is_some())
            .then(|| hs_ui::icons::connection_icon("hop", ""))
    }

    fn tab_icon_uri(&self) -> Option<String> {
        self.tab_icon()?;
        mark().uri()
    }

    fn tab_icon_colour(&self) -> Option<egui::Color32> {
        self.tab_icon()?;
        mark().brand()
    }

    fn draws_toolbar(&self) -> bool {
        true
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        if cx.is_home {
        } else if let Some(server) = &mut self.server {
            server.toolbar(ui, cx);
        } else if self.state.project_id.is_some() {
            tab::toolbar(self, ui, cx);
        }
        let s = cx.services;
        let theme = hs_ui::theme::Theme::from_settings(&s.settings.read().appearance);
        hs_ui::toolbar::hard_right(ui, |ui| {
            if hs_ui::toolbar::btn(ui, &theme, ph::SPARKLE, &s.t("ai-assistant"))
                .on_hover_text(s.t("ai-shared-button-tip"))
                .clicked()
            {
                self.assistant.toggle("ETL");
            }
        });
    }

    fn speakable(&self) -> Vec<hs_core::tool::Speakable> {
        self.assistant
            .last_answer()
            .map(|a| vec![hs_core::tool::Speakable::new("Assistant's last answer", a)])
            .unwrap_or_default()
    }

    fn commands(&self) -> Vec<CommandDescriptor> {
        let mut all = tab::commands();
        all.extend(server::commands());
        all
    }

    fn run_command(&mut self, id: &str, cx: &mut ToolContext) -> bool {
        if id == "etl.server.add" {
            cx.actions.push(hs_core::tool::Action::RunCommand {
                id: "settings:etl-server:new".into(),
            });
            return true;
        }
        if let Some(server) = &mut self.server
            && server.run_command(id, cx)
        {
            return true;
        }
        tab::run_command(self, id, cx)
    }

    fn on_event(&mut self, ev: &hs_core::events::Event, cx: &mut ToolContext) {
        if let Some(server) = &mut self.server {
            server.on_event(ev, cx);
            return;
        }
        // The list changed (Settings → ETL saved or deleted an entry): an
        // open tab follows its project's name, folder and environment.
        if let hs_core::events::Event::Custom { topic, .. } = ev
            && topic == project::CHANGED
            && let Some(id) = self.state.project_id.clone()
        {
            let entry = project::list(cx.services).read().by_id(&id).cloned();
            match entry {
                Some(e) if e.root != self.root => self.load(cx.services),
                Some(e) => {
                    self.name = e.label();
                    self.env_id = e.environment;
                }
                None => self.load(cx.services),
            }
        }
    }

    fn save_state(&self) -> serde_json::Value {
        serde_json::to_value(&self.state).unwrap_or(serde_json::Value::Null)
    }

    fn uri_affinity(&self, uri: &str) -> Option<u8> {
        // A file of this tab's project opens here, not in a second tab.
        let (id, file) = parse_uri(uri)?;
        (file.is_some() && self.state.project_id.as_deref() == Some(id)).then_some(0)
    }

    fn open(&mut self, item: OpenRequest, cx: &mut ToolContext) -> bool {
        // A saved Hop Server opens in a tab of its own (§4.9.3).
        if let OpenRequest::Connection { id } = &item {
            let ours = cx
                .services
                .connections
                .read()
                .by_id(id)
                .is_some_and(|c| hs_core::connections::is_etl_kind(&c.kind));
            if !ours {
                return false;
            }
            // The shell offers a connection to any tab that holds none,
            // and a project's tab holds none: the server gets a tab of
            // its own instead of this one.
            if self.server.is_none() && self.state.project_id.is_some() {
                cx.open_new_tab("etl", Some(item));
                return true;
            }
            if self.server.as_ref().map(|v| v.conn_id.as_str()) != Some(id.as_str()) {
                self.cancel(cx.services);
                self.canvas.clear();
                self.name.clear();
                self.root = PathBuf::new();
                self.state = State {
                    server_id: Some(id.clone()),
                    ..Default::default()
                };
                self.server = Some(Box::new(server::ServerView::open(cx.services, id)));
            }
            return true;
        }
        let OpenRequest::File { uri, .. } = item else {
            return false;
        };
        let Some((id, file)) = parse_uri(&uri) else {
            return false;
        };
        if self.server.take().is_some() || self.state.project_id.as_deref() != Some(id) {
            self.state = State {
                project_id: Some(id.to_string()),
                ..Default::default()
            };
            self.picked_node = None;
            // Another project's open folders, filter and results are not
            // this one's.
            self.browse = tree::Browse::default();
            self.canvas.clear();
            self.load(cx.services);
        }
        if let Some(path) = file {
            // Shown at once in a tab that is ready; in one still reading,
            // when its walk arrives (`drain` reveals what is picked).
            self.pick(cx.services, Pick::File(path.to_string()), None);
        }
        true
    }

    fn sidebar(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) -> bool {
        sidebar::show(self, ui, cx)
    }

    fn ui(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        if cx.is_home {
            dashboard::show(self, ui, cx);
            return;
        }
        let (mut content, assistant_rect) =
            hs_ui::ai_assistant::split_for_assistant(ui, self.assistant.open);
        match &mut self.server {
            Some(server) => server.body(&mut content, cx),
            None => tab::body(self, &mut content, cx),
        }
        tab::assistant_column(self, ui, assistant_rect, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hs_core::jobs::Jobs;
    use hs_core::runtime::{AppRuntime, NoopWaker};

    #[test]
    fn an_address_is_a_project_and_perhaps_a_file() {
        assert_eq!(parse_uri(&project_uri("p1")), Some(("p1", None)));
        assert_eq!(
            parse_uri(&file_uri("p1", "staging/load.hpl")),
            Some(("p1", Some("staging/load.hpl")))
        );
        // A folder named `file` inside the project is part of the path.
        assert_eq!(
            parse_uri(&file_uri("p1", "staging/file/x.hpl")),
            Some(("p1", Some("staging/file/x.hpl")))
        );
        assert_eq!(parse_uri("file:///work/load.hpl"), None);
        assert_eq!(parse_uri("etl://other/p1"), None);
    }

    #[test]
    fn a_file_of_the_tabs_project_opens_in_that_tab() {
        let mut tool = EtlTool::default();
        tool.state.project_id = Some("p1".into());
        assert_eq!(tool.uri_affinity(&file_uri("p1", "a.hpl")), Some(0));
        assert_eq!(tool.uri_affinity(&file_uri("p2", "a.hpl")), None);
        // The project's own address is matched exactly by the shell.
        assert_eq!(tool.uri_affinity(&project_uri("p1")), None);
        assert_eq!(
            EtlTool::default().uri_affinity(&file_uri("p1", "a.hpl")),
            None
        );
    }

    #[test]
    fn an_older_walks_answer_does_not_replace_a_newer_ones() {
        let inbox = Inbox::default();
        deliver(&*inbox, 2, Err("the newer walk".into()));
        deliver(&*inbox, 1, Err("Cancelled".into()));
        let held = inbox.lock().take().expect("an answer");
        assert_eq!(held.0, 2);
        assert_eq!(held.1.err().as_deref(), Some("the newer walk"));
        // In order, the later one wins.
        deliver(&*inbox, 3, Err("first".into()));
        deliver(&*inbox, 4, Err("second".into()));
        assert_eq!(inbox.lock().take().map(|(no, _)| no), Some(4));
    }

    #[test]
    fn a_closed_tabs_walk_is_stopped() {
        let runtime = AppRuntime::new(Arc::new(NoopWaker)).expect("a runtime");
        let jobs = Jobs::new(runtime);
        let handle = jobs.spawn("Reading a project", "etl", |h| async move {
            h.cancel_token().cancelled().await;
            Err("Cancelled".into())
        });
        let token = handle.cancel_token();
        let mut tool = EtlTool::default();
        tool.job = Some(handle);
        assert!(!token.is_cancelled());
        drop(tool);
        assert!(token.is_cancelled(), "closing the tab cancels its Job");
    }
}
