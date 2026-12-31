//! The tab (docs/tools/tracker.md §3): the dashboard on the home tab, and
//! for a tracker its query and items on the left and the selected item on
//! the right - or, for Confluence, spaces and pages. Everything the UI
//! shows arrives through [`crate::runner::Shared`]; nothing here talks to
//! a server.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use hs_core::Services;
use hs_core::tool::{
    Accept, Action, CommandDescriptor, OpenRequest, ToastLevel, Tool, ToolCategory, ToolContext,
    ToolDescriptor, ToolFactory,
};
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::table::{ColumnSpec, DataTable, TableState};
use hs_ui::theme::Theme;
use hs_ui::tip::TipExt;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

use crate::driver::{self, Detail, Edit, NewItem, Page, PageRef};
use crate::profile::{ProfileError, TrackerFields, wants_repo};
use crate::runner::{self, Cmd, Shared, Status};

mod start;

pub static DESCRIPTOR: ToolDescriptor = ToolDescriptor {
    id: "tracker",
    title_key: "tool-tracker",
    icon: ph::KANBAN,
    category: ToolCategory::Infra,
    accepts: &[Accept::Connection],
};

/// What every open tracker tab last counted, by connection id: (assigned
/// to the user, due within a week). The dashboard's figures come from the
/// trackers open in tabs only (docs/tools/tracker.md §3).
static FIGURES: LazyLock<Mutex<HashMap<String, (u64, usize)>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

pub struct TrackerFactory;

impl ToolFactory for TrackerFactory {
    fn descriptor(&self) -> &ToolDescriptor {
        &DESCRIPTOR
    }
    fn create(&self, services: &Services, restore: Option<serde_json::Value>) -> Box<dyn Tool> {
        let state: State = restore
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        let mut tool = TrackerTool::new(state);
        if tool.state.conn_id.is_some() {
            tool.connect(services);
        }
        Box::new(tool)
    }
}

/// What the workspace restores. Never a secret, never a draft.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub conn_id: Option<String>,
    pub query: String,
    pub item: Option<String>,
    /// Confluence: the space browsed, by key, and the page open, by id.
    pub space: Option<String>,
    pub page: Option<String>,
    /// Confluence: the left pane shows search results, not the tree.
    pub searching: bool,
    /// The project the projects column picked, by key (FEAT-0122).
    pub project: Option<String>,
    /// The projects column is hidden.
    pub hide_projects: bool,
    /// The search builder's picks, and whether it is open (FEAT-0124).
    pub picks: crate::driver::Picks,
    pub builder: bool,
    /// The repository work was last started in (FEAT-0256).
    pub work_root: Option<std::path::PathBuf>,
}

/// What the right pane shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Pane {
    #[default]
    View,
    Status,
    Edit,
    New,
    Start,
}

/// The Edit form: what the item had, and what the user has made of it.
#[derive(Debug, Clone, Default)]
struct EditDraft {
    key: String,
    was: Fields,
    now: Fields,
    lossy: Option<String>,
    review: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Fields {
    summary: String,
    description: String,
    assignee: String,
    priority: String,
    labels: String,
    due: String,
}

impl Fields {
    fn of(d: &Detail) -> Fields {
        Fields {
            summary: d.item.summary.clone(),
            description: d.description.clone(),
            assignee: d.item.assignee.clone(),
            priority: d.item.priority.clone(),
            labels: d.labels.join(", "),
            due: d.due.clone(),
        }
    }
}

/// Only what changed, so an edit never writes a field back as it was.
fn diff_edit(was: &Fields, now: &Fields) -> Edit {
    let changed = |a: &str, b: &str| (a.trim() != b.trim()).then(|| b.trim().to_string());
    Edit {
        summary: changed(&was.summary, &now.summary),
        description: (was.description.trim_end() != now.description.trim_end())
            .then(|| now.description.clone()),
        assignee: changed(&was.assignee, &now.assignee),
        priority: changed(&was.priority, &now.priority),
        labels: changed(&was.labels, &now.labels).map(|l| crate::github::split_list(&l)),
        due: changed(&was.due, &now.due),
    }
}

/// The Edit pane's lists from the create form: (assignees, priorities).
/// Nothing yet, or a server that would not say, gives two empty lists -
/// and `form::pick_field` is then a plain text field (FEAT-0095).
fn pick_options(form: &Option<Result<driver::CreateForm, String>>) -> (Vec<String>, Vec<String>) {
    match form {
        Some(Ok(f)) => (f.assignees.clone(), f.priorities.clone()),
        _ => (Vec::new(), Vec::new()),
    }
}

/// Month and weekday names for the date picker, from the locale.
fn date_names(s: &Services) -> (Vec<String>, Vec<String>) {
    let months = (1..=12).map(|m| s.t(&format!("date-month-{m}"))).collect();
    let weekdays = (1..=7).map(|d| s.t(&format!("date-day-{d}"))).collect();
    (months, weekdays)
}

/// A page being edited.
#[derive(Debug, Clone, Default)]
struct PageDraft {
    page: Page,
    body: String,
    review: bool,
}

/// What a tab connected with. An edit of any of it reconnects the tab
/// (BUG-0065); saved queries are left out, because saving one from the tab
/// writes the profile too.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ConnectedAs {
    kind: String,
    fields: TrackerFields,
    env_id: Option<String>,
    read_only: bool,
}

impl ConnectedAs {
    fn of(c: &hs_core::connections::ConnectionProfile) -> ConnectedAs {
        let mut fields = TrackerFields::from_table(&c.kind, &c.fields);
        fields.queries.clear();
        ConnectedAs {
            kind: c.kind.clone(),
            fields,
            env_id: c.environment.clone(),
            read_only: c.read_only,
        }
    }
}

pub struct TrackerTool {
    state: State,
    /// The profile the session was opened from; an edit reconnects.
    connected_as: Option<ConnectedAs>,
    shared: Arc<Mutex<Shared>>,
    cmd: Option<mpsc::Sender<Cmd>>,
    conn_name: String,
    kind: String,
    address: String,
    queries: Vec<String>,
    /// A saved query waiting for its Delete to be confirmed (CR-0067).
    confirm_query: Option<usize>,
    conn_error: Option<String>,
    waiting_for_vault: bool,
    read_only_profile: bool,
    protected: bool,
    writes_unlocked: bool,
    /// The unlock's question, while it is open (CR-0111).
    allow_ask: hs_core::environments::AllowWritesAsk,
    env_name: String,
    items_table: TableState,
    last_poll: Option<Instant>,
    query_text: String,
    focus_query: bool,
    pane: Pane,
    edit: Option<EditDraft>,
    new: Option<NewItem>,
    page_edit: Option<PageDraft>,
    comment: String,
    focus_comment: bool,
    /// The item or page last asked for, so a restored tab loads it once.
    requested: Option<String>,
    assistant: hs_ui::ai_assistant::AssistantPanel,
    /// The projects column's filter text, and whether its list was asked
    /// for on this session (FEAT-0122).
    project_filter: String,
    projects_asked: bool,
    /// The open ticket's sub-tickets table (FEAT-0123).
    children_table: TableState,
    /// Start Work's form, and its branch on the way (FEAT-0256).
    start: start::StartDraft,
    start_slot: start::StartSlot,
}

impl Drop for TrackerTool {
    fn drop(&mut self) {
        if let Some(id) = &self.state.conn_id {
            FIGURES.lock().remove(id);
        }
    }
}

/// A field's name as the item pane shows it.
fn field_key(name: &str) -> String {
    format!("tracker-field-{name}")
}

/// The page tree, depth first, with each page's depth.
fn tree_order(pages: &[PageRef]) -> Vec<(usize, &PageRef)> {
    let ids: std::collections::HashSet<&str> = pages.iter().map(|p| p.id.as_str()).collect();
    let mut children: HashMap<&str, Vec<&PageRef>> = HashMap::new();
    for p in pages {
        // A parent outside the listing (or none) puts the page at the top.
        let parent = if ids.contains(p.parent.as_str()) {
            p.parent.as_str()
        } else {
            ""
        };
        children.entry(parent).or_default().push(p);
    }
    for v in children.values_mut() {
        v.sort_by_key(|p| p.title.to_lowercase());
    }
    let mut out = Vec::with_capacity(pages.len());
    let mut stack: Vec<(usize, &PageRef)> = children
        .get("")
        .map(|v| v.iter().rev().map(|p| (0, *p)).collect())
        .unwrap_or_default();
    while let Some((depth, p)) = stack.pop() {
        out.push((depth, p));
        if let Some(kids) = children.get(p.id.as_str()) {
            stack.extend(kids.iter().rev().map(|k| (depth + 1, *k)));
        }
    }
    out
}

/// Markdown as the item pane draws it: prose through the shared
/// renderer, fenced code as code.
fn markdown(ui: &mut egui::Ui, text: &str, theme: &Theme) {
    for seg in hs_ui::ai_assistant::split_fences(text) {
        match seg {
            hs_ui::ai_assistant::Segment::Text(t) => {
                hs_ui::ai_assistant::markdown_text(ui, &t, theme)
            }
            hs_ui::ai_assistant::Segment::Code { body, .. } => {
                egui::Frame::new()
                    .fill(theme.panel_bg)
                    .stroke(egui::Stroke::new(1.0, theme.border))
                    .inner_margin(6.0)
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(egui::RichText::new(body).monospace())
                                .selectable(true),
                        );
                    });
            }
        }
    }
}

/// A line diff, for Edit's description and a page's Publish.
fn line_diff(ui: &mut egui::Ui, theme: &Theme, old: &str, new: &str) {
    // A last line without its newline is not a change to that line.
    let end = |s: &str| format!("{}\n", s.trim_end_matches(['\r', '\n']));
    let (old, new) = (end(old), end(new));
    let diff = similar::TextDiff::from_lines(&old, &new);
    for op in diff.ops() {
        for change in diff.iter_changes(op) {
            let (sign, colour) = match change.tag() {
                similar::ChangeTag::Delete => ("-", theme.error),
                similar::ChangeTag::Insert => ("+", theme.success),
                similar::ChangeTag::Equal => continue,
            };
            ui.colored_label(
                colour,
                egui::RichText::new(format!("{sign} {}", change.value().trim_end())).monospace(),
            );
        }
    }
}

/// Today and a week from today, as `YYYY-MM-DD`, for "due this week".
fn week() -> (String, String) {
    let today = chrono::Local::now().date_naive();
    (
        today.format("%Y-%m-%d").to_string(),
        (today + chrono::Days::new(7))
            .format("%Y-%m-%d")
            .to_string(),
    )
}

impl TrackerTool {
    fn new(state: State) -> TrackerTool {
        TrackerTool {
            query_text: state.query.clone(),
            state,
            connected_as: None,
            shared: Arc::new(Mutex::new(Shared::default())),
            cmd: None,
            conn_name: String::new(),
            kind: String::new(),
            address: String::new(),
            queries: Vec::new(),
            confirm_query: None,
            conn_error: None,
            waiting_for_vault: false,
            read_only_profile: false,
            protected: false,
            writes_unlocked: false,
            allow_ask: Default::default(),
            env_name: String::new(),
            items_table: TableState::default(),
            last_poll: None,
            focus_query: false,
            pane: Pane::View,
            edit: None,
            new: None,
            page_edit: None,
            comment: String::new(),
            focus_comment: false,
            requested: None,
            assistant: hs_ui::ai_assistant::AssistantPanel::default(),
            project_filter: String::new(),
            projects_asked: false,
            children_table: TableState::default(),
            start: Default::default(),
            start_slot: Default::default(),
        }
    }

    /// Narrow the list to a project, or show every project again
    /// (FEAT-0122): the builder's project follows, and the query runs.
    fn pick_project(&mut self, project: Option<String>) {
        self.state.project = project.clone();
        self.state.picks.project = project.unwrap_or_default();
        let picks = self.state.picks.clone();
        self.send(Cmd::Filters(picks.project.clone()));
        self.build(picks);
    }

    /// Run the builder's picks as a query; the query it made comes back
    /// into the bar (FEAT-0124).
    fn build(&mut self, picks: crate::driver::Picks) {
        self.last_poll = Some(Instant::now());
        self.send(Cmd::Build(picks));
    }

    fn read_only(&self) -> bool {
        self.read_only_profile || (self.protected && !self.writes_unlocked)
    }

    fn is_pages(&self) -> bool {
        self.kind == "confluence"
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
            "tracker-allow-writes",
            &s.t("tracker-allow-writes-title"),
            &s.i18n.t_args("tracker-allow-writes-body", &[("env", &env)]),
            &format!("{} {}", ph::LOCK_OPEN, s.t("tracker-allow-writes")),
            &s.t("cancel"),
            true,
        ) {
            hs_ui::dialog::DialogResult::Ok => {
                if self.allow_writes_confirmed() {
                    // The session was opened read-only; writes need one
                    // that is not.
                    self.connect(s);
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
    /// environment as it is on this frame (BUG-0108).
    fn follow_environment(&mut self, s: &Services) {
        if self.state.conn_id.is_none() {
            return;
        }
        if let Some((name, protected)) = s.env_change(
            self.state.conn_id.as_deref(),
            &self.env_name,
            self.protected,
        ) && self.follow(name, protected)
            && self.cmd.is_some()
        {
            // The driver refuses on the flag its session was opened with.
            self.connect(s);
        }
    }

    fn connect(&mut self, s: &Services) {
        self.cmd = None;
        self.shared = Arc::new(Mutex::new(Shared::default()));
        self.conn_error = None;
        self.waiting_for_vault = false;
        self.allow_ask.cancel();
        self.last_poll = None;
        self.requested = None;
        self.pane = Pane::View;
        self.edit = None;
        self.new = None;
        self.page_edit = None;
        self.projects_asked = false;
        let Some(id) = self.state.conn_id.clone() else {
            return;
        };
        let (kind, fields, read_only, env_id, name) = {
            let conns = s.connections.read();
            let Some(c) = conns.by_id(&id) else {
                self.conn_error = Some(s.t("tracker-no-profile"));
                return;
            };
            self.connected_as = Some(ConnectedAs::of(c));
            (
                c.kind.clone(),
                TrackerFields::from_table(&c.kind, &c.fields),
                c.read_only,
                c.environment.clone(),
                c.name.clone(),
            )
        };
        self.conn_name = name;
        self.kind = kind.clone();
        self.address = fields.label_for(&kind);
        self.queries = fields.queries.clone();
        self.read_only_profile = read_only;
        {
            let envs = s.environments.read();
            let env = env_id
                .as_deref()
                .or(envs.active.as_deref())
                .and_then(|e| envs.by_id(e));
            self.protected = env.is_some_and(|e| e.protected);
            self.env_name = env.map(|e| e.name.clone()).unwrap_or_default();
        }
        let lookup = {
            let envs = s.environments.read().clone();
            move |v: &str| envs.substitute(v, env_id.as_deref(), &[])
        };
        let cfg = match fields.resolve(&kind, self.read_only(), s.secrets.as_ref(), &lookup) {
            Ok(c) => c,
            Err(e) => {
                self.waiting_for_vault =
                    e == ProfileError::Auth(hs_core::service_auth::AuthError::VaultLocked);
                self.conn_error = Some(match e {
                    ProfileError::Auth(hs_core::service_auth::AuthError::VaultLocked) => {
                        s.t("tracker-vault-locked")
                    }
                    ProfileError::MissingVariables(v) => s
                        .i18n
                        .t_args("tracker-missing-vars", &[("names", &v.join(", "))]),
                    other => other.to_string(),
                });
                return;
            }
        };
        tracing::info!(
            "tracker: connecting {} to {} {}",
            self.conn_name,
            kind,
            self.address
        );
        self.cmd = Some(runner::spawn(
            &s.runtime,
            cfg,
            self.shared.clone(),
            self.audit(s),
        ));
        // The first search waits for the driver's default query, unless
        // the tab was restored with one of its own.
        if !self.state.query.is_empty() {
            let q = self.state.query.clone();
            self.send(Cmd::Search(q));
            self.last_poll = Some(Instant::now());
        }
    }

    fn send(&mut self, cmd: Cmd) -> bool {
        match &self.cmd {
            Some(tx) => tx.try_send(cmd).is_ok(),
            None => false,
        }
    }

    fn search(&mut self) {
        self.state.query = self.query_text.trim().to_string();
        self.last_poll = Some(Instant::now());
        let q = self.state.query.clone();
        self.send(Cmd::Search(q));
    }

    fn refresh(&mut self) {
        self.last_poll = Some(Instant::now());
        self.send(Cmd::Refresh);
        if let Some(key) = self.state.item.clone()
            && self.pane == Pane::View
            && !self.is_pages()
        {
            self.send(Cmd::Item(key));
        }
    }

    fn detail(&self) -> Option<Detail> {
        let key = self.state.item.as_ref()?;
        let sh = self.shared.lock();
        let d = sh.detail.as_ref().filter(|d| &d.key == key)?;
        d.result.as_ref().ok().cloned()
    }

    fn page(&self) -> Option<Page> {
        let id = self.state.page.as_ref()?;
        let sh = self.shared.lock();
        let p = sh.page.as_ref().filter(|p| &p.key == id)?;
        p.result.as_ref().ok().cloned()
    }

    fn select(&mut self, key: String) {
        if self.state.item.as_ref() != Some(&key) {
            self.comment.clear();
        }
        self.state.item = Some(key.clone());
        self.pane = Pane::View;
        self.edit = None;
        self.requested = Some(key.clone());
        self.send(Cmd::Item(key));
    }

    fn open_page(&mut self, id: String) {
        if self.state.page.as_ref() != Some(&id) {
            self.comment.clear();
        }
        self.state.page = Some(id.clone());
        self.page_edit = None;
        self.requested = Some(id.clone());
        self.send(Cmd::Page(id));
    }

    fn refusal(&self, s: &Services) -> String {
        if self.read_only_profile {
            s.t("tracker-refused-read-only")
        } else {
            s.t("tracker-refused-protected")
        }
    }

    /// What this tab's writes are recorded with (docs/06, the audit log).
    fn audit(&self, s: &Services) -> hs_core::audit::Scope {
        s.audit_scope("tracker", self.state.conn_id.as_deref().unwrap_or_default())
    }

    fn guard(&self, cx: &mut ToolContext, verb: &str, target: &str) -> bool {
        if self.read_only() {
            let why = self.refusal(cx.services);
            self.audit(cx.services).refused(verb, target, "", &why);
            cx.toast(ToastLevel::Error, why);
            return false;
        }
        true
    }

    fn open_status(&mut self, cx: &mut ToolContext) {
        let item = self.state.item.as_deref().unwrap_or_default();
        if !self.guard(cx, "change status", item) || !self.shared.lock().caps.transition {
            return;
        }
        let Some(key) = self.state.item.clone() else {
            cx.toast(ToastLevel::Info, cx.services.t("tracker-select-first"));
            return;
        };
        self.pane = Pane::Status;
        self.send(Cmd::Transitions(key));
    }

    fn open_edit(&mut self, cx: &mut ToolContext) {
        let open = if self.is_pages() {
            &self.state.page
        } else {
            &self.state.item
        };
        if !self.guard(cx, "edit", open.as_deref().unwrap_or_default()) {
            return;
        }
        if self.is_pages() {
            if let Some(p) = self.page()
                && p.read_only.is_none()
            {
                self.page_edit = Some(PageDraft {
                    body: p.body.clone(),
                    page: p,
                    review: false,
                });
            }
            return;
        }
        let Some(d) = self.detail() else {
            cx.toast(ToastLevel::Info, cx.services.t("tracker-select-first"));
            return;
        };
        self.edit = Some(EditDraft {
            key: d.item.key.clone(),
            was: Fields::of(&d),
            now: Fields::of(&d),
            lossy: d.lossy.clone(),
            review: false,
        });
        // The server's lists for Assignee and Priority (FEAT-0095); until
        // they arrive, or if they never do, the fields take typed text.
        let project = self.profile_project(cx.services);
        self.shared.lock().form = None;
        self.send(Cmd::Fields(project));
        self.pane = Pane::Edit;
    }

    /// The profile's default project (Jira key, Redmine identifier), which
    /// is what the create form and the people list are asked for.
    fn profile_project(&self, s: &Services) -> String {
        self.state
            .conn_id
            .as_ref()
            .and_then(|id| {
                s.connections
                    .read()
                    .by_id(id)
                    .map(|c| TrackerFields::from_table(&c.kind, &c.fields).project)
            })
            .unwrap_or_default()
    }

    fn open_new(&mut self, cx: &mut ToolContext) {
        let caps = self.shared.lock().caps;
        if !caps.create || !self.guard(cx, "create", "") {
            return;
        }
        let project = self.profile_project(cx.services);
        self.new = Some(NewItem {
            project: if wants_repo(&self.kind) || self.kind == "gitlab-issues" {
                String::new()
            } else {
                project.clone()
            },
            ..Default::default()
        });
        self.shared.lock().form = None;
        self.send(Cmd::Fields(project));
        self.pane = Pane::New;
    }

    fn open_browser(&mut self, cx: &mut ToolContext) {
        let url = if self.is_pages() {
            self.page().map(|p| p.url)
        } else {
            self.detail().map(|d| d.item.url).or_else(|| {
                let key = self.state.item.as_ref()?;
                let sh = self.shared.lock();
                sh.found
                    .as_ref()?
                    .items
                    .iter()
                    .find(|i| &i.key == key)
                    .map(|i| i.url.clone())
            })
        };
        if let Some(url) = url.filter(|u| !u.is_empty()) {
            cx.open("browser", Some(OpenRequest::Url { url }));
        }
    }

    /// Keep the saved queries in the profile, where every tab of this
    /// tracker finds them.
    fn save_queries(&mut self, s: &Services) -> Result<(), String> {
        let Some(id) = self.state.conn_id.clone() else {
            return Ok(());
        };
        let mut c = s
            .connections
            .read()
            .by_id(&id)
            .cloned()
            .ok_or_else(|| s.t("tracker-no-profile"))?;
        let mut f = TrackerFields::from_table(&c.kind, &c.fields);
        f.queries = self.queries.clone();
        f.write_into(&mut c.fields);
        s.connections.write().upsert(c).map_err(|e| e.to_string())
    }
}

/// The address of an issue: this, its connection's id and its key.
const ISSUE_URI: &str = "issue://";

impl Tool for TrackerTool {
    fn wants_home_tab(&self) -> bool {
        true
    }

    fn home_is_dashboard(&self) -> bool {
        true
    }

    fn subtitle(&self) -> Option<String> {
        Some(self.address.clone()).filter(|s| !s.is_empty())
    }

    fn descriptor(&self) -> &ToolDescriptor {
        &DESCRIPTOR
    }

    fn title(&self) -> std::borrow::Cow<'_, str> {
        if self.conn_name.is_empty() {
            std::borrow::Cow::Borrowed("Tracker")
        } else {
            std::borrow::Cow::Borrowed(&self.conn_name)
        }
    }

    fn current_connection(&self) -> Option<&str> {
        self.state.conn_id.as_deref()
    }

    /// The open issue, for the notes about it (FEAT-0242).
    fn note_subject(&self) -> Option<hs_core::tool::NoteSubject> {
        let conn = self.state.conn_id.clone()?;
        let key = self.state.item.clone()?;
        let title = match self.detail() {
            Some(d) => format!("{key} {}", d.item.summary),
            None => key.clone(),
        };
        Some(hs_core::tool::NoteSubject {
            uri: format!("{ISSUE_URI}{conn}/{key}"),
            title,
            connection: Some(conn),
            file: None,
        })
    }

    /// A tab on an issue's connection takes the request for the issue.
    fn uri_affinity(&self, uri: &str) -> Option<u8> {
        let (conn, _) = uri.strip_prefix(ISSUE_URI)?.split_once('/')?;
        (self.state.conn_id.as_deref() == Some(conn)).then_some(0)
    }

    fn header(&self) -> Option<hs_core::tool::ToolHeader> {
        if self.conn_name.is_empty() {
            return None;
        }
        let info = self.shared.lock().info.clone();
        Some(
            hs_ui::icons::conn_icon(&self.kind, "")
                .header(self.conn_name.clone())
                .plain(if info.product.is_empty() {
                    hs_core::connections::kind_label(&self.kind).to_string()
                } else {
                    info.product
                })
                .fact("Version", info.version)
                // The kind is already in the band; the place is what is left.
                .fact(
                    "Server",
                    self.address
                        .split_once(" · ")
                        .map(|(_, place)| place)
                        .unwrap_or(&self.address)
                        .to_string(),
                ),
        )
    }

    fn tab_icon(&self) -> Option<&'static str> {
        (!self.kind.is_empty()).then(|| hs_ui::icons::connection_icon(&self.kind, ""))
    }

    /// The product's logo on the tab, where it has one (CR-0036).
    fn tab_icon_uri(&self) -> Option<String> {
        self.tab_icon()?;
        hs_ui::icons::conn_icon(&self.kind, "").uri()
    }

    /// The product's colour for the tab's glyph, where it has no logo.
    fn tab_icon_colour(&self) -> Option<egui::Color32> {
        self.tab_icon()?;
        hs_ui::icons::conn_icon(&self.kind, "").brand()
    }

    fn on_event(&mut self, ev: &hs_core::events::Event, cx: &mut ToolContext) {
        match ev {
            hs_core::events::Event::ConnectionsChanged => {
                let Some(id) = self.state.conn_id.clone() else {
                    return;
                };
                let changed = {
                    let conns = cx.services.connections.read();
                    let Some(c) = conns.by_id(&id) else {
                        return;
                    };
                    self.conn_name = c.name.clone();
                    self.queries = TrackerFields::from_table(&c.kind, &c.fields).queries;
                    self.connected_as.as_ref() != Some(&ConnectedAs::of(c))
                };
                // An edit of the profile's connection, environment or
                // Read-Only reaches an open tab at once (BUG-0065), and
                // locks Allow Writes again, as in Identity.
                if changed && self.connected_as.is_some() {
                    self.writes_unlocked = false;
                    self.connect(cx.services);
                }
            }
            hs_core::events::Event::VaultUnlocked if self.waiting_for_vault => {
                self.connect(cx.services);
            }
            _ => {}
        }
    }

    fn save_state(&self) -> serde_json::Value {
        serde_json::to_value(&self.state).unwrap_or(serde_json::Value::Null)
    }

    fn open(&mut self, item: OpenRequest, cx: &mut ToolContext) -> bool {
        match item {
            OpenRequest::Connection { id } => {
                if let Some(old) = self.state.conn_id.take() {
                    FIGURES.lock().remove(&old);
                }
                self.state = State {
                    conn_id: Some(id),
                    ..Default::default()
                };
                self.query_text.clear();
                self.comment.clear();
                self.connect(cx.services);
                true
            }
            // An issue a note is about: conn id, then its key.
            OpenRequest::File { uri, .. } => {
                let Some((conn, key)) = uri
                    .strip_prefix(ISSUE_URI)
                    .and_then(|rest| rest.split_once('/'))
                else {
                    return false;
                };
                if self.state.conn_id.as_deref() == Some(conn) {
                    self.select(key.to_string());
                    return true;
                }
                let known = cx.services.connections.read().by_id(conn).is_some();
                if known {
                    self.state = State {
                        conn_id: Some(conn.to_string()),
                        item: Some(key.to_string()),
                        ..Default::default()
                    };
                    self.connect(cx.services);
                }
                known
            }
            _ => false,
        }
    }

    fn commands(&self) -> Vec<CommandDescriptor> {
        let c = |id: &str, title: &str, key: Option<&str>| CommandDescriptor {
            id: id.into(),
            title: title.into(),
            shortcut_action: key.map(String::from),
        };
        vec![
            c("tracker.refresh", "Tracker: Refresh", Some("run.alt")),
            c("tracker.search", "Tracker: Search…", Some("tracker.search")),
            c("tracker.new", "Tracker: New Item…", Some("tracker.new")),
            c(
                "tracker.transition",
                "Tracker: Change Status…",
                Some("tracker.transition"),
            ),
            c(
                "tracker.start",
                "Tracker: Start Work…",
                Some("tracker.start"),
            ),
            c("tracker.edit", "Tracker: Edit…", None),
            c("tracker.comment", "Tracker: Comment…", None),
            c("tracker.browser", "Tracker: Open in Browser", None),
            c("tracker.add", "Tracker: Add Tracker", None),
            c("tracker.reconnect", "Tracker: Reconnect", None),
            c("tracker.ai", "Tracker: AI Assistant", None),
            c(
                "tracker.projects",
                "Tracker: Show or Hide Projects",
                Some("tracker.projects"),
            ),
            c(
                "tracker.builder",
                "Tracker: Search Builder",
                Some("tracker.builder"),
            ),
        ]
    }

    fn run_command(&mut self, id: &str, cx: &mut ToolContext) -> bool {
        // A shortcut or the palette sends a verb without a control.
        self.follow_environment(cx.services);
        match id {
            "tracker.refresh" | "run.alt" => {
                self.refresh();
                true
            }
            "tracker.search" => {
                if self.is_pages() {
                    self.state.searching = true;
                }
                self.focus_query = true;
                true
            }
            "tracker.new" => {
                self.open_new(cx);
                true
            }
            "tracker.transition" => {
                self.open_status(cx);
                true
            }
            "tracker.start" => {
                self.open_start(cx);
                true
            }
            "tracker.edit" => {
                self.open_edit(cx);
                true
            }
            "tracker.comment" => {
                let item = self.state.item.as_deref().unwrap_or_default();
                if self.guard(cx, "comment", item) {
                    self.pane = Pane::View;
                    self.focus_comment = true;
                }
                true
            }
            "tracker.browser" => {
                self.open_browser(cx);
                true
            }
            "tracker.add" => {
                cx.actions.push(Action::RunCommand {
                    id: "settings:tracker:new".into(),
                });
                true
            }
            "tracker.reconnect" => {
                self.connect(cx.services);
                true
            }
            "tracker.ai" => {
                self.assistant.toggle("Tracker");
                true
            }
            "tracker.projects" => {
                self.state.hide_projects = !self.state.hide_projects;
                true
            }
            "tracker.builder" => {
                self.state.builder = !self.state.builder;
                true
            }
            _ => false,
        }
    }

    fn sidebar(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) -> bool {
        let s = cx.services;
        let theme = Theme::from_settings(&s.settings.read().appearance);
        if form::sidebar_head(
            ui,
            &theme,
            &s.t("tracker-trackers"),
            &[hs_ui::form::SideAction {
                icon: ph::PLUS,
                label: &s.t("tracker-add"),
                tip: "",
            }],
        )
        .is_some()
        {
            cx.actions.push(Action::RunCommand {
                id: "settings:tracker:new".into(),
            });
        }
        let profiles: Vec<(String, String, String, bool, hs_ui::icons::ConnIcon)> = {
            let conns = s.connections.read();
            conns
                .of_tracker_kinds()
                .map(|c| {
                    (
                        c.id.clone(),
                        c.name.clone(),
                        TrackerFields::from_table(&c.kind, &c.fields).label_for(&c.kind),
                        c.pinned,
                        hs_ui::icons::conn_icon(&c.kind, ""),
                    )
                })
                .collect()
        };
        if profiles.is_empty() {
            form::note(ui, &theme, ph::LIGHTBULB, &s.t("tracker-none"));
            return true;
        }
        egui::ScrollArea::vertical()
            .id_salt("tracker-trackers")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let mut reorder = hs_ui::reorder::Reorder::new("tracker-trackers");
                let mut open: Option<(String, bool)> = None;
                let mut pin: Option<(String, bool)> = None;
                let mut edit: Option<String> = None;
                let mut remove: Option<String> = None;
                for (i, (id, name, label, pinned, icon)) in profiles.iter().enumerate() {
                    let selected = self.state.conn_id.as_deref() == Some(id.as_str());
                    reorder.row(ui, i, |ui| {
                        let row = form::connection_row(
                            ui,
                            &theme,
                            selected,
                            *icon,
                            name,
                            Some(label),
                            *pinned,
                            form::RowMenuLabels {
                                pin: &s.t("conn-pin-home"),
                                unpin: &s.t("conn-unpin-home"),
                                edit: &s.t("conn-edit"),
                                remove: &s.t("conn-remove"),
                            },
                        );
                        if row.response.tip(s.t("tracker-open")).clicked() {
                            open = Some((id.clone(), selected));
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
                    cx.toast(ToastLevel::Error, e.to_string());
                }
                if let Some(id) = edit {
                    cx.actions.push(Action::RunCommand {
                        id: format!("settings:connection:{id}"),
                    });
                }
                // Remove From List: the shell asks first (FEAT-0094).
                if let Some(id) = remove {
                    cx.actions.push(Action::RunCommand {
                        id: format!("connection:remove:{id}"),
                    });
                }
                if let Some((from, to)) = reorder.finish(ui, theme.accent) {
                    if let Err(e) =
                        s.connections
                            .write()
                            .reorder(hs_core::connections::TRACKER_KINDS, from, to)
                    {
                        cx.toast(ToastLevel::Error, e.to_string());
                    }
                    ui.ctx().request_repaint();
                }
                if let Some((id, selected)) = open
                    && !selected
                {
                    cx.open("tracker", Some(OpenRequest::Connection { id }));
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
        if self.state.conn_id.is_some() && !cx.is_home {
            let (caps, busy, ready) = {
                let sh = self.shared.lock();
                (
                    sh.caps,
                    sh.busy.is_some(),
                    matches!(sh.status, Some(Status::Ready)),
                )
            };
            // The projects column's toggle comes first (CR-0073).
            if !self.is_pages() {
                let mut shown = !self.state.hide_projects;
                hs_ui::toolbar::toggle(
                    ui,
                    &theme,
                    &mut shown,
                    ph::SIDEBAR_SIMPLE,
                    &s.t("tracker-projects"),
                )
                .tip(s.t("tracker-projects-tip"));
                self.state.hide_projects = !shown;
                ui.separator();
            }
            if hs_ui::toolbar::btn_enabled(
                ui,
                &theme,
                ready && !busy,
                ph::ARROWS_CLOCKWISE,
                &s.t("tracker-refresh"),
            )
            .tip(s.t("tracker-refresh-tip"))
            .clicked()
            {
                self.refresh();
            }
            ui.separator();
            let reason = self.refusal(s);
            let ro = self.read_only();
            if self.is_pages() {
                let page = self.page();
                let editable = page.as_ref().is_some_and(|p| p.read_only.is_none());
                if hs_ui::toolbar::btn_enabled(
                    ui,
                    &theme,
                    ready && editable && !ro && self.page_edit.is_none(),
                    ph::PENCIL_SIMPLE,
                    &s.t("tracker-edit"),
                )
                .tip(s.t("tracker-edit-page-tip"))
                .tip_disabled(if ro {
                    reason.clone()
                } else if page.is_some() {
                    s.t("tracker-page-read-only")
                } else {
                    s.t("tracker-select-page")
                })
                .clicked()
                {
                    self.open_edit(cx);
                }
            } else {
                let has_item = self.detail().is_some();
                let blocked = if ro {
                    reason.clone()
                } else {
                    s.t("tracker-select-first")
                };
                if caps.transition
                    && hs_ui::toolbar::btn_enabled(
                        ui,
                        &theme,
                        ready && has_item && !ro,
                        ph::ARROW_FAT_LINES_RIGHT,
                        &s.t("tracker-status"),
                    )
                    .tip(s.t("tracker-status-tip"))
                    .tip_disabled(blocked.clone())
                    .clicked()
                {
                    self.open_status(cx);
                }
                if hs_ui::toolbar::btn_enabled(
                    ui,
                    &theme,
                    ready && has_item,
                    ph::GIT_BRANCH,
                    &s.t("tracker-start"),
                )
                .tip(s.t("tracker-start-tip"))
                .tip_disabled(s.t("tracker-select-first"))
                .clicked()
                {
                    self.open_start(cx);
                }
                if caps.edit
                    && hs_ui::toolbar::btn_enabled(
                        ui,
                        &theme,
                        ready && has_item && !ro,
                        ph::PENCIL_SIMPLE,
                        &s.t("tracker-edit"),
                    )
                    .tip(s.t("tracker-edit-tip"))
                    .tip_disabled(blocked)
                    .clicked()
                {
                    self.open_edit(cx);
                }
                if caps.create
                    && hs_ui::toolbar::btn_enabled(
                        ui,
                        &theme,
                        ready && !ro,
                        ph::PLUS,
                        &s.t("tracker-new"),
                    )
                    .tip(s.t("tracker-new-tip"))
                    .tip_disabled(reason)
                    .clicked()
                {
                    self.open_new(cx);
                }
            }
            ui.separator();
            if hs_ui::toolbar::btn_enabled(
                ui,
                &theme,
                self.state.item.is_some() || self.state.page.is_some(),
                ph::ARROW_SQUARE_OUT,
                &s.t("tracker-browser"),
            )
            .tip(s.t("tracker-browser-tip"))
            .clicked()
            {
                self.open_browser(cx);
            }
            if self.can_unlock() {
                ui.separator();
                let label = s
                    .i18n
                    .t_args("tracker-protected", &[("env", &self.env_name)]);
                if ui
                    .button(format!("{} {label}", ph::LOCK))
                    .tip(s.t("tracker-unlock-hint"))
                    .clicked()
                {
                    self.ask_allow_writes();
                }
            }
            self.allow_writes_question(ui.ctx(), s, &theme);
        }
        hs_ui::toolbar::hard_right(ui, |ui| {
            if hs_ui::toolbar::btn(ui, &theme, ph::SPARKLE, &s.t("ai-assistant"))
                .tip(s.t("ai-shared-button-tip"))
                .clicked()
            {
                self.assistant.toggle("Tracker");
            }
        });
    }

    fn ui(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        self.follow_environment(cx.services);
        let (mut content, assistant_rect) =
            hs_ui::ai_assistant::split_for_assistant(ui, self.assistant.open);
        self.body(&mut content, cx);
        self.assistant_column(ui, assistant_rect, cx);
    }
}

impl TrackerTool {
    fn dashboard(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        let s = cx.services;
        let theme = Theme::from_settings(&s.settings.read().appearance);
        let tabs = s.open_tabs.of("tracker");
        let saved: Vec<hs_ui::dashboard::Entry> = {
            let conns = s.connections.read();
            conns
                .of_tracker_kinds()
                .map(|c| hs_ui::dashboard::Entry {
                    id: c.id.clone(),
                    name: c.name.clone(),
                    detail: TrackerFields::from_table(&c.kind, &c.fields).label_for(&c.kind),
                    icon: hs_ui::icons::conn_icon(&c.kind, "").glyph.to_string(),
                    image: hs_ui::icons::conn_icon(&c.kind, "").uri(),
                    tint: hs_ui::icons::conn_icon(&c.kind, "").fixed_colour(&theme),
                })
                .collect()
        };
        let (mine, due) = FIGURES
            .lock()
            .values()
            .fold((0, 0), |(m, d), (a, b)| (m + a, d + b));
        let labels = hs_ui::dashboard::DashboardLabels {
            open_heading: &s.t("dash-open"),
            nothing_open: &s.t("dash-nothing-open"),
            no_preview: &s.t("dash-no-preview"),
        };
        let page = hs_ui::dashboard::Page {
            icon: DESCRIPTOR.icon,
            title: &s.t("tool-tracker"),
            subtitle: &s.t("tracker-dashboard-sub"),
            saved: &s.t("tracker-saved"),
            empty: &s.t("tracker-none"),
            start_here: Some(&s.t("dash-start-here")),
            salt: "tracker-dashboard",
            tabs: &tabs,
            labels: &labels,
            extra: None,
            entry_menu: None,
        };
        let pick = hs_ui::dashboard::saved_dashboard(
            ui,
            &theme,
            &page,
            &[
                hs_ui::dashboard::Stat {
                    icon: ph::PLUGS_CONNECTED,
                    value: &saved.len().to_string(),
                    label: &s.t("tracker-stat-trackers"),
                    picture: None,
                },
                hs_ui::dashboard::Stat {
                    icon: ph::USER,
                    value: &mine.to_string(),
                    label: &s.t("tracker-stat-mine"),
                    picture: None,
                },
                hs_ui::dashboard::Stat {
                    icon: ph::CALENDAR,
                    value: &due.to_string(),
                    label: &s.t("tracker-stat-due"),
                    picture: None,
                },
                hs_ui::dashboard::Stat {
                    icon: ph::COLUMNS,
                    value: &tabs.len().to_string(),
                    label: &s.t("dash-open-tabs"),
                    picture: None,
                },
            ],
            &[format!("{} {}", ph::PLUS, s.t("tracker-add"))],
            &saved,
        );
        match pick {
            Some(hs_ui::dashboard::Pick::Action(_)) => {
                cx.actions.push(Action::RunCommand {
                    id: "settings:tracker:new".into(),
                });
            }
            Some(hs_ui::dashboard::Pick::Open(id)) => {
                cx.open("tracker", Some(OpenRequest::Connection { id }));
            }
            // No second grid on this dashboard (CR-0056).
            Some(hs_ui::dashboard::Pick::OpenExtra(_)) => {}
            Some(hs_ui::dashboard::Pick::Menu(_)) => {}
            Some(hs_ui::dashboard::Pick::Focus(tab_id)) => {
                cx.actions.push(Action::FocusTab { tab_id });
            }
            None => {}
        }
    }

    fn body(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        if cx.is_home {
            self.dashboard(ui, cx);
            return;
        }
        let s = cx.services;
        let theme = Theme::from_settings(&s.settings.read().appearance);
        let toasts: Vec<(bool, String)> = std::mem::take(&mut self.shared.lock().toasts);
        for (ok, text) in toasts {
            cx.toast(
                if ok {
                    ToastLevel::Success
                } else {
                    ToastLevel::Error
                },
                hs_core::fmt::sentence(&text),
            );
        }
        if self.state.conn_id.is_none() {
            form::note(ui, &theme, ph::PLUGS_CONNECTED, &s.t("tracker-pick-hint"));
            return;
        }
        if let Some(e) = self.conn_error.clone() {
            form::note(ui, &theme, ph::WARNING, &e);
            if ui
                .button(format!("{} {}", ph::ARROWS_CLOCKWISE, s.t("tracker-retry")))
                .clicked()
            {
                self.connect(s);
            }
            return;
        }
        let status = self.shared.lock().status.clone();
        match status {
            Some(Status::Connecting) | None => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(s.t("tracker-connecting"));
                });
                return;
            }
            Some(Status::Failed(e)) => {
                form::note(ui, &theme, ph::WARNING, &hs_core::fmt::sentence(&e));
                if ui
                    .button(format!("{} {}", ph::ARROWS_CLOCKWISE, s.t("tracker-retry")))
                    .clicked()
                {
                    self.connect(s);
                }
                return;
            }
            Some(Status::Ready) => {}
        }
        // The first query, once the driver has said what it is.
        if self.state.query.is_empty() && self.last_poll.is_none() {
            self.query_text = self.shared.lock().default_query.clone();
            self.search();
        }
        if self.is_pages() && self.shared.lock().spaces.is_none() && !self.state.searching {
            self.shared.lock().spaces = Some(Ok(Vec::new()));
            self.send(Cmd::Spaces);
        }
        // Re-read while the tab is drawn, never while it is not
        // (docs/tools/tracker.md §7).
        let poll = Duration::from_secs(u64::from(s.settings.read().tracker.poll_secs.max(10)));
        if self.last_poll.is_none_or(|t| t.elapsed() >= poll) {
            self.refresh();
        }
        ui.ctx().request_repaint_after(poll);
        // The dashboard's figures follow what this tab last counted.
        if let Some(id) = &self.state.conn_id {
            let sh = self.shared.lock();
            let (today, week_end) = week();
            let due = sh
                .found
                .as_ref()
                .map(|f| {
                    f.items
                        .iter()
                        .filter(|i| !i.due.is_empty() && i.due >= today && i.due <= week_end)
                        .count()
                })
                .unwrap_or(0);
            FIGURES
                .lock()
                .insert(id.clone(), (sh.mine.unwrap_or(0), due));
        }
        // A restored tab reads its item or page once by itself.
        let want = if self.is_pages() {
            self.state.page.clone()
        } else {
            self.state.item.clone()
        };
        if let Some(k) = want
            && self.requested.as_ref() != Some(&k)
        {
            if self.is_pages() {
                self.open_page(k);
            } else {
                self.select(k);
            }
        }
        self.poll_start(cx);
        // A new item, once created, is the one selected.
        if let Some(key) = self.shared.lock().created.take() {
            self.state.item = Some(key.clone());
            self.requested = Some(key);
            self.pane = Pane::View;
            self.new = None;
        }
        // The query the search builder made shows in the bar, where it can
        // be read, edited and saved (FEAT-0124).
        if let Some(q) = self.shared.lock().built.take() {
            self.state.query = q.clone();
            self.query_text = q;
        }
        // The projects column, hidden from the toolbar's first item
        // (FEAT-0122); a hidden column is not drawn, so egui keeps its width.
        if !self.is_pages() && !self.state.hide_projects {
            if !self.projects_asked {
                self.projects_asked = true;
                self.send(Cmd::Projects);
            }
            egui::Panel::left(ui.id().with("tracker-projects"))
                .resizable(true)
                .default_size(240.0)
                .size_range(180.0..=420.0)
                .show(ui, |ui| {
                    form::pane(ui, |ui| self.projects(ui, &theme, s));
                });
        }
        // Wide enough for the six columns; the item takes the rest.
        let mut left = (ui.available_width() * 0.5).clamp(320.0, 720.0);
        if self.is_pages() {
            // Never narrower than Browse / Search, whole (CR-0069).
            let [browse, search] = Self::pages_labels(s);
            left = left.max(hs_ui::tabs::segmented_min_width(
                ui,
                &[&browse, &search],
                &[],
                &[],
            ));
        }
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(left);
                if self.is_pages() && !self.state.searching {
                    self.page_tree(ui, &theme, s);
                } else {
                    self.items(ui, &theme, cx);
                }
            });
            ui.separator();
            ui.vertical(|ui| {
                if self.is_pages() {
                    self.page_pane(ui, &theme, cx);
                } else {
                    match self.pane {
                        Pane::View => self.item_pane(ui, &theme, cx),
                        Pane::Status => self.status_pane(ui, &theme, cx),
                        Pane::Edit => self.edit_pane(ui, &theme, cx),
                        Pane::New => self.new_pane(ui, &theme, cx),
                        Pane::Start => self.start_pane(ui, &theme, cx),
                    }
                }
            });
        });
    }

    /// The labels of Browse and Search, Confluence's left-pane tabs.
    fn pages_labels(s: &Services) -> [String; 2] {
        [
            format!("{} {}", ph::TREE_STRUCTURE, s.t("tracker-browse")),
            format!("{} {}", ph::MAGNIFYING_GLASS, s.t("tracker-search")),
        ]
    }

    /// Browse and Search, for Confluence's left pane: shared segmented
    /// tabs, so the pair never overflows the column (CR-0069).
    fn pages_mode(&mut self, ui: &mut egui::Ui, theme: &Theme, s: &Services) {
        let [browse, search] = Self::pages_labels(s);
        if let Some(i) = hs_ui::tabs::segmented(
            ui,
            theme,
            &[&browse, &search],
            &[],
            &[],
            usize::from(self.state.searching),
        ) {
            self.state.searching = i == 1;
        }
        ui.add_space(4.0);
    }

    fn query_bar(&mut self, ui: &mut egui::Ui, s: &Services, cx: &mut ToolContext) {
        let mut go = false;
        let mut save = false;
        let mut remove: Option<usize> = None;
        let mut pick: Option<String> = None;
        // Field height for the icon buttons too, so they line up with the
        // query field beside them.
        hs_ui::form::centred_row(ui, |ui| {
            let width = (ui.available_width() - 260.0).max(120.0);
            let r = ui.add(
                hs_ui::form::line_edit(&mut self.query_text)
                    .hint_text(s.t(match self.kind.as_str() {
                        "jira" => "tracker-query-hint-jql",
                        "confluence" => "tracker-query-hint-cql",
                        "redmine" => "tracker-query-hint-redmine",
                        _ => "tracker-query-hint-forge",
                    }))
                    .desired_width(width)
                    .font(egui::TextStyle::Monospace),
            );
            if self.focus_query {
                r.request_focus();
                self.focus_query = false;
            }
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                go = true;
            }
            if ui
                .button(format!(
                    "{} {}",
                    ph::MAGNIFYING_GLASS,
                    s.t("tracker-search")
                ))
                .tip(s.t("tracker-search-tip"))
                .clicked()
            {
                go = true;
            }
            ui.menu_button(
                format!("{} {}", ph::BOOKMARK_SIMPLE, s.t("tracker-queries")),
                |ui| {
                    if self.queries.is_empty() {
                        ui.weak(s.t("tracker-no-saved-queries"));
                    }
                    for (i, q) in self.queries.iter().enumerate() {
                        ui.horizontal(|ui| {
                            let r = ui.button(format!("{} {q}", ph::MAGNIFYING_GLASS));
                            if r.clicked() {
                                pick = Some(q.clone());
                                ui.close();
                            }
                            // Delete from a right-click too, behind the same
                            // confirmation (CR-0067).
                            r.context_menu(|ui| {
                                if ui
                                    .button(format!(
                                        "{} {}",
                                        ph::TRASH,
                                        s.t("tracker-delete-query")
                                    ))
                                    .clicked()
                                {
                                    remove = Some(i);
                                    ui.close();
                                }
                            });
                            if ui
                                .small_button(ph::TRASH)
                                .tip(s.t("tracker-remove-query"))
                                .clicked()
                            {
                                remove = Some(i);
                            }
                        });
                    }
                    ui.separator();
                    if ui
                        .add_enabled(
                            !self.query_text.trim().is_empty()
                                && !self.queries.contains(&self.query_text.trim().to_string()),
                            egui::Button::new(format!(
                                "{} {}",
                                ph::PLUS,
                                s.t("tracker-save-query")
                            )),
                        )
                        .clicked()
                    {
                        save = true;
                        ui.close();
                    }
                },
            )
            .response
            .tip(s.t("tracker-saved-queries"));
        });
        if let Some(q) = pick {
            self.query_text = q;
            go = true;
        }
        if remove.is_some() {
            self.confirm_query = remove;
        }
        let mut delete = None;
        if let Some(i) = self.confirm_query
            && let Some(q) = self.queries.get(i)
        {
            match hs_ui::dialog::confirm(
                ui.ctx(),
                &Theme::from_settings(&s.settings.read().appearance),
                "tracker-delete-query",
                &s.t("tracker-delete-query"),
                &s.i18n
                    .t_args("tracker-delete-query-body", &[("query", q.as_str())]),
                &format!("{} {}", ph::TRASH, s.t("delete")),
                &s.t("cancel"),
                true,
            ) {
                hs_ui::dialog::DialogResult::Ok => {
                    delete = Some(i);
                    self.confirm_query = None;
                }
                hs_ui::dialog::DialogResult::Cancel => self.confirm_query = None,
                hs_ui::dialog::DialogResult::Open => {}
            }
        } else {
            self.confirm_query = None;
        }
        if save || delete.is_some() {
            if save {
                self.queries.push(self.query_text.trim().to_string());
            }
            if let Some(i) = delete {
                self.queries.remove(i);
            }
            if let Err(e) = self.save_queries(s) {
                cx.toast(ToastLevel::Error, e);
            }
        }
        if go {
            self.search();
        }
    }

    /// The projects column (FEAT-0122): All Projects, then each project
    /// the server lists, narrowed by the filter; a click runs the list for
    /// that project.
    fn projects(&mut self, ui: &mut egui::Ui, theme: &Theme, s: &Services) {
        ui.strong(s.t("tracker-projects"));
        ui.add_space(form::PANE_GAP);
        ui.add(
            form::line_edit(&mut self.project_filter)
                .hint_text(s.t("tracker-projects-filter"))
                .desired_width(f32::INFINITY),
        );
        ui.add_space(form::PANE_GAP);
        let listed = self.shared.lock().projects.clone();
        let projects = match listed {
            None => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(s.t("tracker-projects-loading"));
                });
                return;
            }
            Some(Err(e)) => {
                form::note(ui, theme, ph::WARNING, &hs_core::fmt::sentence(&e));
                return;
            }
            Some(Ok(p)) => p,
        };
        if projects.is_empty() {
            form::hint(ui, theme, &s.t("tracker-projects-none"));
            return;
        }
        let needle = self.project_filter.trim().to_lowercase();
        let material = s.settings.read().appearance.material_icons("tracker");
        let folder = hs_ui::fileicons::item_icon(material, "folder", ph::FOLDER);
        let all = hs_ui::fileicons::item_icon(material, "folder", ph::STACK);
        let mut picked: Option<Option<String>> = None;
        egui::ScrollArea::vertical()
            .id_salt("tracker-projects-list")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if form::list_row_icon(
                    ui,
                    theme,
                    self.state.project.is_none(),
                    &all,
                    &s.t("tracker-projects-all"),
                    None,
                )
                .clicked()
                {
                    picked = Some(None);
                }
                for p in &projects {
                    if !needle.is_empty()
                        && !p.name.to_lowercase().contains(&needle)
                        && !p.key.to_lowercase().contains(&needle)
                    {
                        continue;
                    }
                    let selected = self.state.project.as_deref() == Some(p.key.as_str());
                    if form::list_row_icon(ui, theme, selected, &folder, &p.name, Some(&p.key))
                        .clicked()
                    {
                        picked = Some(Some(p.key.clone()));
                    }
                }
            });
        if let Some(p) = picked {
            self.pick_project(p);
        }
    }

    /// The search builder (FEAT-0124): a dropdown per field, filled from
    /// the server, that writes this kind's own query into the bar and runs
    /// it. Folded under its heading until opened.
    fn builder(&mut self, ui: &mut egui::Ui, theme: &Theme, s: &Services) {
        let mut open = self.state.builder;
        form::centred_row(ui, |ui| {
            hs_ui::toolbar::toggle(ui, theme, &mut open, ph::FUNNEL, &s.t("tracker-builder"))
                .tip(s.t("tracker-builder-tip"));
        });
        self.state.builder = open;
        if !open {
            ui.add_space(form::PANE_GAP);
            return;
        }
        let project = self.state.picks.project.clone();
        let filters = {
            let sh = self.shared.lock();
            sh.filters.clone().filter(|f| f.key == project)
        };
        let lists = match filters {
            Some(f) => f.result.unwrap_or_default(),
            None => {
                // Asked once per project: the placeholder stops a repeat
                // while the answer is on its way.
                self.shared.lock().filters = Some(runner::For {
                    key: project.clone(),
                    result: Ok(Default::default()),
                });
                self.send(Cmd::Filters(project));
                Default::default()
            }
        };
        ui.add_space(form::PANE_GAP);
        let mut run = false;
        let p = &mut self.state.picks;
        form::field_grid(ui, "tracker-builder", |ui| {
            let rows: [(&str, &mut String, &Vec<String>); 5] = [
                ("tracker-builder-status", &mut p.status, &lists.statuses),
                (
                    "tracker-builder-assignee",
                    &mut p.assignee,
                    &lists.assignees,
                ),
                ("tracker-builder-author", &mut p.author, &lists.authors),
                ("tracker-builder-kind", &mut p.kind, &lists.kinds),
                (
                    "tracker-builder-priority",
                    &mut p.priority,
                    &lists.priorities,
                ),
            ];
            for (key, value, options) in rows {
                form::label(ui, &s.t(key));
                form::pick_field(ui, theme, value, options, &s.t("tracker-builder-any"));
                ui.end_row();
            }
            form::label(ui, &s.t("tracker-builder-text"));
            let r = form::text_field(ui, &mut p.text, &s.t("tracker-builder-text-hint"));
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                run = true;
            }
            ui.end_row();
        });
        ui.add_space(form::ROW_GAP);
        ui.horizontal_wrapped(|ui| {
            if form::primary_button(
                ui,
                theme,
                &format!("{} {}", ph::MAGNIFYING_GLASS, s.t("tracker-builder-run")),
            )
            .clicked()
            {
                run = true;
            }
            ui.add_space(form::BUTTON_GAP);
            if form::button(ui, theme, ph::BROOM, &s.t("tracker-builder-clear")).clicked() {
                let project = std::mem::take(&mut self.state.picks.project);
                self.state.picks = crate::driver::Picks {
                    project,
                    ..Default::default()
                };
                run = true;
            }
        });
        ui.add_space(form::PANE_GAP);
        if run {
            let picks = self.state.picks.clone();
            self.build(picks);
        }
    }

    fn items(&mut self, ui: &mut egui::Ui, theme: &Theme, cx: &mut ToolContext) {
        let s = cx.services;
        if self.is_pages() {
            self.pages_mode(ui, theme, s);
        }
        ui.add_space(form::PANE_GAP);
        self.query_bar(ui, s, cx);
        ui.add_space(form::PANE_GAP);
        if !self.is_pages() && self.shared.lock().has_builder {
            self.builder(ui, theme, s);
        }
        let (found, error, busy) = {
            let sh = self.shared.lock();
            (sh.found.clone(), sh.found_error.clone(), sh.busy)
        };
        ui.horizontal(|ui| {
            ui.strong(s.t(if self.is_pages() {
                "tracker-pages"
            } else {
                "tracker-items"
            }));
            if let Some(f) = &found {
                let count = match f.total {
                    Some(t) => s.i18n.t_args(
                        "tracker-count-of",
                        &[
                            ("shown", &f.items.len().to_string()),
                            ("total", &t.to_string()),
                        ],
                    ),
                    None => f.items.len().to_string(),
                };
                ui.weak(count);
            }
            if let Some(b) = busy {
                ui.spinner();
                ui.weak(s.t(b));
            }
        });
        ui.add_space(form::PANE_GAP);
        if let Some(e) = &error {
            form::note(ui, theme, ph::WARNING, &hs_core::fmt::sentence(e));
        }
        let Some(found) = found else {
            if error.is_none() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(s.t("tracker-searching"));
                });
            }
            return;
        };
        if found.items.is_empty() {
            form::note(ui, theme, ph::INFO, &s.t("tracker-no-items"));
            return;
        }
        let columns: Vec<ColumnSpec> = if self.is_pages() {
            vec![
                ColumnSpec::new(s.t("tracker-col-title"), 220.0),
                ColumnSpec::new(s.t("tracker-col-space"), 70.0),
                ColumnSpec::new(s.t("tracker-col-by"), 110.0),
                ColumnSpec::new(s.t("tracker-col-updated"), 120.0),
            ]
        } else {
            vec![
                ColumnSpec::new(s.t("tracker-col-key"), 70.0),
                ColumnSpec::new(s.t("tracker-col-summary"), 220.0),
                ColumnSpec::new(s.t("tracker-col-status"), 90.0),
                ColumnSpec::new(s.t("tracker-col-assignee"), 110.0),
                ColumnSpec::new(s.t("tracker-col-priority"), 70.0),
                ColumnSpec::new(s.t("tracker-col-updated"), 120.0),
            ]
        };
        let rows: Vec<Vec<String>> = found
            .items
            .iter()
            .map(|i| {
                let updated = i.updated_ms.map(driver::time_ms).unwrap_or_default();
                if self.is_pages() {
                    vec![
                        i.summary.clone(),
                        i.status.clone(),
                        i.assignee.clone(),
                        updated,
                    ]
                } else {
                    vec![
                        i.key.clone(),
                        i.summary.clone(),
                        i.status.clone(),
                        i.assignee.clone(),
                        i.priority.clone(),
                        updated,
                    ]
                }
            })
            .collect();
        let current = if self.is_pages() {
            self.state.page.as_ref()
        } else {
            self.state.item.as_ref()
        };
        self.items_table.selected =
            current.and_then(|k| found.items.iter().position(|i| &i.key == k));
        let table = DataTable {
            theme,
            columns: &columns,
            rows: &rows,
            row_height: hs_ui::table::row_height(),
            show_filter: true,
            copy_row_label: &s.t("table-copy-row"),
            built_in_menu: true,
            row_icons: None,
            empty_hint: None,
        };
        let more = found.next.is_some();
        let r = ui
            .push_id("tracker-items", |ui| {
                // Leave room for More under the table.
                ui.set_max_height(ui.available_height() - if more { 32.0 } else { 0.0 });
                table.show(ui, &mut self.items_table)
            })
            .inner;
        if let Some(i) = r.clicked.or(r.double_clicked)
            && let Some(it) = found.items.get(i)
        {
            if self.is_pages() {
                if self.state.page.as_ref() != Some(&it.key) {
                    self.open_page(it.key.clone());
                }
            } else if self.state.item.as_ref() != Some(&it.key) || self.pane != Pane::View {
                self.select(it.key.clone());
            }
        }
        if more
            && ui
                .add_enabled(
                    busy.is_none(),
                    egui::Button::new(format!("{} {}", ph::CARET_DOWN, s.t("tracker-more"))),
                )
                .tip(s.t("tracker-more-tip"))
                .clicked()
        {
            self.send(Cmd::More);
        }
    }

    fn page_tree(&mut self, ui: &mut egui::Ui, theme: &Theme, s: &Services) {
        self.pages_mode(ui, theme, s);
        let (spaces, pages, busy) = {
            let sh = self.shared.lock();
            (sh.spaces.clone(), sh.pages.clone(), sh.busy)
        };
        let spaces = match spaces {
            Some(Ok(v)) => v,
            Some(Err(e)) => {
                form::note(ui, theme, ph::WARNING, &hs_core::fmt::sentence(&e));
                return;
            }
            None => Vec::new(),
        };
        // The profile's default space, until the user picks one.
        if self.state.space.is_none()
            && let Some(id) = &self.state.conn_id
        {
            let default = s
                .connections
                .read()
                .by_id(id)
                .map(|c| TrackerFields::from_table(&c.kind, &c.fields).project)
                .unwrap_or_default();
            if let Some(sp) = spaces.iter().find(|x| x.key == default) {
                self.state.space = Some(sp.key.clone());
            }
        }
        let current = self
            .state
            .space
            .as_ref()
            .and_then(|k| spaces.iter().find(|x| &x.key == k))
            .cloned();
        let mut picked = None;
        hs_ui::form::centred_row(ui, |ui| {
            hs_ui::form::growing_combo(ui, egui::Id::new("tracker-space"))
                .width(ui.available_width() - 30.0)
                .selected_text(
                    current
                        .as_ref()
                        .map(|x| format!("{} ({})", x.name, x.key))
                        .unwrap_or_else(|| s.t("tracker-pick-space")),
                )
                .show_ui(ui, |ui| {
                    for sp in &spaces {
                        if hs_ui::form::selectable_label(
                            ui,
                            current.as_ref() == Some(sp),
                            format!("{} ({})", sp.name, sp.key),
                        )
                        .clicked()
                        {
                            picked = Some(sp.clone());
                        }
                    }
                });
            if busy.is_some() {
                ui.spinner();
            }
        });
        if let Some(sp) = picked {
            self.state.space = Some(sp.key.clone());
            self.send(Cmd::Pages(sp));
        }
        let Some(space) = current else {
            if spaces.is_empty() && busy.is_none() {
                form::note(ui, theme, ph::INFO, &s.t("tracker-no-spaces"));
            } else {
                form::hint(ui, theme, &s.t("tracker-pick-space-hint"));
            }
            return;
        };
        let Some(pages) = pages.filter(|p| p.key == space.key) else {
            if busy.is_none() {
                self.send(Cmd::Pages(space));
            }
            ui.spinner();
            return;
        };
        let pages = match pages.result {
            Ok(p) => p,
            Err(e) => {
                form::note(ui, theme, ph::WARNING, &hs_core::fmt::sentence(&e));
                return;
            }
        };
        if pages.is_empty() {
            form::note(ui, theme, ph::INFO, &s.t("tracker-no-pages"));
            return;
        }
        let mut open = None;
        egui::ScrollArea::vertical()
            .id_salt("tracker-page-tree")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (depth, p) in tree_order(&pages) {
                    ui.horizontal(|ui| {
                        ui.add_space(depth as f32 * 14.0);
                        let selected = self.state.page.as_ref() == Some(&p.id);
                        if hs_ui::form::selectable_label(
                            ui,
                            selected,
                            format!("{} {}", ph::FILE_TEXT, p.title),
                        )
                        .clicked()
                            && !selected
                        {
                            open = Some(p.id.clone());
                        }
                    });
                }
            });
        if let Some(id) = open {
            self.open_page(id);
        }
    }

    fn item_pane(&mut self, ui: &mut egui::Ui, theme: &Theme, cx: &mut ToolContext) {
        let s = cx.services;
        let Some(key) = self.state.item.clone() else {
            form::note(ui, theme, ph::HAND_POINTING, &s.t("tracker-select-hint"));
            return;
        };
        let got = self.shared.lock().detail.clone();
        let Some(got) = got.filter(|g| g.key == key) else {
            ui.spinner();
            return;
        };
        let d = match got.result {
            Ok(d) => d,
            Err(e) => {
                form::note(ui, theme, ph::WARNING, &hs_core::fmt::sentence(&e));
                return;
            }
        };
        // Key and summary on one middle line (BUG-0071): the row's height
        // is set before it opens, so the smaller key is not left high.
        form::centred_row_wrapped(ui, |ui| {
            ui.strong(&d.item.key);
            ui.heading(&d.item.summary);
        });
        ui.horizontal_wrapped(|ui| {
            let chip = |ui: &mut egui::Ui, icon: &str, text: &str| {
                if !text.is_empty() {
                    ui.label(format!("{icon} {text}"));
                    ui.add_space(8.0);
                }
            };
            chip(ui, ph::CIRCLE_HALF, &d.item.status);
            chip(ui, ph::USER, &d.item.assignee);
            chip(ui, ph::FLAG, &d.item.priority);
            chip(ui, ph::CALENDAR, &d.due);
            for l in &d.labels {
                ui.label(egui::RichText::new(format!("{} {l}", ph::TAG)).color(theme.accent));
            }
        });
        // The pane is ruled into its sections - header, fields,
        // description, comments, the comment form - with air on both
        // sides of every rule (CR-0033).
        ui.add_space(form::PANE_GAP);
        ui.separator();
        ui.add_space(form::PANE_GAP);
        let read_only = self.read_only();
        let can_comment = self.shared.lock().caps.comment;
        egui::ScrollArea::vertical()
            .id_salt("tracker-item")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if !d.fields.is_empty() {
                    let named: Vec<(String, String)> = d
                        .fields
                        .iter()
                        .filter(|(_, value)| !value.is_empty())
                        .map(|(name, value)| {
                            let k = field_key(name);
                            let label = s.t(&k);
                            let label = if label == k { name.clone() } else { label };
                            (label, value.clone())
                        })
                        .collect();
                    form::detail_table(
                        ui,
                        theme,
                        "tracker-fields",
                        named.iter().map(|(k, v)| (k.as_str(), v.as_str())),
                    );
                    ui.add_space(form::PANE_GAP);
                    ui.separator();
                    ui.add_space(form::PANE_GAP);
                }
                if let Some(l) = &d.lossy {
                    form::hint(ui, theme, &s.i18n.t_args("tracker-lossy", &[("what", l)]));
                }
                if d.description.trim().is_empty() {
                    ui.weak(s.t("tracker-no-description"));
                } else {
                    markdown(ui, &d.description, theme);
                }
                if !d.attachments.is_empty() || !d.links.is_empty() {
                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        for (name, url) in &d.attachments {
                            if ui
                                .link(format!("{} {name}", ph::PAPERCLIP))
                                .tip(s.t("tracker-attachment-tip"))
                                .clicked()
                            {
                                cx.open("browser", Some(OpenRequest::Url { url: url.clone() }));
                            }
                        }
                    });
                    let mut go = None;
                    ui.horizontal_wrapped(|ui| {
                        for (how, other) in &d.links {
                            ui.weak(how);
                            if ui.link(other).clicked() {
                                go = Some(other.clone());
                            }
                            ui.add_space(8.0);
                        }
                    });
                    if let Some(k) = go {
                        self.select(k);
                    }
                }
                // The ticket's place among others (FEAT-0123): its parent,
                // and its sub-tickets as a table that opens each one.
                if d.parent.is_some() || !d.children.is_empty() {
                    ui.add_space(form::PANE_GAP);
                    ui.separator();
                    ui.add_space(form::PANE_GAP);
                }
                if let Some(parent) = &d.parent {
                    let mut open = false;
                    form::centred_row_wrapped(ui, |ui| {
                        ui.strong(s.t("tracker-parent"));
                        let text = if parent.summary.is_empty() {
                            parent.key.clone()
                        } else {
                            format!("{} {}", parent.key, parent.summary)
                        };
                        open = ui
                            .link(format!("{} {text}", ph::ARROW_ELBOW_LEFT_UP))
                            .clicked();
                    });
                    if open {
                        self.select(parent.key.clone());
                    }
                    ui.add_space(form::ROW_GAP);
                }
                if !d.children.is_empty() {
                    ui.strong(
                        s.i18n
                            .t_args("tracker-children", &[("n", &d.children.len().to_string())]),
                    );
                    ui.add_space(form::ROW_GAP);
                    // Redmine names no child's status: a column no row
                    // fills is not drawn (ui.md).
                    let with_status = d.children.iter().any(|c| !c.status.is_empty());
                    let mut columns = vec![
                        ColumnSpec::new(s.t("tracker-col-key"), 80.0),
                        ColumnSpec::new(s.t("tracker-col-summary"), 240.0),
                    ];
                    if with_status {
                        columns.push(ColumnSpec::new(s.t("tracker-col-status"), 100.0));
                    }
                    let rows: Vec<Vec<String>> = d
                        .children
                        .iter()
                        .map(|c| {
                            let mut row = vec![c.key.clone(), c.summary.clone()];
                            if with_status {
                                row.push(c.status.clone());
                            }
                            row
                        })
                        .collect();
                    let table = DataTable {
                        theme,
                        columns: &columns,
                        rows: &rows,
                        row_height: hs_ui::table::row_height(),
                        show_filter: false,
                        copy_row_label: &s.t("table-copy-row"),
                        built_in_menu: true,
                        row_icons: None,
                        empty_hint: None,
                    };
                    let r = ui
                        .push_id("tracker-children", |ui| {
                            table.show(ui, &mut self.children_table)
                        })
                        .inner;
                    if let Some(i) = r.clicked.or(r.double_clicked)
                        && let Some(c) = d.children.get(i)
                    {
                        self.select(c.key.clone());
                    }
                }
                ui.add_space(form::PANE_GAP);
                ui.separator();
                ui.add_space(form::PANE_GAP);
                ui.strong(
                    s.i18n
                        .t_args("tracker-comments", &[("n", &d.comments.len().to_string())]),
                );
                if let Some(n) = &d.comments_note {
                    form::hint(ui, theme, &hs_core::fmt::sentence(n));
                }
                for c in &d.comments {
                    ui.add_space(4.0);
                    egui::Frame::new()
                        .stroke(egui::Stroke::new(1.0, theme.border))
                        .inner_margin(6.0)
                        .corner_radius(4.0)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.strong(&c.author);
                                ui.weak(c.created_ms.map(driver::time_ms).unwrap_or_default());
                            });
                            markdown(ui, &c.body, theme);
                        });
                }
                if can_comment {
                    ui.add_space(form::PANE_GAP);
                    ui.separator();
                    ui.add_space(form::PANE_GAP);
                    self.comment_box(ui, theme, cx, &key, read_only);
                }
            });
    }

    fn comment_box(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        cx: &mut ToolContext,
        key: &str,
        read_only: bool,
    ) {
        let s = cx.services;
        let r = ui.add_enabled(
            !read_only,
            egui::TextEdit::multiline(&mut self.comment)
                .hint_text(s.t("tracker-comment-hint"))
                .desired_rows(3)
                .desired_width(f32::INFINITY),
        );
        if self.focus_comment {
            r.request_focus();
            self.focus_comment = false;
        }
        if read_only {
            form::hint(ui, theme, &self.refusal(s));
            return;
        }
        if ui
            .add_enabled(
                !self.comment.trim().is_empty(),
                egui::Button::new(format!("{} {}", ph::CHAT_TEXT, s.t("tracker-comment"))),
            )
            .tip(s.t("tracker-comment-tip"))
            .clicked()
            && self.guard(cx, "comment", key)
        {
            let body = std::mem::take(&mut self.comment);
            self.send(Cmd::Comment(key.to_string(), body));
        }
    }

    fn status_pane(&mut self, ui: &mut egui::Ui, theme: &Theme, cx: &mut ToolContext) {
        let s = cx.services;
        let Some(key) = self.state.item.clone() else {
            self.pane = Pane::View;
            return;
        };
        ui.strong(s.i18n.t_args("tracker-status-for", &[("key", &key)]));
        ui.add_space(form::PANE_GAP);
        // The item as it is, then the statuses it can move to as a list
        // of rows, then the way out - the shape every other form pane has
        // (FEAT-0095).
        let detail = self.detail();
        if let Some(d) = &detail {
            form::detail_table(
                ui,
                theme,
                ("tracker-status-now", &key),
                [
                    (s.t("tracker-f-summary"), d.item.summary.clone()),
                    (s.t("tracker-status-current"), d.item.status.clone()),
                    (s.t("tracker-f-assignee"), d.item.assignee.clone()),
                ]
                .iter()
                .map(|(k, v)| (k.as_str(), v.as_str())),
            );
            ui.add_space(form::PANE_GAP);
            ui.separator();
            ui.add_space(form::PANE_GAP);
        }
        ui.label(
            egui::RichText::new(s.t("tracker-status-move-to"))
                .strong()
                .color(theme.text_muted),
        );
        ui.add_space(4.0);
        let got = self.shared.lock().transitions.clone();
        let mut go = None;
        let read_only = self.read_only();
        match got.filter(|g| g.key == key).map(|g| g.result) {
            None => {
                ui.spinner();
            }
            Some(Err(e)) => form::note(ui, theme, ph::WARNING, &hs_core::fmt::sentence(&e)),
            Some(Ok(list)) if list.is_empty() => {
                form::note(ui, theme, ph::INFO, &s.t("tracker-no-transitions"))
            }
            Some(Ok(list)) => {
                let current = detail.as_ref().map(|d| d.item.status.clone());
                form::well(ui, theme, None, |ui| {
                    for t in list {
                        let is_current = current.as_deref() == Some(t.name.as_str());
                        let r = ui.add_enabled_ui(!read_only && !is_current, |ui| {
                            form::list_row(ui, theme, is_current, ph::ARROW_RIGHT, &t.name, None)
                        });
                        if r.inner.clicked() {
                            go = Some(t);
                        }
                    }
                });
            }
        }
        if read_only {
            form::hint(ui, theme, &self.refusal(s));
        }
        ui.add_space(form::PANE_GAP);
        ui.horizontal(|ui| {
            hs_ui::toolbar::hard_right(ui, |ui| {
                if ui.button(format!("{} {}", ph::X, s.t("cancel"))).clicked() {
                    self.pane = Pane::View;
                }
            });
        });
        if let Some(t) = go
            && self.guard(cx, "change status", &key)
        {
            self.send(Cmd::Transition(key, t));
            self.pane = Pane::View;
        }
    }

    fn edit_pane(&mut self, ui: &mut egui::Ui, theme: &Theme, cx: &mut ToolContext) {
        let s = cx.services;
        let caps_labels = !matches!(self.kind.as_str(), "redmine");
        let has_priority = matches!(self.kind.as_str(), "jira" | "redmine");
        let has_due = !matches!(self.kind.as_str(), "github-issues");
        // The server's people and priorities, when it gave them (FEAT-0095).
        let (assignees, priorities) = pick_options(&self.shared.lock().form);
        let (months, weekdays) = date_names(s);
        let date_labels = hs_ui::datefield::DateLabels {
            open: &s.t("date-open"),
            today: &s.t("date-today"),
            clear: &s.t("date-clear"),
            months: &months,
            weekdays: &weekdays,
        };
        let Some(draft) = self.edit.as_mut() else {
            self.pane = Pane::View;
            return;
        };
        ui.strong(s.i18n.t_args("tracker-edit-title", &[("key", &draft.key)]));
        ui.add_space(6.0);
        if let Some(l) = &draft.lossy {
            form::note(
                ui,
                theme,
                ph::WARNING,
                &s.i18n.t_args("tracker-lossy-edit", &[("what", l)]),
            );
        }
        let edit = diff_edit(&draft.was, &draft.now);
        let mut save = false;
        let mut back = false;
        if draft.review {
            ui.label(s.t("tracker-review-hint"));
            ui.add_space(4.0);
            egui::ScrollArea::vertical()
                .id_salt("tracker-edit-review")
                .max_height(ui.available_height() - 40.0)
                .show(ui, |ui| {
                    let row = |ui: &mut egui::Ui, key: &str, old: &str, new: &str| {
                        ui.horizontal_wrapped(|ui| {
                            ui.strong(s.t(key));
                            ui.colored_label(theme.error, old);
                            ui.label(ph::ARROW_RIGHT);
                            ui.colored_label(theme.success, new);
                        });
                    };
                    let w = &draft.was;
                    let n = &draft.now;
                    if edit.summary.is_some() {
                        row(ui, "tracker-f-summary", &w.summary, &n.summary);
                    }
                    if edit.assignee.is_some() {
                        row(ui, "tracker-f-assignee", &w.assignee, &n.assignee);
                    }
                    if edit.priority.is_some() {
                        row(ui, "tracker-f-priority", &w.priority, &n.priority);
                    }
                    if edit.labels.is_some() {
                        row(ui, "tracker-f-labels", &w.labels, &n.labels);
                    }
                    if edit.due.is_some() {
                        row(ui, "tracker-f-due", &w.due, &n.due);
                    }
                    if edit.description.is_some() {
                        ui.strong(s.t("tracker-f-description"));
                        line_diff(ui, theme, &w.description, &n.description);
                    }
                });
            ui.horizontal(|ui| {
                if ui
                    .button(format!("{} {}", ph::FLOPPY_DISK, s.t("tracker-save")))
                    .clicked()
                {
                    save = true;
                }
                if ui
                    .button(format!("{} {}", ph::ARROW_LEFT, s.t("tracker-back")))
                    .clicked()
                {
                    draft.review = false;
                }
            });
        } else {
            form::field_grid(ui, "tracker-edit", |ui| {
                form::label(ui, &s.t("tracker-f-summary"));
                form::text_field(ui, &mut draft.now.summary, "");
                ui.end_row();
                form::label(ui, &s.t("tracker-f-assignee"));
                form::pick_field(
                    ui,
                    theme,
                    &mut draft.now.assignee,
                    &assignees,
                    &s.t("tracker-assignee-hint"),
                );
                ui.end_row();
                if has_priority {
                    form::label(ui, &s.t("tracker-f-priority"));
                    form::pick_field(ui, theme, &mut draft.now.priority, &priorities, "");
                    ui.end_row();
                }
                if caps_labels {
                    form::label(ui, &s.t("tracker-f-labels"));
                    form::text_field(ui, &mut draft.now.labels, &s.t("tracker-labels-hint"));
                    ui.end_row();
                }
                if has_due {
                    form::label(ui, &s.t("tracker-f-due"));
                    hs_ui::datefield::date_field(
                        ui,
                        theme,
                        &draft.key,
                        &mut draft.now.due,
                        &date_labels,
                    );
                    ui.end_row();
                }
            });
            ui.add_space(form::PANE_GAP);
            ui.label(s.t("tracker-f-description"));
            ui.add(
                egui::TextEdit::multiline(&mut draft.now.description)
                    .code_editor()
                    .desired_rows(12)
                    .desired_width(f32::INFINITY),
            );
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(
                        !edit.is_empty() && !draft.now.summary.trim().is_empty(),
                        egui::Button::new(format!("{} {}", ph::LIST_CHECKS, s.t("tracker-review"))),
                    )
                    .tip(s.t("tracker-review-tip"))
                    .tip_disabled(s.t("tracker-nothing-changed"))
                    .clicked()
                {
                    draft.review = true;
                }
                if ui.button(format!("{} {}", ph::X, s.t("cancel"))).clicked() {
                    back = true;
                }
            });
        }
        let key = draft.key.clone();
        if back {
            self.edit = None;
            self.pane = Pane::View;
        }
        if save && self.guard(cx, "edit", &key) {
            self.send(Cmd::Edit(key, edit));
            self.edit = None;
            self.pane = Pane::View;
        }
    }

    fn new_pane(&mut self, ui: &mut egui::Ui, theme: &Theme, cx: &mut ToolContext) {
        let s = cx.services;
        let form_spec = self.shared.lock().form.clone();
        let needs_project = matches!(self.kind.as_str(), "jira" | "redmine");
        let has_labels = !matches!(self.kind.as_str(), "redmine");
        let Some(item) = self.new.as_mut() else {
            self.pane = Pane::View;
            return;
        };
        ui.strong(s.t("tracker-new-title"));
        ui.add_space(6.0);
        let spec = match form_spec {
            None => {
                ui.spinner();
                return;
            }
            Some(Err(e)) => {
                form::note(ui, theme, ph::WARNING, &hs_core::fmt::sentence(&e));
                Default::default()
            }
            Some(Ok(f)) => f,
        };
        if item.kind.is_empty()
            && let Some(k) = spec.kinds.first()
        {
            item.kind = k.clone();
        }
        let mut reload = false;
        form::field_grid(ui, "tracker-new", |ui| {
            if needs_project {
                form::label(ui, &s.t("tracker-f-project"));
                if form::text_field(ui, &mut item.project, "").lost_focus() {
                    reload = true;
                }
                ui.end_row();
            }
            if !spec.kinds.is_empty() {
                form::label(ui, &s.t("tracker-f-type"));
                let at = spec.kinds.iter().position(|k| *k == item.kind).unwrap_or(0);
                let grown = hs_ui::form::growing_combo(ui, egui::Id::new("tracker-new-kind"))
                    .width(form::FIELD_MIN_WIDTH);
                form::mark_combo(
                    ui,
                    grown,
                    item_kind_mark(&item.kind, at),
                    item.kind.clone(),
                    |ui| {
                        for (i, k) in spec.kinds.iter().enumerate() {
                            form::mark_selectable_value(
                                ui,
                                &mut item.kind,
                                k.clone(),
                                item_kind_mark(k, i),
                                k,
                            );
                        }
                    },
                );
                ui.end_row();
            }
            if !spec.priorities.is_empty() {
                form::label(ui, &s.t("tracker-f-priority"));
                hs_ui::form::growing_combo(ui, egui::Id::new("tracker-new-priority"))
                    .width(form::FIELD_MIN_WIDTH)
                    .selected_text(item.priority.clone())
                    .show_ui(ui, |ui| {
                        hs_ui::form::selectable_value(ui, &mut item.priority, String::new(), "—");
                        for p in &spec.priorities {
                            hs_ui::form::selectable_value(ui, &mut item.priority, p.clone(), p);
                        }
                    });
                ui.end_row();
            }
            form::label(ui, &format!("{} *", s.t("tracker-f-summary")));
            form::text_field(ui, &mut item.summary, "");
            ui.end_row();
            if has_labels {
                form::label(ui, &s.t("tracker-f-labels"));
                let mut labels = item.labels.join(", ");
                if form::text_field(ui, &mut labels, &s.t("tracker-labels-hint")).changed() {
                    item.labels = crate::github::split_list(&labels);
                }
                ui.end_row();
            }
        });
        ui.add_space(form::PANE_GAP);
        ui.label(s.t("tracker-f-description"));
        ui.add(
            egui::TextEdit::multiline(&mut item.description)
                .code_editor()
                .desired_rows(10)
                .desired_width(f32::INFINITY),
        );
        let ready = !item.summary.trim().is_empty() && (!needs_project || !item.project.is_empty());
        let mut create = false;
        let mut back = false;
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    ready,
                    egui::Button::new(format!("{} {}", ph::PLUS, s.t("tracker-create"))),
                )
                .tip_disabled(s.t("tracker-new-needs"))
                .clicked()
            {
                create = true;
            }
            if ui.button(format!("{} {}", ph::X, s.t("cancel"))).clicked() {
                back = true;
            }
        });
        let project = item.project.clone();
        let item = item.clone();
        if reload {
            self.shared.lock().form = None;
            self.send(Cmd::Fields(project));
        }
        if back {
            self.new = None;
            self.pane = Pane::View;
        }
        if create && self.guard(cx, "create", &item.project) {
            self.send(Cmd::Create(item));
        }
    }

    fn page_pane(&mut self, ui: &mut egui::Ui, theme: &Theme, cx: &mut ToolContext) {
        let s = cx.services;
        let Some(id) = self.state.page.clone() else {
            form::note(ui, theme, ph::HAND_POINTING, &s.t("tracker-select-page"));
            return;
        };
        let got = self.shared.lock().page.clone();
        let Some(got) = got.filter(|g| g.key == id) else {
            ui.spinner();
            return;
        };
        let p = match got.result {
            Ok(p) => p,
            Err(e) => {
                form::note(ui, theme, ph::WARNING, &hs_core::fmt::sentence(&e));
                return;
            }
        };
        ui.horizontal_wrapped(|ui| {
            ui.heading(&p.title);
            ui.weak(
                s.i18n
                    .t_args("tracker-page-version", &[("n", &p.version.to_string())]),
            );
        });
        if let Some(why) = &p.read_only {
            form::hint(ui, theme, &hs_core::fmt::sentence(why));
        }
        ui.add_space(4.0);
        let read_only = self.read_only();
        if let Some(draft) = self.page_edit.as_mut()
            && draft.page.id == p.id
        {
            let mut publish = false;
            let mut back = false;
            if draft.review {
                ui.label(s.t("tracker-publish-hint"));
                egui::ScrollArea::vertical()
                    .id_salt("tracker-page-diff")
                    .max_height(ui.available_height() - 40.0)
                    .show(ui, |ui| line_diff(ui, theme, &draft.page.body, &draft.body));
                ui.horizontal(|ui| {
                    if ui
                        .button(format!("{} {}", ph::UPLOAD_SIMPLE, s.t("tracker-publish")))
                        .clicked()
                    {
                        publish = true;
                    }
                    if ui
                        .button(format!("{} {}", ph::ARROW_LEFT, s.t("tracker-back")))
                        .clicked()
                    {
                        draft.review = false;
                    }
                });
            } else {
                ui.add(
                    egui::TextEdit::multiline(&mut draft.body)
                        .code_editor()
                        .desired_rows(20)
                        .desired_width(f32::INFINITY),
                );
                ui.horizontal(|ui| {
                    let changed = draft.body.trim_end() != draft.page.body.trim_end();
                    if ui
                        .add_enabled(
                            changed,
                            egui::Button::new(format!(
                                "{} {}",
                                ph::LIST_CHECKS,
                                s.t("tracker-review")
                            )),
                        )
                        .tip_disabled(s.t("tracker-nothing-changed"))
                        .clicked()
                    {
                        draft.review = true;
                    }
                    if ui.button(format!("{} {}", ph::X, s.t("cancel"))).clicked() {
                        back = true;
                    }
                });
            }
            let (page, body) = (draft.page.clone(), draft.body.clone());
            if back {
                self.page_edit = None;
            }
            if publish && self.guard(cx, "publish page", &page.id) {
                self.send(Cmd::Publish(page, body));
                self.page_edit = None;
            }
            return;
        }
        egui::ScrollArea::vertical()
            .id_salt("tracker-page")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                markdown(ui, &p.body, theme);
                ui.add_space(10.0);
                ui.strong(
                    s.i18n
                        .t_args("tracker-comments", &[("n", &p.comments.len().to_string())]),
                );
                for c in &p.comments {
                    ui.add_space(4.0);
                    egui::Frame::new()
                        .stroke(egui::Stroke::new(1.0, theme.border))
                        .inner_margin(6.0)
                        .corner_radius(4.0)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.strong(&c.author);
                                ui.weak(c.created_ms.map(driver::time_ms).unwrap_or_default());
                            });
                            markdown(ui, &c.body, theme);
                        });
                }
                ui.add_space(8.0);
                self.comment_box(ui, theme, cx, &id, read_only);
            });
    }

    /// The review-only assistant (ADR-019), told about the selected item
    /// and its comments. A reply it drafts goes into the comment box with
    /// Insert; it never sends anything.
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
        let context = if self.is_pages() {
            self.page()
                .map(|p| {
                    let comments: String = p
                        .comments
                        .iter()
                        .map(|c| format!("{}: {}\n", c.author, c.body))
                        .collect();
                    format!("Page: {}\n\n{}\n\nComments:\n{comments}", p.title, p.body)
                })
                .unwrap_or_default()
        } else {
            self.detail()
                .map(|d| {
                    let comments: String = d
                        .comments
                        .iter()
                        .rev()
                        .take(30)
                        .rev()
                        .map(|c| format!("{}: {}\n", c.author, c.body))
                        .collect();
                    format!(
                        "Item: {} {}\nStatus: {}\nAssignee: {}\nPriority: {}\n\nDescription:\n{}\n\nComments:\n{comments}",
                        d.item.key,
                        d.item.summary,
                        d.item.status,
                        d.item.assignee,
                        d.item.priority,
                        d.description
                    )
                })
                .unwrap_or_default()
        };
        let context = format!(
            "Tracker: {} ({})\n{context}",
            self.conn_name,
            hs_core::connections::kind_label(&self.kind),
        );
        self.assistant.set_context("Tracker", context);
        if self.assistant.quick_actions.is_empty() {
            self.assistant.quick_actions =
                hs_ui::ai_assistant::QuickAction::for_activity(s, "tracker");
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
        let mut insert = None;
        egui::Frame::new()
            .fill(theme.panel_bg)
            .stroke(egui::Stroke::new(1.0, theme.border))
            .show(&mut child, |ui| {
                ui.set_min_width(370.0);
                self.assistant.can_insert = !self.read_only();
                insert = self.assistant.ui(ui, s, &theme, "Tracker").use_block;
            });
        // Insert puts a drafted reply in the comment box; the user sends it.
        if let Some(text) = insert {
            self.comment = text.trim().to_string();
            self.pane = Pane::View;
            self.page_edit = None;
            self.focus_comment = true;
        }
    }
}

/// The mark of an item type in the New Item form (CR-0114): a glyph for
/// what the type's name says it is, in the rotating colour of its place in
/// the server's list. The types are the server's own words, so the glyph
/// is read from them.
fn item_kind_mark(kind: &str, i: usize) -> form::Mark {
    let k = kind.to_ascii_lowercase();
    let glyph = if k.contains("bug") || k.contains("defect") || k.contains("incident") {
        ph::BUG
    } else if k.contains("epic") {
        ph::LIGHTNING
    } else if k.contains("story") {
        ph::BOOK_OPEN
    } else if k.contains("feature") || k.contains("enhancement") || k.contains("improvement") {
        ph::STAR
    } else if k.contains("task") || k.contains("todo") || k.contains("chore") {
        ph::CHECK_SQUARE
    } else if k.contains("support") || k.contains("question") {
        ph::QUESTION
    } else {
        ph::TAG
    };
    form::Mark::glyph(glyph, Some(hs_ui::palette8::by_index(i)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// CR-0111: the toolbar's unlock asks first. The click allows
    /// nothing; Allow Writes on the question does; Cancel does not; and
    /// a question that named one environment is dropped when the tab's
    /// environment changes.
    #[test]
    fn the_unlock_asks_before_it_allows_writes() {
        let mut t = TrackerTool::new(State::default());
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

    /// Every button carries a glyph before its label, and every text field
    /// is `form::line_edit` (CR-0063, CR-0061).
    #[test]
    fn no_label_only_button_or_bare_field_in_the_tracker_ui() {
        for src in [include_str!("ui.rs")] {
            for bad in [
                concat!("ui.button(s.", "t("),
                concat!("small_button(s.", "t("),
                concat!("Button::new(s.", "t("),
                concat!("TextEdit::", "singleline"),
                concat!(".selectable", "_label("),
                concat!(".selectable", "_value("),
            ] {
                assert!(!src.contains(bad), "found {bad}");
            }
        }
    }

    /// BUG-0108: a tab that connected before its environment was
    /// protected refuses its writes from the frame the environment is,
    /// and Allow Writes does not survive the change.
    #[test]
    fn a_tab_open_before_its_environment_was_protected_is_guarded_too() {
        let mut t = TrackerTool::new(State::default());
        assert!(!t.read_only(), "not protected yet");
        assert!(
            t.follow("PROD".into(), true),
            "the session was opened writable: it reconnects"
        );
        assert!(t.read_only());
        t.writes_unlocked = true;
        assert!(t.follow("PROD-SUPPORT".into(), true));
        assert!(!t.writes_unlocked, "Allow Writes named another environment");
        assert!(t.read_only());
        assert_eq!(t.env_name, "PROD-SUPPORT");
        assert!(t.follow(String::new(), false));
        assert!(!t.read_only());
        // A read-only profile's session stays as it is.
        t.read_only_profile = true;
        assert!(!t.follow("PROD".into(), true));
        assert!(t.protected);
    }

    #[test]
    fn a_protected_tab_is_read_only_until_unlocked() {
        let mut t = TrackerTool::new(State::default());
        t.protected = true;
        assert!(t.read_only());
        t.writes_unlocked = true;
        assert!(!t.read_only());
        t.read_only_profile = true;
        assert!(t.read_only());
    }

    #[test]
    fn a_profile_edit_reconnects_but_a_saved_query_does_not() {
        // BUG-0065: an open tab kept its old session after its profile was
        // switched to an administrator's password.
        let mut f = TrackerFields {
            url: "http://127.0.0.1:3000".into(),
            credential: hs_core::service_auth::Credential {
                auth: "api-key".into(),
                secret: "secret:01a".into(),
                ..Default::default()
            },
            ..Default::default()
        };
        let mut c = hs_core::connections::ConnectionProfile {
            kind: "redmine".into(),
            ..Default::default()
        };
        f.write_into(&mut c.fields);
        let before = ConnectedAs::of(&c);

        // Saving a query from the tab, or pinning it, writes the profile too.
        let mut same = c.clone();
        let mut g = f.clone();
        g.queries.push("status:open".into());
        g.write_into(&mut same.fields);
        same.pinned = true;
        same.name = "Renamed".into();
        assert_eq!(ConnectedAs::of(&same), before);

        let mut cred = c.clone();
        let mut g = f.clone();
        g.credential.auth = "password".into();
        g.credential.user = "admin".into();
        g.write_into(&mut cred.fields);
        assert_ne!(ConnectedAs::of(&cred), before, "a credential edit");

        let mut url = c.clone();
        f.url = "http://127.0.0.1:3001".into();
        f.write_into(&mut url.fields);
        assert_ne!(ConnectedAs::of(&url), before, "a URL edit");

        let mut env = c.clone();
        env.environment = Some("prod".into());
        assert_ne!(ConnectedAs::of(&env), before, "an environment edit");

        let mut ro = c.clone();
        ro.read_only = true;
        assert_ne!(ConnectedAs::of(&ro), before, "a Read-Only edit");
    }

    #[test]
    fn the_edit_lists_come_from_the_server_and_fall_back_to_nothing() {
        // FEAT-0095: with the server's form the fields are dropdowns; with
        // no answer, or an error (server unreachable), they are free text.
        let form = Some(Ok(driver::CreateForm {
            kinds: vec!["Bug".into()],
            priorities: vec!["Low".into(), "High".into()],
            assignees: vec!["Ada".into()],
        }));
        assert_eq!(
            pick_options(&form),
            (
                vec!["Ada".to_string()],
                vec!["Low".to_string(), "High".to_string()]
            )
        );
        assert_eq!(pick_options(&None), (Vec::new(), Vec::new()));
        assert_eq!(
            pick_options(&Some(Err("connection refused".into()))),
            (Vec::new(), Vec::new())
        );
    }

    #[test]
    fn an_edit_carries_only_the_fields_that_changed() {
        let was = Fields {
            summary: "Crash".into(),
            description: "Steps\n".into(),
            labels: "bug, ui".into(),
            ..Default::default()
        };
        let mut now = was.clone();
        assert!(diff_edit(&was, &now).is_empty());
        now.labels = "bug".into();
        now.description = "Steps".into();
        let e = diff_edit(&was, &now);
        assert_eq!(e.labels, Some(vec!["bug".to_string()]));
        // A trailing newline is not a change.
        assert_eq!(e.description, None);
        assert_eq!(e.summary, None);
    }

    #[test]
    fn the_page_tree_nests_children_under_parents_and_orphans_at_the_top() {
        let p = |id: &str, title: &str, parent: &str| PageRef {
            id: id.into(),
            title: title.into(),
            parent: parent.into(),
        };
        let pages = vec![
            p("3", "Child B", "1"),
            p("1", "Home", ""),
            p("2", "Child A", "1"),
            p("4", "Grandchild", "2"),
            p("5", "Orphan", "99"),
        ];
        let order: Vec<(usize, &str)> = tree_order(&pages)
            .into_iter()
            .map(|(d, p)| (d, p.title.as_str()))
            .collect();
        assert_eq!(
            order,
            vec![
                (0, "Home"),
                (1, "Child A"),
                (2, "Grandchild"),
                (1, "Child B"),
                (0, "Orphan"),
            ]
        );
    }
}
