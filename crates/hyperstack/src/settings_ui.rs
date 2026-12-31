//! Settings pages (docs/04 §9). Shown inside the Settings tab
//! (`tools::settings`): the category list in the sidebar, the page in the tab.
//! Every page is built from `hs_ui::form` cards and label/field grids so the
//! pages share one look.

use std::collections::HashMap;

use hs_core::Services;
use hs_core::connections::ConnectionProfile;
use hs_core::environments::Environment;
use hs_core::objstore::profile::S3Fields;
use hs_core::secrets::SecretRef;
use hs_ui::form;
use hs_ui::kv_editor::{KvEditor, KvRow};
use hs_ui::theme::Theme;
use hs_ui::tip::TipExt;
use secrecy::SecretString;
use tool_db::profile::DbFields;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Page {
    #[default]
    General,
    Appearance,
    Accessibility,
    Workspace,
    Shortcuts,
    Environments,
    Connections,
    Containers,
    Queue,
    Automation,
    Tracker,
    Identity,
    Analytics,
    Etl,
    Api,
    Email,
    Security,
    Audit,
    Terminal,
    Editor,
    Git,
    Browser,
    Ai,
    About,
}

/// The Settings page that holds connection profiles of `kind`: container,
/// queue, automation and tracker kinds have pages of their own; every
/// other kind is on Connections.
pub fn page_for_kind(kind: &str) -> Page {
    use hs_core::connections as c;
    if c::is_container_kind(kind) {
        Page::Containers
    } else if c::is_queue_kind(kind) {
        Page::Queue
    } else if c::is_automation_kind(kind) {
        Page::Automation
    } else if c::is_tracker_kind(kind) {
        Page::Tracker
    } else if c::is_idm_kind(kind) {
        Page::Identity
    } else if c::is_analytics_kind(kind) {
        Page::Analytics
    } else if c::is_email_kind(kind) {
        Page::Email
    } else if c::is_etl_kind(kind) {
        Page::Etl
    } else {
        Page::Connections
    }
}

/// An Add jump's focus, taken by the field it was meant for: scroll it
/// into view and give it the keyboard (FEAT-0093).
fn take_focus(focus: &mut bool, field: &egui::Response) {
    if std::mem::take(focus) {
        field.request_focus();
        field.scroll_to_me(Some(egui::Align::Center));
    }
}

/// A Manage jump: bring this section to the top of the view (CR-0044).
fn take_named_focus(ui: &egui::Ui, state: &mut SettingsState, which: FocusSection) {
    if state.focus_section == Some(which) {
        state.focus_section = None;
        ui.scroll_to_cursor(Some(egui::Align::TOP));
    }
}

impl Page {
    pub fn all() -> [(Page, &'static str); 24] {
        [
            (Page::General, "settings-general"),
            (Page::Appearance, "settings-appearance"),
            (Page::Accessibility, "settings-accessibility"),
            (Page::Workspace, "settings-workspace"),
            (Page::Environments, "settings-environments"),
            (Page::Security, "settings-security"),
            (Page::Audit, "settings-audit"),
            (Page::Terminal, "settings-terminal"),
            (Page::Connections, "settings-connections"),
            (Page::Containers, "settings-containers"),
            (Page::Queue, "settings-queue"),
            (Page::Email, "settings-email"),
            (Page::Automation, "settings-automation"),
            (Page::Tracker, "settings-tracker"),
            (Page::Identity, "settings-identity"),
            (Page::Analytics, "settings-analytics"),
            (Page::Etl, "settings-etl"),
            (Page::Api, "settings-api"),
            (Page::Editor, "settings-editor"),
            (Page::Git, "settings-git"),
            (Page::Browser, "settings-browser"),
            (Page::Ai, "settings-ai"),
            (Page::Shortcuts, "settings-shortcuts"),
            (Page::About, "settings-about"),
        ]
    }

    fn icon(self) -> &'static str {
        use hs_ui::icons::ph;
        match self {
            Page::General => ph::SLIDERS_HORIZONTAL,
            Page::Appearance => ph::PALETTE,
            Page::Accessibility => ph::PERSON_ARMS_SPREAD,
            Page::Workspace => ph::FOLDERS,
            Page::Shortcuts => ph::KEYBOARD,
            Page::Environments => ph::GLOBE_HEMISPHERE_WEST,
            Page::Connections => ph::PLUGS_CONNECTED,
            Page::Containers => ph::SHIPPING_CONTAINER,
            Page::Queue => ph::QUEUE,
            Page::Automation => ph::FLOW_ARROW,
            Page::Tracker => ph::KANBAN,
            Page::Identity => ph::IDENTIFICATION_BADGE,
            Page::Analytics => ph::CHART_BAR,
            Page::Email => ph::ENVELOPE,
            Page::Etl => ph::SHUFFLE,
            Page::Api => ph::PAPER_PLANE_TILT,
            Page::Security => ph::LOCK_KEY,
            Page::Audit => ph::LIST_MAGNIFYING_GLASS,
            Page::Terminal => ph::TERMINAL_WINDOW,
            Page::Editor => ph::CODE,
            Page::Git => ph::GIT_BRANCH,
            Page::Browser => ph::GLOBE,
            Page::Ai => ph::SPARKLE,
            Page::About => ph::INFO,
        }
    }

    /// Stable key (the Fluent key) used for layout persistence and commands.
    pub fn key(self) -> &'static str {
        Page::all()
            .iter()
            .find(|(p, _)| *p == self)
            .map(|(_, k)| *k)
            .unwrap_or("settings-general")
    }
    pub fn by_key(key: &str) -> Option<Page> {
        // The data folder moved from its own page to About (2026-10-12);
        // layouts saved before still name the old page.
        if key == "settings-data" {
            return Some(Page::About);
        }
        // Settings → Welcome moved to the Home tab (2026-10-15).
        if key == "settings-welcome" {
            return Some(Page::General);
        }
        Page::all().iter().find(|(_, k)| *k == key).map(|(p, _)| *p)
    }
}

/// Settings state plus the effects the pages produced this frame, shared
/// between the shell (which applies effects) and the Settings tab (which
/// draws the pages).
pub struct SettingsHub {
    pub state: SettingsState,
    pub effects: Vec<SettingsEffect>,
}

impl Default for SettingsHub {
    fn default() -> Self {
        Self {
            state: SettingsState {
                page: Page::General,
                ..Default::default()
            },
            effects: Vec::new(),
        }
    }
}

pub type SharedSettings = std::sync::Arc<parking_lot::Mutex<SettingsHub>>;

/// Which set of variables the Environments page's right column is
/// editing when it is not an environment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VarSource {
    /// An API collection's own variables, by collection id, with its
    /// name for the heading.
    Collection(String, String),
    /// The application-wide set (`hs_core::globals`).
    Globals,
}

/// A `Kv` list as editor rows: the editor's row has a secret flag the
/// collection row has not, so the two are converted at the edges.
fn kv_to_rows(list: &[tool_api::model::Kv]) -> Vec<KvRow> {
    list.iter()
        .map(|v| KvRow {
            enabled: v.enabled,
            key: v.key.clone(),
            value: v.value.clone(),
            secret: false,
        })
        .collect()
}

fn rows_to_kv(rows: &[KvRow]) -> Vec<tool_api::model::Kv> {
    rows.iter()
        .filter(|r| !r.key.trim().is_empty())
        .map(|r| tool_api::model::Kv {
            enabled: r.enabled,
            key: r.key.trim().to_string(),
            value: r.value.clone(),
            description: String::new(),
        })
        .collect()
}

/// An answer on its way back from the runtime, read by the page that
/// asked for it.
type Slot<T> = std::sync::Arc<parking_lot::Mutex<Option<T>>>;

#[derive(Default)]
pub struct SettingsState {
    pub page: Page,
    /// Settings → Audit Log: its records, filters and dialogs.
    pub audit: crate::settings_audit::AuditPageState,
    pub env_selected: Option<String>,
    pub env_draft: Option<(Environment, Vec<KvRow>)>,
    pub env_copy: Option<EnvCopyState>,
    /// Settings -> Environments: a collection's variables or the
    /// application-wide globals being edited in the right column, in
    /// place of an environment (owner's requirement, 2026-10-29).
    pub var_source: Option<VarSource>,
    pub var_draft: Vec<KvRow>,
    /// The "Compare With…" dialog over a collection's variables.
    pub col_copy: Option<ColCopyState>,
    pub conn_selected: Option<String>,
    pub conn_draft: Option<(ConnectionProfile, String)>,
    /// Settings -> Editor -> Project List: which project is open for
    /// editing, and the copy being edited. The draft carries the Git
    /// identity read from the repository itself, so Save writes back only
    /// what was actually changed on screen.
    pub project_selected: Option<String>,
    pub project_draft: Option<ProjectDraft>,
    /// Settings -> ETL: the Hop project open for editing, the copy being
    /// edited, and the one whose Delete is waiting to be confirmed.
    pub etl_selected: Option<String>,
    pub etl_draft: Option<hs_core::projects::ProjectEntry>,
    /// Settings → API Client: the proxy password as it is typed, until
    /// Store moves it to the vault. Never written to the settings.
    pub api_proxy_password: String,
    /// The same for each client certificate's passphrase, by its place
    /// in the list.
    pub api_cert_passphrases: Vec<String>,
    /// The client certificate whose Remove is waiting to be confirmed.
    pub api_cert_confirm_remove: Option<usize>,
    pub etl_confirm_remove: Option<String>,
    /// Settings → Editor → Snippets: the one that is open, and the one
    /// that is about to be deleted.
    pub snippet_open: Option<usize>,
    pub snippet_remove: Option<usize>,
    /// Settings -> Git -> Repositories: the entry open for editing and
    /// the copy being edited (docs/tools/git-activity.md §3).
    pub repo_selected: Option<String>,
    pub repo_draft: Option<RepoDraft>,
    /// Settings -> Git -> Git Credentials: the same pair for a credential.
    pub cred_selected: Option<String>,
    pub cred_draft: Option<hs_core::git_hosts::GitCredential>,
    /// Remove Credential was clicked once; the second click does it.
    pub cred_confirm_remove: bool,
    /// Fetch Project: the host's listing, the request in flight, and
    /// the search typed into the dropdown.
    pub repo_projects: Option<Vec<tool_git::hosts::Project>>,
    pub repo_projects_slot: Slot<Result<Vec<tool_git::hosts::Project>, String>>,
    pub repo_projects_busy: bool,
    pub repo_project_filter: String,
    /// A clone started by Save: the entry to record once it lands.
    pub repo_clone: Option<(hs_core::git_repos::RepoEntry, Slot<Result<(), String>>)>,
    /// The credential Test in flight, by credential id.
    pub cred_test: Option<(String, Slot<Result<String, String>>)>,
    pub shortcut_edit: HashMap<String, String>,
    pub shortcut_filter: String,
    pub confirm_delete: Option<(String, String, bool)>, // id, name, is_env
    pub ai: crate::settings_ai::AiPageState,
    /// Workspace page: the name being edited and which workspace it belongs
    /// to, so switching workspaces does not carry a stale draft over.
    pub ws_name: Option<(String, String)>,
    /// Workspace page: the other workspace whose environments are compared.
    pub ws_compare: String,
    /// Settings → Containers: the text being typed into a registry or
    /// chart-repository password before it is saved to the vault. One
    /// buffer, as the connection forms use.
    pub registry_scratch: String,
    /// Appearance page: (tool id, title) of every tool, for the rail order.
    pub rail_tools: Vec<(String, String)>,
    /// Appearance page: the workspace whose rail is being edited (`None`
    /// = the open one).
    pub rail_ws: Option<String>,
    /// The Test Connection in flight (or its answer), and the connection it
    /// belongs to, so a slow server cannot report onto another profile.
    pub conn_test: Option<crate::conn_test::Test>,
    /// Security page: the credentials row whose secrets are uncovered, and
    /// the `ui.input().time` they go back under. One row at a time, and it
    /// lapses on its own — an uncovered secret left on screen is the
    /// thing this page must not leave behind.
    pub reveal: Option<(String, f64)>,
    /// The master-password prompt that is open, and what it will do.
    pub ask: Option<Ask>,
    /// The Edit Secret dialog, once the master password has been accepted.
    pub edit_secret: Option<EditSecret>,
    /// Terminal page: the CLI profile being added or edited.
    pub cli_draft: Option<hs_core::settings::CliProfile>,
    /// Terminal page: the CLI profile whose removal is being confirmed.
    pub cli_confirm: Option<String>,
    /// Terminal page: commands found on PATH that are not in the list yet.
    pub cli_suggestions: Option<Vec<String>>,
    /// The search of PATH for them, under way on the blocking pool.
    pub cli_suggesting: Option<hs_core::runtime::Offload<Vec<String>>>,
    /// Set by an activity's Add jump (FEAT-0093): the next form drawn on
    /// the page scrolls into view and takes the keyboard, or, on a page
    /// whose form waits for a kind, its list section scrolls into view.
    pub focus_form: bool,
    /// Set by a Manage jump (CR-0044): the section to scroll to the top
    /// of the view the next time it is drawn.
    pub focus_section: Option<FocusSection>,
}

/// A Settings section a dashboard's Manage button lands on (CR-0044).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusSection {
    ProjectList,
    GitRepos,
    GitCredentials,
}

impl SettingsState {
    /// Open an empty form for a new profile of `kind`, with the kind's
    /// defaults filled in, as the kind buttons on Containers, Queue,
    /// Automation and Tracker do.
    pub fn open_kind_draft(&mut self, kind: &str) {
        let draft = new_kind_draft(kind);
        self.conn_selected = Some(draft.id.clone());
        let text = toml::to_string_pretty(&draft.fields).unwrap_or_default();
        self.conn_draft = Some((draft, text));
    }
}

/// The kinds a profile of `kind` may switch to in its form, and whether
/// that is a page of its own (Containers, Queue, Automation, Tracker)
/// rather than Settings -> Connections, which offers every kind.
pub(crate) fn kind_family(kind: &str) -> (&'static [&'static str], bool) {
    use hs_core::connections as c;
    if c::is_container_kind(kind) {
        (c::CONTAINER_KINDS, true)
    } else if c::is_queue_kind(kind) {
        (c::QUEUE_KINDS, true)
    } else if c::is_automation_kind(kind) {
        (c::AUTOMATION_KINDS, true)
    } else if c::is_tracker_kind(kind) {
        (c::TRACKER_KINDS, true)
    } else if c::is_idm_kind(kind) {
        (c::IDM_KINDS, true)
    } else if c::is_analytics_kind(kind) {
        (c::ANALYTICS_KINDS, true)
    } else if c::is_email_kind(kind) {
        (c::EMAIL_KINDS, true)
    } else if c::is_etl_kind(kind) {
        (c::ETL_KINDS, true)
    } else {
        (c::KINDS, false)
    }
}

/// A new profile of `kind` named after it, with the kind's defaults, so
/// the form opens on something that would work rather than on empty
/// fields.
pub fn new_kind_draft(kind: &str) -> ConnectionProfile {
    use hs_core::connections as c;
    let mut draft = ConnectionProfile {
        name: format!("New {}", c::kind_label(kind)),
        kind: kind.to_string(),
        ..Default::default()
    };
    if c::is_container_kind(kind) {
        hs_container::profile::ContainerFields::default().write_into(&mut draft.fields);
    } else if c::is_queue_kind(kind) {
        tool_queue::profile::QueueFields::from_table(kind, &draft.fields)
            .write_into(&mut draft.fields);
    } else if c::is_automation_kind(kind) {
        tool_automation::profile::AutomationFields::from_table(kind, &draft.fields)
            .write_into(&mut draft.fields);
    } else if c::is_tracker_kind(kind) {
        tool_tracker::profile::TrackerFields::from_table(kind, &draft.fields)
            .write_into(&mut draft.fields);
    } else if c::is_idm_kind(kind) {
        tool_idm::profile::IdmFields::from_table(kind, &draft.fields).write_into(&mut draft.fields);
    } else if c::is_analytics_kind(kind) {
        tool_analytics::profile::AnalyticsFields::from_table(kind, &draft.fields)
            .write_into(&mut draft.fields);
    } else if c::is_email_kind(kind) {
        tool_email::profile::EmailFields::from_table(kind, &draft.fields)
            .write_into(&mut draft.fields);
    } else if c::is_etl_kind(kind) {
        tool_etl::server::profile::HopFields::from_table(&draft.fields)
            .write_into(&mut draft.fields);
    } else if kind == "elasticsearch" {
        hs_core::elastic::ElasticFields::default().write_into(&mut draft.fields);
    }
    draft
}

/// What the master-password prompt is for.
pub struct Ask {
    pub row: String,
    /// `true` opens the edit dialog; `false` only reveals the row.
    pub edit: bool,
    pub typed: String,
    pub error: Option<String>,
    /// The typed password being checked, off the UI thread (BUG-0084).
    pub work: Option<crate::vault_work::VaultWork>,
}

/// The password and key of one row, being edited.
pub struct EditSecret {
    pub row: String,
    pub name: String,
    pub password: String,
    pub key: String,
    /// The row has a key secret slot (an SSH key host).
    pub key_editable: bool,
    pub error: Option<String>,
}

/// A workspace's logo, or `None` when it has none set.
fn ws_logo(
    s: &Services,
    registry: &hs_core::workspace::Registry,
    name: &str,
) -> Option<egui::Image<'static>> {
    registry
        .workspaces
        .iter()
        .find(|w| w.name == name)
        .map(|w| s.paths.resolve_path(&w.path))
        .and_then(|root| crate::app::ws_logo_image(&root))
}

/// Draw a workspace's logo (its lettered tile when it has none, CR-0082)
/// at `size`.
/// Every place that names a workspace shows the same mark, at one of the
/// `crate::app::WS_MARK_*` sizes, centred on the name beside it.
fn ws_icon(
    ui: &mut egui::Ui,
    s: &Services,
    registry: &hs_core::workspace::Registry,
    name: &str,
    size: f32,
) {
    crate::app::ws_mark(ui, name, ws_logo(s, registry, name), size);
}

/// A workspace's mark for a dropdown (CR-0081), the same picture as
/// [`ws_icon`].
fn ws_dropdown_mark(
    s: &Services,
    registry: &hs_core::workspace::Registry,
    name: &str,
) -> hs_ui::form::Mark {
    crate::app::ws_dropdown_mark(name, ws_logo(s, registry, name))
}

/// The "Copy Variables From…" dialog on the Environments page: which source
/// workspace and environment to copy from, and which of its keys are ticked.
#[derive(Default)]
pub struct EnvCopyState {
    pub source_ws: String,
    pub source_env: String,
    pub selected: std::collections::HashSet<String>,
    /// The (workspace, env) the `selected` set was seeded for, so a changed
    /// source re-seeds the ticks (missing keys on by default).
    pub seeded_for: Option<(String, String)>,
}

/// The compare/copy/sync dialog for a collection's variables: another
/// collection of this or any workspace is the source (owner's
/// requirement, 2026-10-29).
#[derive(Default)]
pub struct ColCopyState {
    pub source_ws: String,
    pub source_col: String,
    pub selected: std::collections::HashSet<String>,
    pub seeded_for: Option<(String, String)>,
}

pub enum SettingsEffect {
    SettingsChanged,
    CheckUpdates,
    DownloadUpdate,
    InstallUpdate,
    RevertUpdate,
    SkipUpdate(String),
    ThemeChanged,
    FontsChanged,
    LockVault,
    ChangeMasterPassword,
    EnvironmentsChanged,
    /// Import variables into the environment currently being edited.
    ImportEnvironment,
    /// Write the environment being edited to a file in this format.
    ExportEnvironment(tool_api::env_export::Format),
    ConnectionsChanged,
    /// Settings -> Editor -> Project List -> Remove: ask first, then
    /// drop the entry and close the tab that had it open. The
    /// **folder is never touched** - this is the list forgetting a
    /// reference, not a delete (owner's requirement, 2026-10-26),
    /// which is why the confirmation says so in as many words.
    ConfirmRemoveProject(String, String),
    /// A saved item deleted here (an ETL project): close the tabs that
    /// show it, as [`hs_core::tool::Action::CloseTabsShowing`] (BUG-0139).
    CloseTabsShowing(String),
    /// A Git credential deleted here: close the host tabs bound to it,
    /// as a deleted connection's are (BUG-0139).
    CloseTabsForConnection(String),
    /// Open this project folder in the Editor, in the tab it already has
    /// or in a new one.
    OpenProject(std::path::PathBuf),
    /// Settings -> Git -> Repositories -> Remove From List: ask first,
    /// then drop the entry and close the Git tabs that show it. The
    /// folder is never touched (docs/tools/git-activity.md §4).
    ConfirmRemoveRepo(String, String),
    /// Open this repository in the Git activity, in the tab it already
    /// has or in a new one.
    OpenRepo(std::path::PathBuf),
    /// Settings -> Connections -> Connect: open this saved profile in its
    /// own activity, in the tab it already has or in a new one.
    OpenConnection {
        tool: String,
        id: String,
    },
    /// Sign in to the registry at this index of
    /// `settings.containers.registries` (owner's request, 2026-10-24).
    RegistrySignIn(usize),
    /// Run `helm repo add` for the chart repository at this index.
    ChartRepoAdd(usize),
    /// Rename the open workspace (the shell owns the registry).
    RenameWorkspace(String),
    /// Delete the open workspace after the shell's confirmation.
    DeleteWorkspace,
    /// The workspace logo changed on disk: drop the cached image.
    WorkspaceLogoChanged,
    /// A picked file being copied off the UI thread (BUG-0166): the toast
    /// that says it was, or why not, and whether it is the workspace's
    /// logo (which the shell then reloads).
    FileCopied(hs_core::runtime::Offload<Result<String, String>>, bool),
    Toast(hs_core::tool::ToastLevel, String),
    /// Settings → General → Export: the shell confirms the master password
    /// and picks the file.
    ExportSettings,
    ImportSettings,
    /// Settings → Editor: install a language server or debug adapter by
    /// running its command in a new terminal tab.
    RunInTerminal(String),
    /// Settings → Editor: open a download page in the browser.
    OpenUrl(String),
    /// Accessibility → Read Aloud: read this text with the configured voice.
    SpeakSample(String),
    /// Put a secret on the clipboard and start the clearing timer
    /// (Settings → Security → Clear Clipboard After).
    CopySecret(String),
    /// Run one of the shell's own actions (`ws:<name>`, `ws.new`): the
    /// settings page has no `ToolContext` to push commands through.
    RunAction(String),
    StopSpeaking,
    /// Copy the environments `from` lacks into `to` (names that exist are
    /// skipped). Either may be the open workspace.
    SyncEnvironments {
        from: String,
        to: String,
    },
}

/// The category list (drawn in the sidebar of the Settings tab).
pub fn page_list(ui: &mut egui::Ui, theme: &Theme, services: &Services, state: &mut SettingsState) {
    form::header_bar(ui, theme, |ui| {
        ui.label(
            egui::RichText::new(services.t("settings"))
                .strong()
                .size(15.0),
        );
    });
    egui::ScrollArea::vertical()
        .id_salt("settings-pages")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for (page, key) in Page::all() {
                if form::list_row(
                    ui,
                    theme,
                    state.page == page,
                    page.icon(),
                    &services.t(key),
                    None,
                )
                .clicked()
                {
                    state.page = page;
                }
                ui.add_space(2.0);
            }
        });
}

/// The selected page. Effects are appended for the shell to apply.
pub fn page(
    ui: &mut egui::Ui,
    theme: &Theme,
    services: &Services,
    state: &mut SettingsState,
    effects: &mut Vec<SettingsEffect>,
) {
    // Every row of a Settings page - a stacked checkbox, a hint, a button
    // row, a paragraph - has the grid's row gap above and below, so no two
    // rows touch; buttons side by side keep the button gap (CR-0080).
    let saved = ui.spacing().item_spacing;
    ui.spacing_mut().item_spacing = egui::vec2(form::BUTTON_GAP, form::ROW_GAP);
    // One label column per page, across all its cards, so controls line
    // up from card to card (owner, 2026-11-06).
    let id = ("settings-page", state.page);
    form::page_labels(ui, id, |ui| page_inner(ui, theme, services, state, effects));
    ui.spacing_mut().item_spacing = saved;
}

fn page_inner(
    ui: &mut egui::Ui,
    theme: &Theme,
    services: &Services,
    state: &mut SettingsState,
    effects: &mut Vec<SettingsEffect>,
) {
    match state.page {
        Page::General => general(ui, theme, services, effects),
        Page::Appearance => appearance(ui, theme, services, state, effects),
        Page::Accessibility => accessibility(ui, theme, services, effects),
        Page::Workspace => workspace(ui, theme, services, state, effects),
        Page::Shortcuts => shortcuts(ui, theme, services, state, effects),
        Page::Environments => environments(ui, theme, services, state, effects),
        Page::Connections => connections(ui, theme, services, state, effects),
        Page::Containers => containers(ui, theme, services, state, effects),
        Page::Queue => queue(ui, theme, services, state, effects),
        Page::Automation => automation(ui, theme, services, state, effects),
        Page::Tracker => tracker(ui, theme, services, state, effects),
        Page::Identity => identity(ui, theme, services, state, effects),
        Page::Analytics => analytics(ui, theme, services, state, effects),
        Page::Email => email(ui, theme, services, state, effects),
        Page::Etl => etl(ui, theme, services, state, effects),
        Page::Api => api(ui, theme, services, state, effects),
        Page::Security => security(ui, theme, services, state, effects),
        Page::Audit => crate::settings_audit::page(
            ui,
            theme,
            services,
            &state.ai.activity_icons,
            &mut state.audit,
            effects,
        ),
        Page::Terminal => terminal(ui, theme, services, state, effects),
        Page::Editor => editor(ui, theme, services, state, effects),
        Page::Git => git(ui, theme, services, state, effects),
        Page::Browser => browser(ui, theme, services, effects),
        Page::Ai => crate::settings_ai::page(ui, theme, services, &mut state.ai, effects),
        Page::About => about(ui, theme, services, effects),
    }
}

// ---------------------------------------------------------------------------

/// Name, logo and folder of the workspace that is open. The logo can be
/// changed here after creation, not only in the New Workspace dialog.
fn workspace(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    state: &mut SettingsState,
    effects: &mut Vec<SettingsEffect>,
) {
    form::page_title(
        ui,
        theme,
        &s.t("settings-workspace"),
        Some(&s.t("settings-workspace-sub")),
    );
    let current = s.workspace.read().meta.name.clone();
    let root = s.workspace.read().root().to_path_buf();
    // Every workspace, not only the one that is open: this page is where
    // someone comes to see what there is. Owner's requirement, 2026-10-17.
    let registry = hs_core::workspace::Registry::load_kept(&s.paths);
    form::section(ui, theme, &s.t("settings-workspace-section-list"), |ui| {
        for w in &registry.workspaces {
            let open = w.name == current;
            // A list to pick from, not a table: a larger logo and name
            // (owner's request, 2026-10-23).
            let mut switch = false;
            let row = ui.scope(|ui| {
                hs_ui::form::centred_row(ui, |ui| {
                    ws_icon(ui, s, &registry, &w.name, crate::app::WS_MARK_LIST);
                    ui.add_space(4.0);
                    ui.add(
                        egui::Label::new(egui::RichText::new(&w.name).strong().size(15.0))
                            .selectable(false),
                    );
                    ui.add(
                        egui::Label::new(egui::RichText::new(&w.path).color(theme.text_muted))
                            .selectable(false)
                            .truncate(),
                    );
                    if open {
                        ui.label(
                            egui::RichText::new(s.t("settings-workspace-open-now"))
                                .small()
                                .color(theme.success),
                        );
                    }
                    // A Switch button in a fixed right-hand column, disabled
                    // for the workspace already open (owner's CR-0040).
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let b = ui
                            .add_enabled_ui(!open, |ui| {
                                form::button(
                                    ui,
                                    theme,
                                    hs_ui::icons::ph::ARROWS_LEFT_RIGHT,
                                    &s.t("settings-workspace-switch"),
                                )
                            })
                            .inner;
                        let b = if open {
                            b.on_disabled_hover_text(s.t("settings-workspace-current-tip"))
                        } else {
                            b.tip(s.t("settings-workspace-switch-hint"))
                        };
                        if b.clicked() {
                            switch = true;
                        }
                    });
                });
            });
            let r = ui.interact(
                row.response.rect,
                ui.id().with(("ws-row", &w.name)),
                egui::Sense::click(),
            );
            if !open && (r.clicked() || switch) {
                effects.push(SettingsEffect::RunAction(format!("ws:{}", w.name)));
            }
            if !open {
                r.tip(s.t("settings-workspace-switch-hint"));
            }
        }
        if form::primary_button(
            ui,
            theme,
            &format!("{} {}", hs_ui::icons::ph::PLUS, s.t("workspace-new")),
        )
        .clicked()
        {
            effects.push(SettingsEffect::RunAction("ws.new".into()));
        }
    });
    ui.add_space(8.0);
    // The draft follows the open workspace; switching discards an edit.
    let draft = match &mut state.ws_name {
        Some((ws, _)) if *ws == current => state.ws_name.as_mut().map(|(_, n)| n).unwrap(),
        _ => {
            state.ws_name = Some((current.clone(), current.clone()));
            state.ws_name.as_mut().map(|(_, n)| n).unwrap()
        }
    };

    form::section(
        ui,
        theme,
        &s.t("settings-workspace-section-identity"),
        |ui| {
            form::field_grid(ui, "ws-identity", |ui| {
                form::label(ui, &s.t("workspace-name"));
                form::text_field(ui, draft, &s.t("workspace-name-hint"));
                ui.end_row();
                let changed = draft.trim() != current && !draft.trim().is_empty();
                form::control_row(ui, |ui| {
                    if ui
                        .add_enabled_ui(changed && current != "default", |ui| {
                            form::button(
                                ui,
                                theme,
                                hs_ui::icons::ph::PENCIL_SIMPLE,
                                &s.t("settings-workspace-rename"),
                            )
                        })
                        .inner
                        .clicked()
                    {
                        effects.push(SettingsEffect::RenameWorkspace(draft.trim().to_string()));
                    }
                });
                if current == "default" {
                    form::row_hint(ui, theme, &s.t("settings-workspace-default-name-hint"));
                }
                form::label(ui, &s.t("workspace-logo"));
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        let (rect, _) =
                            ui.allocate_exact_size(egui::vec2(44.0, 44.0), egui::Sense::hover());
                        ui.painter().rect_filled(rect, 6.0, theme.surface);
                        match hs_core::workspace::workspace_icon_file(&root)
                            .and_then(|p| crate::app::logo_image(&p))
                        {
                            Some(img) => img
                                .fit_to_exact_size(egui::vec2(40.0, 40.0))
                                .paint_at(ui, rect.shrink(2.0)),
                            None => {
                                hs_ui::lettered::paint(ui.painter(), rect.shrink(2.0), &current)
                            }
                        }
                        ui.add_space(8.0);
                        if let Some(p) = hs_core::file_dialog::one(
                            "settings-workspace-logo",
                            form::button(
                                ui,
                                theme,
                                hs_ui::icons::ph::IMAGE,
                                &s.t("workspace-logo-choose"),
                            )
                            .clicked(),
                            || {
                                hs_core::file_dialog::Dialog::new()
                                    .add_filter("Image", hs_core::workspace::ICON_EXTS)
                                    .pick_file()
                            },
                        ) {
                            // Copied on the blocking pool (BUG-0166).
                            let (root, done) = (root.clone(), s.t("settings-workspace-logo-set"));
                            effects.push(SettingsEffect::FileCopied(
                                s.runtime.offload(move || {
                                    hs_core::workspace::set_workspace_icon(&root, &p)
                                        .map(|_| done)
                                        .map_err(|e| e.to_string())
                                }),
                                true,
                            ));
                        }
                        if let Some(existing) = hs_core::workspace::workspace_icon_file(&root)
                            && form::button(
                                ui,
                                theme,
                                hs_ui::icons::ph::X,
                                &s.t("workspace-logo-remove"),
                            )
                            .clicked()
                        {
                            match std::fs::remove_file(&existing) {
                                Ok(()) => {
                                    effects.push(SettingsEffect::WorkspaceLogoChanged);
                                    effects.push(SettingsEffect::Toast(
                                        hs_core::tool::ToastLevel::Success,
                                        s.t("settings-workspace-logo-removed"),
                                    ));
                                }
                                Err(e) => effects.push(SettingsEffect::Toast(
                                    hs_core::tool::ToastLevel::Error,
                                    e.to_string(),
                                )),
                            }
                        }
                    });
                });
                ui.end_row();
                form::row_hint(ui, theme, &s.t("workspace-logo-hint"));
                form::label(ui, &s.t("settings-workspace-delete-label"));
                ui.vertical(|ui| {
                    let others = hs_core::workspace::Registry::load_kept(&s.paths)
                        .names()
                        .into_iter()
                        .filter(|n| n != &current)
                        .count();
                    if ui
                        .add_enabled_ui(others > 0, |ui| {
                            form::danger_button(
                                ui,
                                theme,
                                &format!(
                                    "{} {}",
                                    hs_ui::icons::TRASH,
                                    s.t("settings-workspace-delete")
                                ),
                            )
                        })
                        .inner
                        .clicked()
                    {
                        effects.push(SettingsEffect::DeleteWorkspace);
                    }
                });
                ui.end_row();
                form::row_hint(ui, theme, &s.t("settings-workspace-delete-hint"));
            });
        },
    );

    form::section(ui, theme, &s.t("settings-workspace-section-envs"), |ui| {
        form::hint(ui, theme, &s.t("settings-workspace-envs-hint"));
        let registry = hs_core::workspace::Registry::load_kept(&s.paths);
        let others: Vec<String> = registry
            .names()
            .into_iter()
            .filter(|n| *n != current)
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        if others.is_empty() {
            form::hint(ui, theme, &s.t("settings-workspace-envs-none"));
        } else {
            if !others.contains(&state.ws_compare) {
                state.ws_compare = others[0].clone();
            }
            form::field_grid(ui, "ws-compare", |ui| {
                form::label(ui, &s.t("settings-workspace-compare-with"));
                let grown = hs_ui::form::growing_combo(ui, egui::Id::new("ws-compare-with"))
                    .width(form::FIELD_MIN_WIDTH);
                form::mark_combo(
                    ui,
                    grown,
                    ws_dropdown_mark(s, &registry, &state.ws_compare),
                    state.ws_compare.clone(),
                    |ui| {
                        for n in &others {
                            form::mark_selectable_value(
                                ui,
                                &mut state.ws_compare,
                                n.clone(),
                                ws_dropdown_mark(s, &registry, n),
                                n,
                            );
                        }
                    },
                );
                ui.end_row();
            });
            let here: Vec<(String, usize, bool)> = s
                .environments
                .read()
                .all()
                .iter()
                .map(|e| (e.name.clone(), e.variables.len(), e.protected))
                .collect();
            let there: Vec<(String, usize, bool)> = registry
                .peek(&s.paths, &state.ws_compare)
                .map(|ws| {
                    hs_core::environments::Environments::load(&ws.environments_dir())
                        .all()
                        .iter()
                        .map(|e| (e.name.clone(), e.variables.len(), e.protected))
                        .collect()
                })
                .unwrap_or_default();
            let mut names: Vec<String> = here
                .iter()
                .chain(there.iter())
                .map(|(n, _, _)| n.clone())
                .collect();
            names.sort();
            names.dedup();
            egui::Grid::new("ws-env-compare")
                .striped(true)
                .min_col_width(120.0)
                .show(ui, |ui| {
                    ui.label(egui::RichText::new(s.t("env-name")).strong());
                    // Each column is headed by its workspace, with the
                    // same mark the switcher and Home show.
                    for name in [&current, &state.ws_compare] {
                        ui.horizontal(|ui| {
                            ws_icon(ui, s, &registry, name, crate::app::WS_MARK_ROW);
                            ui.label(egui::RichText::new(name).strong());
                        });
                    }
                    ui.end_row();
                    let cell = |ui: &mut egui::Ui, e: Option<&(String, usize, bool)>| match e {
                        Some((_, vars, protected)) => {
                            ui.label(format!(
                                "{} {}{}",
                                hs_ui::icons::CHECK,
                                s.i18n.t_args(
                                    "settings-workspace-env-vars",
                                    &[("count", &vars.to_string())]
                                ),
                                if *protected { " 🔒" } else { "" }
                            ));
                        }
                        None => {
                            ui.colored_label(theme.text_muted, "—");
                        }
                    };
                    for n in &names {
                        ui.label(n);
                        cell(ui, here.iter().find(|(x, _, _)| x == n));
                        cell(ui, there.iter().find(|(x, _, _)| x == n));
                        ui.end_row();
                    }
                });
            form::centred_row(ui, |ui| {
                let missing_here = names
                    .iter()
                    .filter(|n| !here.iter().any(|(x, _, _)| x == *n))
                    .count();
                let missing_there = names
                    .iter()
                    .filter(|n| !there.iter().any(|(x, _, _)| x == *n))
                    .count();
                if ui
                    .add_enabled_ui(missing_here > 0, |ui| {
                        form::button(
                            ui,
                            theme,
                            hs_ui::icons::ph::DOWNLOAD_SIMPLE,
                            &s.i18n.t_args(
                                "settings-workspace-copy-here",
                                &[("count", &missing_here.to_string())],
                            ),
                        )
                    })
                    .inner
                    .clicked()
                {
                    effects.push(SettingsEffect::SyncEnvironments {
                        from: state.ws_compare.clone(),
                        to: current.clone(),
                    });
                }
                if ui
                    .add_enabled_ui(missing_there > 0, |ui| {
                        form::button(
                            ui,
                            theme,
                            hs_ui::icons::ph::UPLOAD_SIMPLE,
                            &s.i18n.t_args(
                                "settings-workspace-copy-there",
                                &[("count", &missing_there.to_string())],
                            ),
                        )
                    })
                    .inner
                    .clicked()
                {
                    effects.push(SettingsEffect::SyncEnvironments {
                        from: current.clone(),
                        to: state.ws_compare.clone(),
                    });
                }
            });
            form::hint(ui, theme, &s.t("settings-workspace-sync-hint"));
        }
    });

    form::section(ui, theme, &s.t("settings-workspace-section-folder"), |ui| {
        ui.add(
            egui::Label::new(egui::RichText::new(root.display().to_string()).monospace()).wrap(),
        );
        if form::button(
            ui,
            theme,
            hs_ui::icons::ph::FOLDER_OPEN,
            &s.t("settings-workspace-open-folder"),
        )
        .clicked()
        {
            open_folder(s, &root);
        }
        form::hint(ui, theme, &s.t("settings-workspace-folder-hint"));
    });
}

/// Window Size, at the foot of the Startup card (owner's request,
/// 2026-10-23). The width and height are the live inner size, so they follow
/// the window as it is dragged; typing in them resizes it. The picker is
/// Full Screen (maximise) or Custom (the size beside it). The floor is
/// `WindowState::MIN_SIZE`, strict: the viewport enforces it, this form
/// cannot ask for less, and a saved geometry below it is replaced on load.
fn window_size(ui: &mut egui::Ui, theme: &Theme, s: &Services) {
    use crate::window_state::{SizePreset, WindowState};

    let (inner, monitor, maximized) = ui.ctx().input(|i| {
        let vp = i.viewport();
        (
            vp.inner_rect.map(|r| r.size()),
            vp.monitor_size,
            vp.maximized.unwrap_or(false),
        )
    });
    let Some(inner) = inner else { return };
    let monitor = monitor.unwrap_or(egui::vec2(1920.0, 1080.0));
    // Never offer more than the screen holds, nor less than the window's own
    // size when the screen reports smaller than it.
    let ceiling = egui::vec2(
        monitor.x.max(inner.x).max(WindowState::MIN_SIZE[0]),
        monitor.y.max(inner.y).max(WindowState::MIN_SIZE[1]),
    );

    form::subsection(ui, theme, &s.t("settings-window-size"));

    let mut apply: Option<SizePreset> = None;
    let mut resize: Option<egui::Vec2> = None;
    form::field_grid(ui, "window-size-grid", |ui| {
        form::label(ui, &s.t("settings-window-preset"));
        let current = SizePreset::of(maximized);
        egui::ComboBox::from_id_salt("window-preset")
            .width(form::FIELD_MIN_WIDTH)
            .selected_text(s.t(current.key()))
            .show_ui(ui, |ui| {
                for p in SizePreset::ALL {
                    if hs_ui::form::add_selectable(
                        ui,
                        egui::Button::selectable(current == p, s.t(p.key())),
                    )
                    .clicked()
                    {
                        apply = Some(p);
                        ui.close();
                    }
                }
            });
        ui.end_row();

        form::label(ui, &s.t("settings-window-dimensions"));
        let mut w = inner.x.round();
        let mut h = inner.y.round();
        hs_ui::form::centred_row(ui, |ui| {
            let a = ui.add(hs_ui::scroll::Wheel(
                egui::DragValue::new(&mut w)
                    .speed(1.0)
                    .range(WindowState::MIN_SIZE[0]..=ceiling.x)
                    .suffix(" px"),
            ));
            ui.label("\u{d7}");
            let b = ui.add(hs_ui::scroll::Wheel(
                egui::DragValue::new(&mut h)
                    .speed(1.0)
                    .range(WindowState::MIN_SIZE[1]..=ceiling.y)
                    .suffix(" px"),
            ));
            if a.changed() || b.changed() {
                resize = Some(egui::vec2(w, h));
            }
        });
        ui.end_row();
        form::row_hint(
            ui,
            theme,
            &s.i18n.t_args(
                "settings-window-size-hint",
                &[
                    ("w", &WindowState::MIN_SIZE[0].to_string()),
                    ("h", &WindowState::MIN_SIZE[1].to_string()),
                ],
            ),
        );
    });

    let ctx = ui.ctx().clone();
    match apply {
        Some(SizePreset::Full) => ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(true)),
        // Custom restores the window to the size the fields show.
        Some(SizePreset::Custom) => ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(false)),
        None => {}
    }
    if let Some(size) = resize {
        // Leaving a maximised window maximised would swallow the size.
        if maximized {
            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(false));
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
    }
}

fn general(ui: &mut egui::Ui, theme: &Theme, s: &Services, effects: &mut Vec<SettingsEffect>) {
    form::page_title(
        ui,
        theme,
        &s.t("settings-general"),
        Some(&s.t("settings-general-sub")),
    );
    let mut settings = s.settings.write();
    let mut changed = false;
    form::section(ui, theme, &s.t("settings-section-startup"), |ui| {
        form::field_grid(ui, "general-grid", |ui| {
            form::label(ui, &s.t("settings-startup-workspace"));
            let registry = hs_core::workspace::Registry::load_kept(&s.paths);
            let names: Vec<String> = registry.workspaces.iter().map(|w| w.name.clone()).collect();
            let grown = hs_ui::form::growing_combo(ui, egui::Id::new("startup-ws"))
                .width(form::FIELD_MIN_WIDTH);
            form::mark_combo(
                ui,
                grown,
                ws_dropdown_mark(s, &registry, &settings.general.startup_workspace),
                settings.general.startup_workspace.clone(),
                |ui| {
                    for n in names {
                        if form::mark_selectable(
                            ui,
                            settings.general.startup_workspace == n,
                            ws_dropdown_mark(s, &registry, &n),
                            &n,
                        )
                        .clicked()
                        {
                            settings.general.startup_workspace = n.clone();
                            changed = true;
                        }
                    }
                },
            );
            ui.end_row();
            form::row_hint(ui, theme, &s.t("settings-startup-workspace-hint"));
            form::label(ui, &s.t("settings-language"));
            let mut lang = settings.general.language.clone();
            let auto = s.t("settings-language-auto");
            egui::ComboBox::from_id_salt("lang")
                .width(form::FIELD_MIN_WIDTH)
                .selected_text(if lang.is_empty() {
                    auto.clone()
                } else {
                    lang.clone()
                })
                .show_ui(ui, |ui| {
                    if hs_ui::form::selectable_value(ui, &mut lang, String::new(), auto.clone())
                        .clicked()
                    {
                        changed = true;
                    }
                    for l in hs_core::i18n::I18n::available() {
                        if hs_ui::form::selectable_value(ui, &mut lang, l.clone(), l).clicked() {
                            changed = true;
                        }
                    }
                });
            settings.general.language = lang;
            ui.end_row();
            changed |= form::checkbox_row(
                ui,
                &mut settings.general.restore_tabs,
                &s.t("settings-restore-tabs"),
            )
            .changed();
            changed |= form::checkbox_row(
                ui,
                &mut settings.general.double_shift_search,
                &s.t("settings-double-shift"),
            )
            .changed();
            form::row_hint(ui, theme, &s.t("settings-double-shift-hint"));
        });
        window_size(ui, theme, s);
    });
    form::section(ui, theme, &s.t("settings-section-behaviour"), |ui| {
        form::field_grid(ui, "behaviour-grid", |ui| {
            changed |= form::checkbox_row(
                ui,
                &mut settings.general.notify_done,
                &s.t("settings-notify-done"),
            )
            .changed();
            form::row_hint(ui, theme, &s.t("settings-notify-done-hint"));
            if settings.general.notify_done {
                form::sub_label(ui, &s.t("settings-notify-done-after"));
                let mut after = settings.general.notify_done_after.clamp(1, 300);
                let slider = egui::Slider::new(&mut after, 1..=300)
                    .logarithmic(true)
                    .suffix(" s");
                if form::slider(ui, theme, slider).changed() {
                    settings.general.notify_done_after = after;
                    changed = true;
                }
                ui.end_row();
            }
            form::label(ui, &s.t("settings-undo-limit"));
            let mut limit = settings.general.undo_limit.clamp(1, 100);
            let response = form::slider(
                ui,
                theme,
                egui::Slider::new(&mut limit, 1..=100).suffix(" steps"),
            );
            if response.tip(s.t("settings-undo-limit-hint")).changed() {
                settings.general.undo_limit = limit;
                changed = true;
            }
            ui.end_row();
            form::row_hint(ui, theme, &s.t("settings-undo-limit-hint"));
            form::label(ui, &s.t("settings-log-level"));
            let current = crate::dock::level_from_name(&settings.general.log_level);
            let mut chosen = current;
            egui::ComboBox::from_id_salt("settings-log-level")
                .width(form::FIELD_MIN_WIDTH)
                .selected_text(s.t(&format!(
                    "log-level-{}",
                    settings.general.log_level.trim().to_lowercase()
                )))
                .show_ui(ui, |ui| {
                    for (level, name) in crate::dock::LEVELS {
                        hs_ui::form::selectable_value(
                            ui,
                            &mut chosen,
                            level,
                            s.t(&format!("log-level-{name}")),
                        );
                    }
                });
            if chosen != current {
                settings.general.log_level = crate::dock::LEVELS
                    .iter()
                    .find(|(l, _)| *l == chosen)
                    .map(|(_, n)| n.to_string())
                    .unwrap_or_else(|| "info".into());
                changed = true;
            }
            ui.end_row();
            form::row_hint(ui, theme, &s.t("settings-log-level-hint"));
        });
    });
    drop(settings);
    form::section(ui, theme, &s.t("settings-section-portable"), |ui| {
        form::hint(ui, theme, &s.t("settings-portable-hint"));
        form::centred_row(ui, |ui| {
            if form::button(ui, theme, hs_ui::icons::ph::EXPORT, &s.t("settings-export")).clicked()
            {
                effects.push(SettingsEffect::ExportSettings);
            }
            if form::button(
                ui,
                theme,
                hs_ui::icons::ph::DOWNLOAD_SIMPLE,
                &s.t("settings-import"),
            )
            .clicked()
            {
                effects.push(SettingsEffect::ImportSettings);
            }
        });
        form::hint(ui, theme, &s.t("settings-portable-merge-hint"));
    });
    if changed {
        effects.push(SettingsEffect::SettingsChanged);
    }
}

/// Settings → Accessibility: read aloud through the operating system's
/// voice, and reduced motion.
fn accessibility(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    effects: &mut Vec<SettingsEffect>,
) {
    form::page_title(
        ui,
        theme,
        &s.t("settings-accessibility"),
        Some(&s.t("settings-accessibility-sub")),
    );
    let mut settings = s.settings.write();
    let mut changed = false;
    form::section(ui, theme, &s.t("settings-section-tts"), |ui| {
        form::field_grid(ui, "tts-grid", |ui| {
            changed |= form::checkbox_row_with_description(
                ui,
                &mut settings.accessibility.tts_enabled,
                &s.t("settings-tts-enabled"),
                &s.t("settings-tts-enabled-hint"),
            )
            .changed();
            form::sub_label(ui, &s.t("settings-tts-rate"));
            changed |= ui
                .add(hs_ui::scroll::Wheel(egui::Slider::new(
                    &mut settings.accessibility.tts_rate,
                    -10..=10,
                )))
                .changed();
            ui.end_row();
            form::control_row(ui, |ui| {
                form::centred_row(ui, |ui| {
                    if form::button(
                        ui,
                        theme,
                        hs_ui::icons::ph::SPEAKER_HIGH,
                        &s.t("settings-tts-test"),
                    )
                    .clicked()
                    {
                        effects.push(SettingsEffect::SpeakSample(s.t("settings-tts-sample")));
                    }
                    if form::button(ui, theme, hs_ui::icons::ph::STOP, &s.t("tts-stop")).clicked() {
                        effects.push(SettingsEffect::StopSpeaking);
                    }
                });
                if !hs_core::tts::Tts::available() {
                    form::note(
                        ui,
                        theme,
                        hs_ui::icons::WARNING,
                        &s.t("settings-tts-unavailable"),
                    );
                }
            });
            form::row_hint(ui, theme, &s.t("settings-tts-hint"));
        });
    });
    form::section(ui, theme, &s.t("settings-section-stt"), |ui| {
        form::field_grid(ui, "stt-grid", |ui| {
            changed |= form::checkbox_row_with_description(
                ui,
                &mut settings.accessibility.stt_enabled,
                &s.t("settings-stt-enabled"),
                &s.t("settings-stt-enabled-hint"),
            )
            .changed();
            if !hs_core::stt::Stt::available() {
                form::control_row(ui, |ui| {
                    form::note(
                        ui,
                        theme,
                        hs_ui::icons::INFO,
                        &s.t("settings-stt-unavailable"),
                    );
                });
            }
            form::sub_label(ui, &s.t("settings-stt-language"));
            changed |= form::text_field(
                ui,
                &mut settings.accessibility.stt_language,
                &s.t("settings-stt-language-hint"),
            )
            .changed();
            ui.end_row();
            form::sub_label(ui, &s.t("settings-stt-max"));
            changed |= ui
                .add(hs_ui::scroll::Wheel(
                    egui::Slider::new(&mut settings.accessibility.stt_max_secs, 5..=600)
                        .suffix(" s"),
                ))
                .changed();
            ui.end_row();
            form::row_hint(ui, theme, &s.t("settings-stt-max-hint"));
        });
    });
    form::section(ui, theme, &s.t("settings-section-motion"), |ui| {
        form::field_grid(ui, "motion-grid", |ui| {
            changed |= form::checkbox_row_with_description(
                ui,
                &mut settings.accessibility.reduce_motion,
                &s.t("settings-reduce-motion"),
                &s.t("settings-reduce-motion-hint"),
            )
            .changed();
        });
    });
    if changed {
        effects.push(SettingsEffect::SettingsChanged);
    }
}

fn updates(ui: &mut egui::Ui, theme: &Theme, s: &Services, effects: &mut Vec<SettingsEffect>) {
    use hs_core::updater::UpdateStatus;
    let mut changed = false;
    form::section(ui, theme, &s.t("settings-section-installed"), |ui| {
        form::field_grid(ui, "updates-info", |ui| {
            form::label(ui, &s.t("settings-about-version"));
            ui.monospace(s.version.to_string());
            ui.end_row();
            form::label(ui, &s.t("settings-data-folder"));
            ui.vertical(|ui| {
                // The folder and the button that opens it on one middle
                // line, a gap between them (owner, 2026-11-06, CR-0080).
                form::centred_row(ui, |ui| {
                    ui.monospace(s.paths.root().display().to_string());
                    ui.add_space(form::BUTTON_GAP);
                    if form::button(
                        ui,
                        theme,
                        hs_ui::icons::ph::FOLDER_OPEN,
                        &s.t("settings-data-open-folder"),
                    )
                    .tip(s.t("settings-data-open-folder-tip"))
                    .clicked()
                    {
                        open_folder(s, s.paths.root());
                    }
                });
                if let Some(r) = &s.paths.fallback_reason {
                    ui.colored_label(theme.warning, r);
                }
            });
            ui.end_row();
            form::row_hint(ui, theme, &s.t("settings-data-reset"));
            form::label(ui, &s.t("settings-updates-exe-folder"));
            match s.updater.exe_dir_writable() {
                Ok(dir) => {
                    ui.horizontal(|ui| {
                        ui.monospace(dir.display().to_string());
                        ui.colored_label(
                            theme.success,
                            format!("({})", s.t("settings-updates-writable")),
                        );
                    });
                }
                Err(_) => {
                    ui.colored_label(theme.warning, s.t("settings-updates-read-only"));
                }
            }
            ui.end_row();
        });
    });

    let status = s.updater.status();
    let last = s.settings.read().updates.last_check.clone();
    // One Updates card: the policy first, then Check for Updates and its
    // status (owner, 2026-11-06, CR-0080).
    form::section(ui, theme, &s.t("settings-section-updates"), |ui| {
        let mut settings = s.settings.write();
        form::field_grid(ui, "updates-policy", |ui| {
            form::label(ui, &s.t("settings-updates-channel"));
            ui.horizontal(|ui| {
                for (ch, key) in [
                    ("stable", "settings-updates-channel-stable"),
                    ("beta", "settings-updates-channel-beta"),
                ] {
                    if ui.radio(settings.updates.channel == ch, s.t(key)).clicked() {
                        settings.updates.channel = ch.into();
                        changed = true;
                    }
                }
            });
            ui.end_row();
            form::label(ui, &s.t("settings-updates-when-found"));
            ui.horizontal(|ui| {
                for (val, key) in [
                    ("notify", "settings-updates-when-notify"),
                    ("install_on_exit", "settings-updates-when-install"),
                ] {
                    if ui
                        .radio(settings.updates.when_found == val, s.t(key))
                        .clicked()
                    {
                        settings.updates.when_found = val.into();
                        changed = true;
                    }
                }
            });
            ui.end_row();
            changed |= form::checkbox_row_with_description(
                ui,
                &mut settings.updates.enabled,
                &s.t("settings-updates-auto"),
                &s.t("settings-updates-auto-hint"),
            )
            .changed();
        });
        drop(settings);
        form::subsection(ui, theme, &s.t("settings-section-check"));
        form::centred_row(ui, |ui| {
            match &status {
                UpdateStatus::Checking => {
                    ui.spinner();
                    ui.label(s.t("settings-updates-checking"));
                }
                UpdateStatus::UpToDate { checked_at } => {
                    ui.colored_label(
                        theme.success,
                        format!(
                            "{} {}",
                            hs_ui::icons::CHECK,
                            s.t("settings-updates-up-to-date")
                        ),
                    );
                    ui.colored_label(
                        theme.text_muted,
                        s.i18n
                            .t_args("settings-updates-last-checked", &[("when", checked_at)]),
                    );
                }
                UpdateStatus::Error(e) => {
                    ui.colored_label(
                        theme.error,
                        s.i18n.t_args("settings-updates-error", &[("error", e)]),
                    );
                }
                _ => match &last {
                    Some(w) => {
                        ui.colored_label(
                            theme.text_muted,
                            s.i18n
                                .t_args("settings-updates-last-checked", &[("when", w)]),
                        );
                    }
                    None => {
                        ui.colored_label(theme.text_muted, s.t("settings-updates-never-checked"));
                    }
                },
            }
            let busy = matches!(
                status,
                UpdateStatus::Checking | UpdateStatus::Downloading { .. }
            );
            if !busy
                && form::button(
                    ui,
                    theme,
                    hs_ui::icons::ph::ARROWS_CLOCKWISE,
                    &s.t("settings-updates-check-now"),
                )
                .clicked()
            {
                effects.push(SettingsEffect::CheckUpdates);
            }
        });
        match &status {
            UpdateStatus::Available {
                candidate, asset, ..
            } => {
                let from = s.version.version.to_string();
                let to = candidate.version.to_string();
                ui.label(
                    egui::RichText::new(s.i18n.t_args(
                        "settings-updates-available",
                        &[("from", &from), ("to", &to)],
                    ))
                    .strong()
                    .color(theme.accent),
                );
                egui::CollapsingHeader::new(s.t("settings-updates-notes"))
                    .default_open(true)
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .max_height(220.0)
                            .show(ui, |ui| {
                                ui.add(egui::Label::new(candidate.notes.as_str()).wrap());
                            });
                    });
                form::centred_row(ui, |ui| {
                    let size = format!("{:.1} MB", asset.size as f64 / 1_048_576.0);
                    if form::primary_button(
                        ui,
                        theme,
                        &format!(
                            "{} {}",
                            hs_ui::icons::ph::DOWNLOAD_SIMPLE,
                            s.i18n
                                .t_args("settings-updates-download", &[("size", &size)])
                        ),
                    )
                    .clicked()
                    {
                        effects.push(SettingsEffect::DownloadUpdate);
                    }
                    ui.hyperlink_to(s.t("settings-updates-view"), &candidate.html_url);
                    if form::button(
                        ui,
                        theme,
                        hs_ui::icons::ph::SKIP_FORWARD,
                        &s.t("settings-updates-skip"),
                    )
                    .clicked()
                    {
                        effects.push(SettingsEffect::SkipUpdate(candidate.tag.clone()));
                    }
                });
                if asset.name.ends_with(".zip") {
                    form::hint(ui, theme, &s.t("settings-updates-zip-hint"));
                }
            }
            UpdateStatus::Downloading { version } => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(
                        s.i18n
                            .t_args("settings-updates-downloading", &[("version", version)]),
                    );
                });
                let jobs = s.jobs.snapshot();
                if let Some(j) = jobs.iter().rev().find(|j| j.tool == "updater") {
                    if let hs_core::jobs::Progress::Bytes { done, total } = &j.progress {
                        let f = total.map(|t| *done as f32 / t.max(1) as f32).unwrap_or(0.0);
                        ui.add(
                            egui::ProgressBar::new(f)
                                .desired_width(320.0)
                                .text(format!("{:.1} MB", *done as f64 / 1_048_576.0)),
                        );
                    }
                    if let Some(m) = &j.message {
                        ui.colored_label(theme.text_muted, m);
                    }
                }
            }
            UpdateStatus::Ready { version, .. } => {
                ui.colored_label(
                    theme.success,
                    format!(
                        "{} {}",
                        hs_ui::icons::CHECK,
                        s.i18n
                            .t_args("settings-updates-ready", &[("version", version)])
                    ),
                );
                if form::primary_button(
                    ui,
                    theme,
                    &format!(
                        "{} {}",
                        hs_ui::icons::ph::ROCKET_LAUNCH,
                        s.t("settings-updates-install")
                    ),
                )
                .clicked()
                {
                    effects.push(SettingsEffect::InstallUpdate);
                }
            }
            UpdateStatus::ManualOnly {
                version,
                reason,
                html_url,
            } => {
                ui.colored_label(
                    theme.warning,
                    s.i18n.t_args(
                        "settings-updates-manual",
                        &[("version", version), ("reason", reason)],
                    ),
                );
                ui.hyperlink_to(s.t("settings-updates-view"), html_url);
            }
            _ => {}
        }
    });

    if let Some((_, prev)) = s.updater.previous_exe() {
        form::section(ui, theme, &s.t("settings-updates-previous"), |ui| {
            form::centred_row(ui, |ui| {
                ui.monospace(&prev);
                if form::button(
                    ui,
                    theme,
                    hs_ui::icons::ph::ARROW_COUNTER_CLOCKWISE,
                    &s.i18n
                        .t_args("settings-updates-revert", &[("version", &prev)]),
                )
                .clicked()
                {
                    effects.push(SettingsEffect::RevertUpdate);
                }
            });
        });
    }
    if changed {
        effects.push(SettingsEffect::SettingsChanged);
    }
}

fn appearance(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    state: &mut SettingsState,
    effects: &mut Vec<SettingsEffect>,
) {
    let mut settings = s.settings.write();
    let mut changed = false;
    let mut theme_changed = false;
    form::page_title(
        ui,
        theme,
        &s.t("settings-appearance"),
        Some(&s.t("settings-appearance-sub")),
    );

    form::section(ui, theme, &s.t("settings-section-colors"), |ui| {
        form::field_grid(ui, "appearance-colors", |ui| {
            form::label(ui, &s.t("settings-theme-mode"));
            ui.horizontal(|ui| {
                let mode = settings.appearance.mode.clone();
                let legacy_dark = Theme::by_name(&settings.appearance.theme).dark;
                for (id, key) in [
                    ("system", "settings-theme-system"),
                    ("dark", "settings-theme-dark"),
                    ("light", "settings-theme-light"),
                ] {
                    // An empty mode (older settings) reads as the darkness of the scheme.
                    let selected = mode == id
                        || (mode.is_empty() && id == "dark" && legacy_dark)
                        || (mode.is_empty() && id == "light" && !legacy_dark);
                    if hs_ui::form::selectable_label(ui, selected, s.t(key)).clicked() && !selected
                    {
                        if mode.is_empty() && !legacy_dark {
                            // Keep the light scheme the user had before modes existed.
                            settings.appearance.light_theme = settings.appearance.theme.clone();
                            settings.appearance.theme = "dark".into();
                        }
                        settings.appearance.mode = id.to_string();
                        theme_changed = true;
                    }
                }
            });
            ui.end_row();
            form::row_hint(ui, theme, &s.t("settings-theme-mode-hint"));
            for (dark_slot, label_key, salt) in [
                (true, "settings-dark-scheme", "dark-scheme"),
                (false, "settings-light-scheme", "light-scheme"),
            ] {
                form::label(ui, &s.t(label_key));
                let slot = if dark_slot {
                    &mut settings.appearance.theme
                } else {
                    &mut settings.appearance.light_theme
                };
                let current = Theme::by_name(slot).name;
                egui::ComboBox::from_id_salt(salt)
                    .width(form::FIELD_MIN_WIDTH)
                    .selected_text(current)
                    .show_ui(ui, |ui| {
                        for (id, name, dark) in Theme::schemes() {
                            if *dark != dark_slot {
                                continue;
                            }
                            if hs_ui::form::selectable_label(ui, slot == id, *name).clicked() {
                                *slot = (*id).to_string();
                                theme_changed = true;
                            }
                        }
                    });
                ui.end_row();
            }
        });
        // Every scheme as a clickable row of its own swatches. Clicking a
        // dark scheme selects it for dark mode (and switches to dark mode
        // unless the OS is in charge); a light one likewise for light mode.
        form::subsection(ui, theme, &s.t("settings-color-palette"));
        let active_id = hs_ui::theme::scheme_id(&settings.appearance).to_string();
        for (id, name, dark) in Theme::schemes() {
            let scheme = Theme::by_name(id);
            let selected = active_id == *id;
            let in_slot = if *dark {
                settings.appearance.theme == *id
            } else {
                settings.appearance.light_theme == *id
            };
            let (rect, resp) = ui.allocate_exact_size(
                egui::vec2(ui.available_width().min(520.0), 30.0),
                egui::Sense::click(),
            );
            let fill = if selected {
                theme.accent.linear_multiply(0.30)
            } else if in_slot {
                theme.accent.linear_multiply(0.12)
            } else if resp.hovered() {
                theme.surface_hover
            } else {
                egui::Color32::TRANSPARENT
            };
            if fill != egui::Color32::TRANSPARENT {
                ui.painter()
                    .rect_filled(rect, egui::CornerRadius::same(6), fill);
            }
            let mut x = rect.left() + 8.0;
            for c in [
                scheme.window_bg,
                scheme.surface,
                scheme.accent,
                scheme.warning,
            ] {
                let sw = egui::Rect::from_min_size(
                    egui::pos2(x, rect.center().y - 7.0),
                    egui::vec2(16.0, 14.0),
                );
                ui.painter().rect_filled(sw, egui::CornerRadius::same(3), c);
                ui.painter().rect_stroke(
                    sw,
                    egui::CornerRadius::same(3),
                    egui::Stroke::new(1.0, theme.border),
                    egui::StrokeKind::Inside,
                );
                x += 20.0;
            }
            ui.painter().text(
                egui::pos2(x + 8.0, rect.center().y),
                egui::Align2::LEFT_CENTER,
                format!(
                    "{}  {name}",
                    if *dark {
                        hs_ui::icons::ph::MOON
                    } else {
                        hs_ui::icons::ph::SUN
                    }
                ),
                egui::FontId::proportional(13.5),
                if selected { theme.accent } else { theme.text },
            );
            resp.widget_info(|| {
                egui::WidgetInfo::selected(egui::WidgetType::Button, true, selected, *name)
            });
            if resp
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
                && !selected
            {
                if *dark {
                    settings.appearance.theme = (*id).to_string();
                    if settings.appearance.mode != "system" {
                        settings.appearance.mode = "dark".into();
                    }
                } else {
                    settings.appearance.light_theme = (*id).to_string();
                    if settings.appearance.mode != "system" {
                        settings.appearance.mode = "light".into();
                    }
                }
                theme_changed = true;
            }
        }
        form::hint(ui, theme, &s.t("settings-color-scheme-hint"));
    });

    form::section(ui, theme, &s.t("settings-section-interface-font"), |ui| {
        form::field_grid(ui, "appearance-font", |ui| {
            form::label(ui, &s.t("settings-ui-font"));
            if font_combo(
                ui,
                s,
                "ui-font",
                &mut settings.appearance.ui_font,
                false,
                &s.t("settings-ui-font-default"),
            ) {
                effects.push(SettingsEffect::FontsChanged);
            }
            ui.end_row();
            // The Scratchpad's note has a font of its own: the built-in
            // fonts only (owner, 2026-11-30).
            form::label(ui, &s.t("settings-scratchpad-font"));
            let current = if hs_ui::fonts::SCRATCHPAD_FONTS
                .contains(&settings.scratchpad.font_family.as_str())
            {
                settings.scratchpad.font_family.clone()
            } else {
                hs_ui::fonts::DEFAULT_SCRATCHPAD.to_string()
            };
            hs_ui::form::match_field_height(ui);
            egui::ComboBox::from_id_salt("scratchpad-font")
                .selected_text(hs_ui::fonts::label(&current, ""))
                .width(form::FIELD_MIN_WIDTH)
                .show_ui(ui, |ui| {
                    for id in hs_ui::fonts::SCRATCHPAD_FONTS {
                        if hs_ui::form::selectable_label(
                            ui,
                            current == *id,
                            hs_ui::fonts::label(id, ""),
                        )
                        .clicked()
                        {
                            settings.scratchpad.font_family = (*id).to_string();
                            effects.push(SettingsEffect::FontsChanged);
                        }
                    }
                });
            ui.end_row();
            form::row_hint(ui, theme, &s.t("settings-scratchpad-font-hint"));
            // Colour emoji from one of two bundled fonts, or the outlines
            // as before (FEAT-0147).
            form::label(ui, &s.t("settings-emoji"));
            let emoji_label = |style: hs_ui::emoji::Style| match style {
                hs_ui::emoji::Style::NotoColor => s.t("settings-emoji-noto"),
                hs_ui::emoji::Style::Twemoji => s.t("settings-emoji-twemoji"),
                hs_ui::emoji::Style::SingleColour => s.t("settings-emoji-single"),
            };
            let current = hs_ui::emoji::Style::from_id(&settings.appearance.emoji);
            hs_ui::form::match_field_height(ui);
            egui::ComboBox::from_id_salt("emoji-style")
                .selected_text(emoji_label(current))
                .width(form::FIELD_MIN_WIDTH)
                .show_ui(ui, |ui| {
                    for style in hs_ui::emoji::Style::ALL {
                        if hs_ui::form::selectable_label(ui, current == style, emoji_label(style))
                            .clicked()
                        {
                            settings.appearance.emoji = style.id().to_string();
                            effects.push(SettingsEffect::FontsChanged);
                        }
                    }
                });
            ui.end_row();
            form::row_hint(ui, theme, &s.t("settings-emoji-hint"));
            form::label(ui, &s.t("settings-font-size"));
            if ui
                .add(hs_ui::scroll::Wheel(
                    egui::Slider::new(&mut settings.appearance.ui_font_size, 11.0..=22.0)
                        .step_by(0.5)
                        .suffix(" px"),
                ))
                .changed()
            {
                theme_changed = true;
            }
            ui.end_row();
            form::row_hint(ui, theme, &s.t("settings-font-size-hint"));
            form::label(ui, &s.t("settings-ui-zoom"));
            if ui
                .add(hs_ui::scroll::Wheel(
                    egui::Slider::new(&mut settings.appearance.ui_zoom, 0.75..=2.0).step_by(0.05),
                ))
                .changed()
            {
                theme_changed = true;
            }
            ui.end_row();
            form::row_hint(ui, theme, &s.t("settings-ui-zoom-hint"));
            // Comfortable or Compact rows in every table, list and tree
            // (FEAT-0260).
            form::label(ui, &s.t("settings-row-density"));
            let density_label = |d: hs_ui::density::Density| match d {
                hs_ui::density::Density::Comfortable => s.t("settings-row-density-comfortable"),
                hs_ui::density::Density::Compact => s.t("settings-row-density-compact"),
            };
            let current = hs_ui::density::Density::from_id(&settings.appearance.density);
            hs_ui::form::match_field_height(ui);
            egui::ComboBox::from_id_salt("row-density")
                .selected_text(density_label(current))
                .width(form::FIELD_MIN_WIDTH)
                .show_ui(ui, |ui| {
                    for d in hs_ui::density::Density::ALL {
                        if hs_ui::form::selectable_label(ui, current == d, density_label(d))
                            .clicked()
                        {
                            settings.appearance.density = d.id().to_string();
                            theme_changed = true;
                        }
                    }
                });
            ui.end_row();
            form::row_hint(ui, theme, &s.t("settings-row-density-hint"));
        });
    });

    form::section(ui, theme, &s.t("settings-section-sidebar"), |ui| {
        form::field_grid(ui, "appearance-sidebar", |ui| {
            changed |= form::checkbox_row_with_description(
                ui,
                &mut settings.appearance.rail_coloured,
                &s.t("settings-rail-coloured"),
                &s.t("settings-rail-coloured-hint"),
            )
            .changed();
            // Only meaningful with the colours on, so it says so rather than
            // sitting there doing nothing; a sub-setting, so it is indented.
            let coloured = settings.appearance.rail_coloured;
            changed |= form::control_row(ui, |ui| {
                sub_block(ui, |ui| {
                    ui.add_enabled_ui(coloured, |ui| {
                        form::checkbox_with_description(
                            ui,
                            &mut settings.appearance.rail_icon_outline,
                            &s.t("settings-rail-icon-outline"),
                            &s.t("settings-rail-icon-outline-hint"),
                        )
                    })
                    .inner
                })
            })
            .tip_disabled(s.t("settings-rail-icon-outline-needs-colour"))
            .changed();
        });
    });

    form::section(ui, theme, &s.t("settings-section-tabs"), |ui| {
        form::field_grid(ui, "appearance-tabs", |ui| {
            form::label(ui, &s.t("settings-min-tab-width"));
            changed |= ui
                .add(hs_ui::scroll::Wheel(
                    egui::Slider::new(&mut settings.appearance.min_tab_width, 60.0..=240.0)
                        .suffix(" px"),
                ))
                .changed();
            ui.end_row();
            form::label(ui, &s.t("settings-min-file-tab-width"));
            changed |= ui
                .add(hs_ui::scroll::Wheel(
                    egui::Slider::new(&mut settings.appearance.min_file_tab_width, 80.0..=320.0)
                        .suffix(" px"),
                ))
                .changed();
            ui.end_row();
            form::row_hint(ui, theme, &s.t("settings-min-file-tab-width-hint"));
            form::label(ui, &s.t("settings-tab-height"));
            changed |= ui
                .add(hs_ui::scroll::Wheel(
                    egui::Slider::new(
                        &mut settings.appearance.tab_height,
                        hs_core::settings::TAB_HEIGHT_RANGE,
                    )
                    .suffix(" px"),
                ))
                .changed();
            ui.end_row();
            form::label(ui, &s.t("settings-sub-tab-height"));
            changed |= ui
                .add(hs_ui::scroll::Wheel(
                    egui::Slider::new(
                        &mut settings.appearance.sub_tab_height,
                        hs_core::settings::SUB_TAB_HEIGHT_RANGE,
                    )
                    .suffix(" px"),
                ))
                .changed();
            ui.end_row();
            form::row_hint(ui, theme, &s.t("settings-sub-tab-height-hint"));
            form::label(ui, &s.t("settings-tab-gap"));
            changed |= ui
                .add(hs_ui::scroll::Wheel(
                    egui::Slider::new(&mut settings.appearance.tab_gap, 0.0..=24.0).suffix(" px"),
                ))
                .changed();
            ui.end_row();
        });
    });

    // The Scratchpad's own card: the pin mark it draws in the sidebar
    // and on a pinned note's tab (owner's request, CR-0041).
    form::section(ui, theme, &s.t("settings-section-scratchpad"), |ui| {
        form::field_grid(ui, "appearance-scratchpad", |ui| {
            form::label(ui, &s.t("settings-pin-colour"));
            form::field_row(ui, |ui| {
                ui.horizontal(|ui| {
                    for (id, hex) in hs_core::settings::PIN_COLOURS {
                        let on = settings.appearance.pin_colour == *id;
                        let fill = hs_ui::theme::parse_hex(hex).unwrap_or(theme.error);
                        let size = egui::vec2(26.0, form::field_height(ui));
                        let stroke = if on {
                            egui::Stroke::new(2.0, theme.text)
                        } else {
                            egui::Stroke::new(1.0, theme.border)
                        };
                        if ui
                            .add(
                                egui::Button::new("")
                                    .fill(fill)
                                    .stroke(stroke)
                                    .min_size(size),
                            )
                            .tip(s.t(&format!("pin-colour-{id}")))
                            .clicked()
                        {
                            settings.appearance.pin_colour = (*id).to_string();
                            // The pin lives in the palette the shell
                            // caches, so this is a theme change: the
                            // sidebar builds its theme every frame and
                            // followed at once while the tab strip,
                            // which reads the cached one, did not
                            // (owner's report, CR-0041).
                            theme_changed = true;
                        }
                    }
                });
            });
            ui.end_row();
            form::row_hint(ui, theme, &s.t("settings-pin-colour-hint"));
        });
    });

    form::section(ui, theme, &s.t("settings-section-rail"), |ui| {
        form::field_grid(ui, "rail-labels", |ui| {
            changed |= form::checkbox_row_with_description(
                ui,
                &mut settings.appearance.rail_labels,
                &s.t("settings-rail-labels"),
                &s.t("settings-rail-labels-hint"),
            )
            .changed();
            // The same choice for Home's toolbar, which is the rail's set of
            // icons laid across the page (CR-0038).
            changed |= form::checkbox_row_with_description(
                ui,
                &mut settings.appearance.home_toolbar_labels,
                &s.t("settings-home-toolbar-labels"),
                &s.t("settings-home-toolbar-labels-hint"),
            )
            .changed();
        });
        // Which workspace's rail is being edited: the open one unless the
        // picker says otherwise. Order and visibility are per workspace
        // (owner's requirement, 2026-10-23); labels above stay global.
        let registry = hs_core::workspace::Registry::load_kept(&s.paths);
        let open_name = s.workspace.read().meta.name.clone();
        let selected = state
            .rail_ws
            .clone()
            .filter(|n| registry.workspaces.iter().any(|w| &w.name == n))
            .unwrap_or_else(|| open_name.clone());
        form::field_grid(ui, "rail-ws-pick", |ui| {
            form::label(ui, &s.t("settings-rail-workspace"));
            let grown = hs_ui::form::growing_combo(ui, egui::Id::new("rail-ws"))
                .width(form::FIELD_MIN_WIDTH);
            form::mark_combo(
                ui,
                grown,
                ws_dropdown_mark(s, &registry, &selected),
                selected.clone(),
                |ui| {
                    for w in &registry.workspaces {
                        if form::mark_selectable(
                            ui,
                            selected == w.name,
                            ws_dropdown_mark(s, &registry, &w.name),
                            &w.name,
                        )
                        .clicked()
                        {
                            state.rail_ws = Some(w.name.clone());
                        }
                    }
                },
            );
            ui.end_row();
            form::row_hint(ui, theme, &s.t("settings-rail-workspace-hint"));
        });
        let is_open = selected == open_name;
        // A workspace that is not open is edited through its folder.
        let mut other = if is_open {
            None
        } else {
            registry.peek(&s.paths, &selected).ok()
        };
        let mut prefs = if is_open {
            s.workspace.read().meta.rail_prefs(&settings.appearance)
        } else {
            other
                .as_ref()
                .map(|w| w.meta.rail_prefs(&settings.appearance))
                .unwrap_or_default()
        };
        form::subsection(ui, theme, &s.t("settings-rail-order"));
        // The movable tools in their current rail order; Home and Settings
        // are fixed at the ends and not listed.
        let ids: Vec<&str> = state.rail_tools.iter().map(|(id, _)| id.as_str()).collect();
        let mut order: Vec<String> = crate::app::rail_order(&ids, &prefs.order)
            .into_iter()
            .map(str::to_string)
            .collect();
        let mut moved = None;
        let mut toggled: Option<(String, bool)> = None;
        // A grid, so the move buttons, the Show column and the names line
        // up, with the header over the checkbox column saying what it is;
        // standard-size move buttons, rows a row gap apart (CR-0080).
        egui::Grid::new("rail-order")
            .num_columns(4)
            .spacing([form::BUTTON_GAP, form::ROW_GAP])
            .show(ui, |ui| {
                form::match_field_height(ui);
                ui.label("");
                ui.label("");
                ui.label(
                    egui::RichText::new(s.t("settings-rail-show"))
                        .size(12.0)
                        .color(theme.text_muted),
                );
                ui.label(
                    egui::RichText::new(s.t("settings-rail-tool"))
                        .size(12.0)
                        .color(theme.text_muted),
                );
                ui.end_row();
                for (i, id) in order.iter().enumerate() {
                    let title = state
                        .rail_tools
                        .iter()
                        .find(|(t, _)| t == id)
                        .map(|(_, n)| n.clone())
                        .unwrap_or_else(|| id.clone());
                    let mut shown = !prefs.hidden.iter().any(|h| h == id);
                    ui.add_enabled_ui(i > 0, |ui| {
                        if form::button(ui, theme, hs_ui::icons::ph::ARROW_UP, "")
                            .tip(s.t("settings-rail-move-up"))
                            .clicked()
                        {
                            moved = Some((i, i - 1));
                        }
                    });
                    ui.add_enabled_ui(i + 1 < order.len(), |ui| {
                        if form::button(ui, theme, hs_ui::icons::ph::ARROW_DOWN, "")
                            .tip(s.t("settings-rail-move-down"))
                            .clicked()
                        {
                            moved = Some((i, i + 1));
                        }
                    });
                    if ui
                        .checkbox(&mut shown, "")
                        .tip(s.t("settings-rail-show-tip"))
                        .changed()
                    {
                        toggled = Some((id.clone(), shown));
                    }
                    ui.label(title);
                    ui.end_row();
                }
            });
        let mut dirty = false;
        if let Some((from, to)) = moved {
            let t = order.remove(from);
            order.insert(to, t);
            prefs.order = order;
            dirty = true;
        }
        if let Some((id, shown)) = toggled {
            if shown {
                prefs.hidden.retain(|h| *h != id);
            } else if !prefs.hidden.contains(&id) {
                prefs.hidden.push(id);
            }
            dirty = true;
        }
        if dirty {
            let saved = if is_open {
                let mut ws = s.workspace.write();
                *ws.meta.rail_prefs_mut(&settings.appearance) = prefs;
                ws.save_meta()
            } else if let Some(w) = other.as_mut() {
                *w.meta.rail_prefs_mut(&settings.appearance) = prefs;
                w.save_meta()
            } else {
                Ok(())
            };
            if let Err(e) = saved {
                effects.push(SettingsEffect::Toast(
                    hs_core::tool::ToastLevel::Error,
                    e.to_string(),
                ));
            }
        }
        form::hint(ui, theme, &s.t("settings-rail-order-hint"));
    });

    // Material item icons, per activity (FEAT-0084). Only the activities
    // whose work panes list files or items of their own appear here; the
    // rest have nothing to draw them for.
    form::section(ui, theme, &s.t("settings-section-material-icons"), |ui| {
        form::hint(ui, theme, &s.t("settings-material-icons-hint"));
        form::field_grid(ui, "material-icons", |ui| {
            for tool in hs_core::settings::MATERIAL_ICON_TOOLS {
                let mut on = settings.appearance.material_icons(tool);
                let label = s.t(&format!("tool-{tool}"));
                if form::checkbox_row(ui, &mut on, &label).changed() {
                    settings.appearance.set_material_icons(tool, on);
                    changed = true;
                }
            }
        });
    });

    if theme_changed {
        effects.push(SettingsEffect::ThemeChanged);
    }
    if changed || theme_changed {
        effects.push(SettingsEffect::SettingsChanged);
    }
}

fn shortcuts(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    state: &mut SettingsState,
    effects: &mut Vec<SettingsEffect>,
) {
    form::page_title(
        ui,
        theme,
        &s.t("settings-shortcuts"),
        Some(&s.t("settings-shortcuts-sub")),
    );
    form::section(ui, theme, &s.t("settings-section-bindings"), |ui| {
        hs_ui::form::centred_row(ui, |ui| {
            ui.label(hs_ui::icons::SEARCH);
            form::text_field_width(
                ui,
                &mut state.shortcut_filter,
                &s.t("settings-shortcut-filter"),
                form::FIELD_MIN_WIDTH,
            );
            if form::button(
                ui,
                theme,
                hs_ui::icons::ph::ARROW_COUNTER_CLOCKWISE,
                &s.t("settings-shortcut-reset"),
            )
            .clicked()
            {
                let _ = std::fs::remove_file(s.paths.shortcuts_file());
                *s.shortcuts.write() = hs_core::shortcuts::Keymap::load(&s.paths.shortcuts_file());
                state.shortcut_edit.clear();
            }
        });
        let conflicts = s.shortcuts.read().conflicts();
        if !conflicts.is_empty() {
            form::note(
                ui,
                theme,
                hs_ui::icons::WARNING,
                &format!(
                    "{}: {}",
                    s.t("settings-shortcut-conflicts"),
                    conflicts
                        .iter()
                        .map(|(c, a)| format!("{} → {}", c.display(), a.join(", ")))
                        .collect::<Vec<_>>()
                        .join("; ")
                ),
            );
        }
        let bindings: Vec<(String, String)> = s
            .shortcuts
            .read()
            .all()
            .map(|(a, c)| (a.clone(), c.display()))
            .collect();
        egui::Grid::new("shortcuts")
            .num_columns(2)
            .striped(true)
            .spacing([18.0, form::ROW_GAP])
            .min_col_width(220.0)
            .show(ui, |ui| {
                ui.label(egui::RichText::new(s.t("settings-shortcut-action")).strong());
                ui.label(egui::RichText::new(s.t("settings-shortcut-binding")).strong());
                ui.end_row();
                let f = state.shortcut_filter.to_lowercase();
                for (action, display) in bindings {
                    if !f.is_empty()
                        && !action.to_lowercase().contains(&f)
                        && !display.to_lowercase().contains(&f)
                    {
                        continue;
                    }
                    ui.monospace(&action);
                    let draft = state
                        .shortcut_edit
                        .entry(action.clone())
                        .or_insert_with(|| display.clone());
                    let r = form::text_field_width(ui, draft, "", 200.0);
                    let apply = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if apply && *draft != display {
                        let ok = s.shortcuts.write().set(&action, draft);
                        if ok {
                            let _ = s.shortcuts.read().save(&s.paths.shortcuts_file());
                            effects.push(SettingsEffect::Toast(
                                hs_core::tool::ToastLevel::Success,
                                format!("{action} = {draft}"),
                            ));
                        } else {
                            effects.push(SettingsEffect::Toast(
                                hs_core::tool::ToastLevel::Error,
                                s.i18n
                                    .t_args("settings-shortcut-invalid", &[("value", draft)]),
                            ));
                            *draft = display.clone();
                        }
                    }
                    ui.end_row();
                }
            });
        form::hint(ui, theme, &s.t("settings-shortcut-hint"));
    });
}

fn environments(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    state: &mut SettingsState,
    effects: &mut Vec<SettingsEffect>,
) {
    form::page_title(
        ui,
        theme,
        &s.t("settings-environments"),
        Some(&s.t("settings-environments-sub")),
    );
    let mut open_copy = false;
    ui.horizontal_top(|ui| {
        // Left: the list.
        ui.vertical(|ui| {
            let mut list_width = 320.0_f32;
            let env_names: Vec<String> = s
                .environments
                .read()
                .all()
                .iter()
                .map(|env| env.name.clone())
                .collect();
            let font_id = egui::TextStyle::Body.resolve(ui.style());
            let painter = ui.painter();
            for name in &env_names {
                let text_width = painter
                    .layout_no_wrap(name.clone(), font_id.clone(), theme.text)
                    .size()
                    .x;
                list_width = list_width.max(text_width + 56.0);
            }
            list_width = list_width.min((ui.available_width() - 300.0).max(200.0));
            ui.set_min_width(320.0);
            ui.set_width(list_width);
            form::section(ui, theme, &s.t("settings-environments"), |ui| {
                if form::primary_button(
                    ui,
                    theme,
                    &format!("{} {}", hs_ui::icons::TAB_NEW, s.t("env-new")),
                )
                .clicked()
                {
                    let e = Environment {
                        name: "new".into(),
                        ..Default::default()
                    };
                    state.env_selected = Some(e.id.clone());
                    state.env_draft = Some((e, Vec::new()));
                    state.var_source = None;
                }
                type EnvRow = (
                    String,
                    String,
                    Option<String>,
                    (&'static str, egui::Color32),
                );
                let envs: Vec<EnvRow> = s
                    .environments
                    .read()
                    .all()
                    .iter()
                    .map(|e| {
                        (
                            e.id.clone(),
                            e.name.clone(),
                            e.colour.clone(),
                            hs_ui::envmark::env_mark(e, theme),
                        )
                    })
                    .collect();
                if envs.is_empty() {
                    form::hint(ui, theme, &s.t("env-none-yet"));
                }
                for (id, name, colour, (glyph, mark_col)) in envs {
                    let col = theme.env_colour(&name, colour.as_deref());
                    // The tier's mark, the red shield when protected (FEAT-0106).
                    let icon = hs_ui::icons::ConnIcon {
                        glyph,
                        image: None,
                        tint: hs_ui::icons::ConnTint::Brand(mark_col),
                    };
                    let selected = state.env_selected.as_deref() == Some(&id);
                    let r = form::conn_list_row(ui, theme, selected, icon, &name, None);
                    // Colour dot at the right edge.
                    let dot = egui::pos2(r.rect.right() - 14.0, r.rect.center().y);
                    ui.painter().circle_filled(dot, 5.0, col);
                    if r.clicked() {
                        state.env_selected = Some(id.clone());
                        state.var_source = None;
                        if let Some(e) = s.environments.read().by_id(&id) {
                            let mut vars: Vec<KvRow> = e
                                .variables
                                .iter()
                                .map(|(k, v)| KvRow {
                                    enabled: true,
                                    key: k.clone(),
                                    value: v.clone(),
                                    secret: SecretRef::parse(v).is_some(),
                                })
                                .collect();
                            vars.sort_by(|a, b| a.key.cmp(&b.key));
                            state.env_draft = Some((e.clone(), vars));
                        }
                    }
                }
            });
            // The variables an API collection carries: the same card
            // shape, listing this workspace's collections. Edited here
            // as well as in the API client's own Manage page, because
            // this is where someone looking for "where is {{host}} set"
            // comes first (owner's requirement, 2026-10-29).
            ui.add_space(8.0);
            form::section(ui, theme, &s.t("settings-collection-vars"), |ui| {
                let dir = s.workspace.read().root().join("api").join("collections");
                // Kept for a second: this list is drawn on every frame.
                let mut cols: Vec<(String, String, usize)> =
                    tool_api::model::Collection::load_all_kept(&dir)
                        .iter()
                        .map(|c| (c.id.clone(), c.name.clone(), c.variables.len()))
                        .collect();
                cols.sort_by(|a, b| a.1.cmp(&b.1));
                if cols.is_empty() {
                    form::hint(ui, theme, &s.t("settings-collection-vars-none"));
                }
                for (id, name, n) in cols {
                    let selected =
                        matches!(&state.var_source, Some(VarSource::Collection(c, _)) if *c == id);
                    let sub = s
                        .i18n
                        .t_args("settings-vars-count", &[("n", &n.to_string())]);
                    if form::list_row(
                        ui,
                        theme,
                        selected,
                        hs_ui::icons::ph::FOLDER,
                        &name,
                        Some(&sub),
                    )
                    .clicked()
                    {
                        let vars = tool_api::model::Collection::load_all(&dir)
                            .into_iter()
                            .find(|c| c.id == id)
                            .map(|c| kv_to_rows(&c.variables))
                            .unwrap_or_default();
                        state.var_source = Some(VarSource::Collection(id.clone(), name.clone()));
                        state.var_draft = vars;
                        state.env_selected = None;
                        state.env_draft = None;
                    }
                }
            });
            // The application-wide set: one row, because there is one
            // set - it reads the same in every workspace, under every
            // environment, from every tool.
            ui.add_space(8.0);
            form::section(ui, theme, &s.t("settings-global-vars"), |ui| {
                form::hint(ui, theme, &s.t("settings-global-vars-hint"));
                let g = hs_core::globals::Globals::load(&s.paths.globals_file());
                let selected = matches!(state.var_source, Some(VarSource::Globals));
                let sub = s
                    .i18n
                    .t_args("settings-vars-count", &[("n", &g.values.len().to_string())]);
                if form::list_row(
                    ui,
                    theme,
                    selected,
                    hs_ui::icons::ph::GLOBE,
                    &s.t("settings-global-vars-row"),
                    Some(&sub),
                )
                .clicked()
                {
                    state.var_source = Some(VarSource::Globals);
                    state.var_draft = kv_to_rows(&g.values);
                    state.env_selected = None;
                    state.env_draft = None;
                }
            });
        });
        ui.add_space(12.0);
        // Right: the form.
        ui.vertical(|ui| {
            if let Some(source) = state.var_source.clone() {
                variable_set_detail(ui, theme, s, state, effects, source);
                return;
            }
            let Some((draft, vars)) = &mut state.env_draft else {
                form::note(ui, theme, hs_ui::icons::INFO, &s.t("env-select-hint"));
                return;
            };
            form::section(ui, theme, &s.t("env-section-details"), |ui| {
                form::field_grid(ui, "env-form", |ui| {
                    form::label(ui, &s.t("env-name"));
                    form::text_field(ui, &mut draft.name, &s.t("env-name"));
                    ui.end_row();
                    form::label(ui, &s.t("env-colour"));
                    let mut col = draft
                        .colour
                        .as_deref()
                        .and_then(hs_ui::theme::parse_hex)
                        .unwrap_or(theme.env_colour(&draft.name, None));
                    if ui.color_edit_button_srgba(&mut col).changed() {
                        draft.colour = Some(hs_ui::theme::to_hex(col));
                    }
                    ui.end_row();
                    // The tier: Automatic (matched from the name) or one
                    // set by hand; Production and Production Support turn
                    // Protected on when chosen (FEAT-0106).
                    form::label(ui, &s.t("env-tier"));
                    let matched = hs_core::environments::matched_tier(&draft.name);
                    let tier_mark = |tier: Option<hs_core::environments::Tier>| {
                        let (glyph, colour) = hs_ui::envmark::mark(false, tier, theme);
                        form::Mark::glyph(glyph, Some(colour))
                    };
                    let auto_label = s.i18n.t_args(
                        "env-tier-automatic",
                        &[(
                            "tier",
                            &matched
                                .map(|t| s.t(t.i18n_key()))
                                .unwrap_or_else(|| s.t("env-tier-none")),
                        )],
                    );
                    let mut tier = draft.tier;
                    let tier_text = match tier {
                        Some(t) => s.t(t.i18n_key()),
                        None => auto_label.clone(),
                    };
                    form::mark_combo(
                        ui,
                        egui::ComboBox::from_id_salt("env-tier").width(form::FIELD_MIN_WIDTH),
                        tier_mark(tier.or(matched)),
                        tier_text,
                        |ui| {
                            form::mark_selectable_value(
                                ui,
                                &mut tier,
                                None,
                                tier_mark(matched),
                                auto_label.clone(),
                            );
                            for t in hs_core::environments::Tier::ALL {
                                form::mark_selectable_value(
                                    ui,
                                    &mut tier,
                                    Some(t),
                                    tier_mark(Some(t)),
                                    s.t(t.i18n_key()),
                                );
                            }
                        },
                    );
                    draft.set_tier(tier);
                    ui.end_row();
                    form::label(ui, &s.t("env-parent"));
                    let parents: Vec<(String, String, form::Mark)> = s
                        .environments
                        .read()
                        .all()
                        .iter()
                        .filter(|e| e.id != draft.id)
                        .map(|e| {
                            (
                                e.id.clone(),
                                e.name.clone(),
                                crate::app::env_dropdown_mark(theme, Some(e)),
                            )
                        })
                        .collect();
                    let current = draft
                        .parent
                        .clone()
                        .and_then(|p| parents.iter().find(|(id, ..)| *id == p));
                    let current_mark = current
                        .map(|(_, _, m)| m.clone())
                        .unwrap_or_else(|| crate::app::env_dropdown_mark(theme, None));
                    let current = current
                        .map(|(_, n, _)| n.clone())
                        .unwrap_or_else(|| "—".into());
                    let grown = hs_ui::form::growing_combo(ui, egui::Id::new("env-parent"))
                        .width(form::FIELD_MIN_WIDTH);
                    form::mark_combo(ui, grown, current_mark, current, |ui| {
                        if form::mark_selectable(
                            ui,
                            draft.parent.is_none(),
                            crate::app::env_dropdown_mark(theme, None),
                            "—",
                        )
                        .clicked()
                        {
                            draft.parent = None;
                        }
                        for (id, name, mark) in &parents {
                            if form::mark_selectable(
                                ui,
                                draft.parent.as_deref() == Some(id.as_str()),
                                mark.clone(),
                                name,
                            )
                            .clicked()
                            {
                                draft.parent = Some(id.clone());
                            }
                        }
                    });
                    ui.end_row();
                    form::label(ui, "");
                    ui.checkbox(&mut draft.protected, s.t("env-protected-flag"))
                        .tip(s.t("env-protected-hint"));
                    ui.end_row();
                });
            });
            form::section(ui, theme, &s.t("env-variables"), |ui| {
                form::centred_row_wrapped(ui, |ui| {
                    if form::button(
                        ui,
                        theme,
                        hs_ui::icons::ph::DOWNLOAD_SIMPLE,
                        &s.t("env-import"),
                    )
                    .clicked()
                    {
                        effects.push(SettingsEffect::ImportEnvironment);
                    }
                    let export = form::button(
                        ui,
                        theme,
                        hs_ui::icons::ph::UPLOAD_SIMPLE,
                        &s.t("env-export"),
                    );
                    egui::Popup::menu(&export).show(|ui| {
                        ui.set_min_width(160.0);
                        for format in tool_api::env_export::Format::ALL {
                            if ui
                                .button(format!(
                                    "{} {}",
                                    hs_ui::icons::ph::FILE_CODE,
                                    format.label()
                                ))
                                .clicked()
                            {
                                effects.push(SettingsEffect::ExportEnvironment(format));
                                ui.close();
                            }
                        }
                    });
                    export.tip(s.t("env-export-hint"));
                    if form::button(ui, theme, hs_ui::icons::COPY, &s.t("env-copy-from")).clicked()
                    {
                        open_copy = true;
                    }
                });
                KvEditor {
                    theme,
                    key_hint: &s.t("env-var-name"),
                    value_hint: &s.t("env-var-value"),
                    add_label: &s.t("env-add-variable"),
                    allow_secret: true,
                }
                .show(ui, vars);
                form::hint(ui, theme, &s.t("env-variables-hint"));
            });
            ui.horizontal(|ui| {
                if form::primary_button(
                    ui,
                    theme,
                    &format!("{} {}", hs_ui::icons::ph::FLOPPY_DISK, s.t("save")),
                )
                .clicked()
                {
                    let mut env = draft.clone();
                    env.variables.clear();
                    // A new environment of a production tier starts
                    // protected; show it on the form too (FEAT-0106).
                    if s.environments.read().by_id(&env.id).is_none() {
                        env.apply_protected_default();
                        draft.protected = env.protected;
                    }
                    let vault_locked = s.secrets.is_locked();
                    let mut problem = None;
                    for row in vars
                        .iter_mut()
                        .filter(|r| r.enabled && !r.key.trim().is_empty())
                    {
                        let value = if row.secret && SecretRef::parse(&row.value).is_none() {
                            if vault_locked {
                                problem = Some(s.t("settings-vault-unlock-first"));
                                row.value.clone()
                            } else {
                                match s.secrets.create(
                                    &format!("{}: {}", env.name, row.key),
                                    &SecretString::from(row.value.clone()),
                                ) {
                                    Ok(r) => {
                                        row.value = r.to_string_ref();
                                        row.value.clone()
                                    }
                                    Err(e) => {
                                        problem = Some(e.to_string());
                                        row.value.clone()
                                    }
                                }
                            }
                        } else {
                            row.value.clone()
                        };
                        env.variables.insert(row.key.trim().to_string(), value);
                    }
                    if let Some(p) = problem {
                        effects.push(SettingsEffect::Toast(hs_core::tool::ToastLevel::Warning, p));
                    }
                    match s.environments.write().upsert(env) {
                        Ok(()) => effects.push(SettingsEffect::EnvironmentsChanged),
                        Err(e) => effects.push(SettingsEffect::Toast(
                            hs_core::tool::ToastLevel::Error,
                            e.to_string(),
                        )),
                    }
                }
                if form::danger_button(
                    ui,
                    theme,
                    &format!("{} {}", hs_ui::icons::ph::TRASH, s.t("delete")),
                )
                .clicked()
                {
                    state.confirm_delete = Some((draft.id.clone(), draft.name.clone(), true));
                }
            });
        });
    });
    if open_copy {
        state.env_copy = Some(EnvCopyState {
            source_ws: s.workspace.read().meta.name.clone(),
            ..Default::default()
        });
    }
    env_copy_dialog(ui, theme, s, state, effects);
}

/// The right column of Settings -> Environments when a collection's
/// variables or the globals are being edited: the same editor the
/// environment form uses, over a plain key/value list, with Save.
fn variable_set_detail(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    state: &mut SettingsState,
    effects: &mut Vec<SettingsEffect>,
    source: VarSource,
) {
    let (title, hint) = match &source {
        VarSource::Collection(_, name) => (
            s.i18n
                .t_args("settings-collection-vars-title", &[("name", name)]),
            s.t("settings-collection-vars-detail-hint"),
        ),
        VarSource::Globals => (
            s.t("settings-global-vars-row"),
            s.t("settings-global-vars-detail-hint"),
        ),
    };
    let mut open_compare = false;
    form::section(ui, theme, &title, |ui| {
        form::hint(ui, theme, &hint);
        if matches!(source, VarSource::Collection(..))
            && form::button(
                ui,
                theme,
                hs_ui::icons::ph::ARROWS_LEFT_RIGHT,
                &s.t("col-compare"),
            )
            .tip(s.t("col-compare-hint"))
            .clicked()
        {
            open_compare = true;
        }
        KvEditor {
            theme,
            key_hint: &s.t("env-var-name"),
            value_hint: &s.t("env-var-value"),
            add_label: &s.t("env-add-variable"),
            allow_secret: false,
        }
        .show(ui, &mut state.var_draft);
    });
    if open_compare {
        state.col_copy = Some(ColCopyState {
            source_ws: s.workspace.read().meta.name.clone(),
            ..Default::default()
        });
    }
    collection_copy_dialog(ui, theme, s, state, effects);
    ui.horizontal(|ui| {
        if form::primary_button(
            ui,
            theme,
            &format!("{} {}", hs_ui::icons::ph::FLOPPY_DISK, s.t("save")),
        )
        .clicked()
        {
            let values = rows_to_kv(&state.var_draft);
            let result = match &source {
                VarSource::Collection(id, _) => {
                    let dir = s.workspace.read().root().join("api").join("collections");
                    match tool_api::model::Collection::load_all(&dir)
                        .into_iter()
                        .find(|c| c.id == *id)
                    {
                        Some(mut c) => {
                            c.variables = values;
                            // What Auth holds from before goes to the vault
                            // when it is open; nothing new is typed here.
                            let _ = c.seal(&dir, s.secrets.as_ref());
                            c.save(&dir).map(|()| {
                                // Every API tab reloads its collections;
                                // the payload names no tab, so none skips it.
                                s.events.publish(hs_core::events::Event::Custom {
                                    topic: "api.collections".into(),
                                    payload: "settings".into(),
                                });
                            })
                        }
                        None => Err(hs_core::storage::StorageError::Message(
                            s.t("settings-collection-vars-gone"),
                        )),
                    }
                }
                VarSource::Globals => {
                    let g = hs_core::globals::Globals {
                        schema: hs_core::globals::SCHEMA,
                        values,
                    };
                    g.save(&s.paths.globals_file()).map(|()| {
                        // Live for every tool at once: the environments
                        // resolve `{{name}}` against this set last.
                        g.apply_to(&mut s.environments.write());
                    })
                }
            };
            match result {
                Ok(()) => effects.push(SettingsEffect::Toast(
                    hs_core::tool::ToastLevel::Success,
                    s.t("toast-saved"),
                )),
                Err(e) => effects.push(SettingsEffect::Toast(
                    hs_core::tool::ToastLevel::Error,
                    e.to_string(),
                )),
            }
        }
        if form::button(ui, theme, hs_ui::icons::ph::X, &s.t("close")).clicked() {
            state.var_source = None;
            state.var_draft.clear();
        }
    });
}

/// The collections of a workspace, by name, with their variables:
/// `(id, name, sorted vars)`. The current workspace is read from disk
/// too, which is what the API tabs write to, so what the dialog shows
/// is what a request would see.
fn collections_of(s: &Services, ws_name: &str) -> Vec<SourceEnv> {
    let current = s.workspace.read().meta.name.clone();
    let root = if ws_name == current {
        Some(s.workspace.read().root().to_path_buf())
    } else {
        let registry = hs_core::workspace::Registry::load_kept(&s.paths);
        registry
            .workspaces
            .iter()
            .find(|w| w.name == ws_name)
            .map(|w| s.paths.resolve_path(&w.path))
    };
    let Some(root) = root else {
        return Vec::new();
    };
    let mut out: Vec<SourceEnv> =
        tool_api::model::Collection::load_all_kept(&root.join("api").join("collections"))
            .iter()
            .map(|c| {
                let mut v: Vec<(String, String)> = c
                    .variables
                    .iter()
                    .filter(|k| k.enabled && !k.key.trim().is_empty())
                    .map(|k| (k.key.clone(), k.value.clone()))
                    .collect();
                v.sort();
                (c.id.clone(), c.name.clone(), v)
            })
            .collect();
    out.sort_by(|a, b| a.1.cmp(&b.1));
    out
}

/// "Compare With…" over a collection's variables: pick a source
/// collection in this or any workspace, see every key as New, Same or
/// Differs against the draft, and either copy the ticked keys or sync
/// the lot. Sync makes this collection's value match the source's for
/// every key the source has and keeps the keys only this one has - a
/// sync that deleted would be a surprise nobody asked for. Changes land
/// in the draft; Save writes them.
fn collection_copy_dialog(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    state: &mut SettingsState,
    effects: &mut Vec<SettingsEffect>,
) {
    if state.col_copy.is_none() {
        return;
    }
    let Some(VarSource::Collection(target_id, target_name)) = state.var_source.clone() else {
        state.col_copy = None;
        return;
    };
    let target: std::collections::HashMap<String, String> = state
        .var_draft
        .iter()
        .filter(|r| !r.key.trim().is_empty())
        .map(|r| (r.key.trim().to_string(), r.value.clone()))
        .collect();

    let registry = hs_core::workspace::Registry::load_kept(&s.paths);
    let ws_names = registry.names();
    let current_ws = s.workspace.read().meta.name.clone();
    let cp = state.col_copy.as_mut().unwrap();
    if cp.source_ws.is_empty() || !ws_names.contains(&cp.source_ws) {
        cp.source_ws = current_ws.clone();
    }
    // The collection being edited is not a source for itself.
    let sources: Vec<SourceEnv> = collections_of(s, &cp.source_ws)
        .into_iter()
        .filter(|(id, ..)| !(cp.source_ws == current_ws && *id == target_id))
        .collect();
    if cp.source_col.is_empty() || !sources.iter().any(|(id, ..)| *id == cp.source_col) {
        cp.source_col = sources
            .first()
            .map(|(id, ..)| id.clone())
            .unwrap_or_default();
    }
    let source_vars: Vec<(String, String)> = sources
        .iter()
        .find(|(id, ..)| *id == cp.source_col)
        .map(|(.., v)| v.clone())
        .unwrap_or_default();
    // Ticks default to everything the target lacks or has differently.
    let seed_key = (cp.source_ws.clone(), cp.source_col.clone());
    if cp.seeded_for.as_ref() != Some(&seed_key) {
        cp.selected = source_vars
            .iter()
            .filter(|(k, v)| target.get(k) != Some(v))
            .map(|(k, _)| k.clone())
            .collect();
        cp.seeded_for = Some(seed_key);
    }

    let mut apply: Option<Vec<(String, String)>> = None;
    let mut cancel = false;
    let modal = egui::Modal::new(egui::Id::new("hs-col-copy")).show(ui.ctx(), |ui| {
        ui.set_width(560.0);
        ui.heading(s.t("col-compare-title"));
        ui.add_space(6.0);
        ui.label(s.i18n.t_args("col-compare-into", &[("name", &target_name)]));
        ui.add_space(10.0);
        let cp = state.col_copy.as_mut().unwrap();
        egui::Grid::new("col-copy-src")
            .num_columns(2)
            .show(ui, |ui| {
                ui.label(s.t("env-copy-workspace"));
                hs_ui::form::match_field_height(ui);
                let grown = hs_ui::form::growing_combo(ui, egui::Id::new("col-copy-ws"));
                form::mark_combo(
                    ui,
                    grown,
                    ws_dropdown_mark(s, &registry, &cp.source_ws),
                    cp.source_ws.clone(),
                    |ui| {
                        for n in &ws_names {
                            form::mark_selectable_value(
                                ui,
                                &mut cp.source_ws,
                                n.clone(),
                                ws_dropdown_mark(s, &registry, n),
                                n,
                            );
                        }
                    },
                );
                ui.end_row();
                ui.label(s.t("col-compare-collection"));
                let sel_name = sources
                    .iter()
                    .find(|(id, ..)| *id == cp.source_col)
                    .map(|(_, n, _)| n.clone())
                    .unwrap_or_else(|| "—".into());
                hs_ui::form::match_field_height(ui);
                hs_ui::form::growing_combo(ui, egui::Id::new("col-copy-col"))
                    .selected_text(sel_name)
                    .show_ui(ui, |ui| {
                        for (id, name, _) in &sources {
                            hs_ui::form::selectable_value(ui, &mut cp.source_col, id.clone(), name);
                        }
                    });
                ui.end_row();
            });
        ui.add_space(8.0);
        ui.separator();
        if source_vars.is_empty() {
            form::hint(ui, theme, &s.t("col-compare-empty"));
        } else {
            form::centred_row_wrapped(ui, |ui| {
                if form::button(
                    ui,
                    theme,
                    hs_ui::icons::ph::CHECK_SQUARE,
                    &s.t("env-copy-all"),
                )
                .clicked()
                {
                    cp.selected = source_vars.iter().map(|(k, _)| k.clone()).collect();
                }
                if form::button(
                    ui,
                    theme,
                    hs_ui::icons::ph::GIT_DIFF,
                    &s.t("col-compare-changed"),
                )
                .clicked()
                {
                    cp.selected = source_vars
                        .iter()
                        .filter(|(k, v)| target.get(k) != Some(v))
                        .map(|(k, _)| k.clone())
                        .collect();
                }
                if form::button(
                    ui,
                    theme,
                    hs_ui::icons::ph::SQUARE,
                    &s.t("env-copy-none-btn"),
                )
                .clicked()
                {
                    cp.selected.clear();
                }
            });
            ui.add_space(6.0);
            egui::ScrollArea::vertical()
                .max_height(320.0)
                .show(ui, |ui| {
                    for (k, v) in &source_vars {
                        ui.horizontal(|ui| {
                            let mut on = cp.selected.contains(k);
                            if ui.checkbox(&mut on, "").changed() {
                                if on {
                                    cp.selected.insert(k.clone());
                                } else {
                                    cp.selected.remove(k);
                                }
                            }
                            // New: not here. Same: here with this value.
                            // Differs: here with another value - the
                            // case a compare exists for.
                            let tag = match target.get(k) {
                                None => egui::RichText::new(s.t("env-copy-new"))
                                    .small()
                                    .color(theme.success),
                                Some(t) if t == v => egui::RichText::new(s.t("col-compare-same"))
                                    .small()
                                    .color(theme.text_muted),
                                Some(_) => egui::RichText::new(s.t("col-compare-differs"))
                                    .small()
                                    .color(theme.warning),
                            };
                            ui.label(egui::RichText::new(k).strong());
                            ui.label(tag);
                            let preview: String = v.chars().take(40).collect();
                            ui.label(egui::RichText::new(preview).color(theme.text_muted));
                            if let Some(t) = target.get(k)
                                && t != v
                            {
                                let here: String = t.chars().take(24).collect();
                                ui.label(
                                    egui::RichText::new(
                                        s.i18n.t_args("col-compare-here", &[("value", &here)]),
                                    )
                                    .small()
                                    .color(theme.text_muted),
                                );
                            }
                        });
                    }
                });
        }
        ui.add_space(10.0);
        hs_ui::dialog::button_row(ui, |ui| {
            let n = cp.selected.len();
            let label = s.i18n.t_args("env-copy-apply", &[("n", &n.to_string())]);
            if ui
                .add_enabled_ui(n > 0, |ui| {
                    form::button(ui, theme, hs_ui::icons::ph::COPY, &label)
                })
                .inner
                .clicked()
            {
                apply = Some(
                    source_vars
                        .iter()
                        .filter(|(k, _)| cp.selected.contains(k))
                        .cloned()
                        .collect(),
                );
            }
            if ui
                .add_enabled_ui(!source_vars.is_empty(), |ui| {
                    form::button(
                        ui,
                        theme,
                        hs_ui::icons::ph::ARROWS_CLOCKWISE,
                        &s.t("col-sync-all"),
                    )
                })
                .inner
                .tip(s.t("col-sync-all-hint"))
                .clicked()
            {
                apply = Some(source_vars.clone());
            }
            if form::button(ui, theme, hs_ui::icons::ph::X, &s.t("cancel")).clicked() {
                cancel = true;
            }
        });
    });
    if modal.should_close() {
        cancel = true;
    }

    if let Some(pairs) = apply {
        for (k, v) in &pairs {
            if let Some(row) = state.var_draft.iter_mut().find(|r| r.key.trim() == k) {
                row.value = v.clone();
                row.enabled = true;
            } else {
                state.var_draft.push(KvRow {
                    enabled: true,
                    key: k.clone(),
                    value: v.clone(),
                    secret: false,
                });
            }
        }
        state.var_draft.sort_by(|a, b| a.key.cmp(&b.key));
        effects.push(SettingsEffect::Toast(
            hs_core::tool::ToastLevel::Success,
            s.i18n
                .t_args("col-compare-done", &[("n", &pairs.len().to_string())]),
        ));
        state.col_copy = None;
    } else if cancel {
        state.col_copy = None;
    }
}

/// One source environment for the copy dialog: `(id, name, sorted vars)`.
type SourceEnv = (String, String, Vec<(String, String)>);

/// The "Copy Variables From…" modal: choose a source workspace and
/// environment (anywhere), compare its keys against the environment being
/// edited, tick which to copy, and merge them into the draft.
fn env_copy_dialog(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    state: &mut SettingsState,
    effects: &mut Vec<SettingsEffect>,
) {
    if state.env_copy.is_none() || state.env_draft.is_none() {
        return;
    }
    // Keys already in the environment being edited.
    let target_keys: std::collections::HashSet<String> = state
        .env_draft
        .as_ref()
        .map(|(_, vars)| vars.iter().map(|r| r.key.trim().to_string()).collect())
        .unwrap_or_default();
    let target_name = state
        .env_draft
        .as_ref()
        .map(|(e, _)| e.name.clone())
        .unwrap_or_default();

    let registry = hs_core::workspace::Registry::load_kept(&s.paths);
    let ws_names = registry.names();
    let current_ws = s.workspace.read().meta.name.clone();

    let cp = state.env_copy.as_mut().unwrap();
    if cp.source_ws.is_empty() || !ws_names.contains(&cp.source_ws) {
        cp.source_ws = current_ws.clone();
    }

    // Environments available in the chosen source workspace: live for the
    // current workspace, loaded from disk for any other.
    let source_envs: Vec<SourceEnv> = if cp.source_ws == current_ws {
        s.environments
            .read()
            .all()
            .iter()
            .map(|e| {
                let mut v: Vec<(String, String)> = e
                    .variables
                    .iter()
                    .map(|(k, val)| (k.clone(), val.clone()))
                    .collect();
                v.sort();
                (e.id.clone(), e.name.clone(), v)
            })
            .collect()
    } else if let Some(entry) = registry.workspaces.iter().find(|w| w.name == cp.source_ws) {
        let root = s.paths.resolve_path(&entry.path);
        match hs_core::workspace::Workspace::open_or_create(&root, &cp.source_ws) {
            Ok(ws) => hs_core::environments::Environments::load(&ws.environments_dir())
                .all()
                .iter()
                .map(|e| {
                    let mut v: Vec<(String, String)> = e
                        .variables
                        .iter()
                        .map(|(k, val)| (k.clone(), val.clone()))
                        .collect();
                    v.sort();
                    (e.id.clone(), e.name.clone(), v)
                })
                .collect(),
            Err(_) => Vec::new(),
        }
    } else {
        Vec::new()
    };

    if cp.source_env.is_empty() || !source_envs.iter().any(|(id, ..)| *id == cp.source_env) {
        cp.source_env = source_envs
            .first()
            .map(|(id, ..)| id.clone())
            .unwrap_or_default();
    }
    let source_vars: Vec<(String, String)> = source_envs
        .iter()
        .find(|(id, ..)| *id == cp.source_env)
        .map(|(.., v)| v.clone())
        .unwrap_or_default();

    // Re-seed the tick set when the source changes: default on for keys the
    // target does not already have.
    let seed_key = (cp.source_ws.clone(), cp.source_env.clone());
    if cp.seeded_for.as_ref() != Some(&seed_key) {
        cp.selected = source_vars
            .iter()
            .filter(|(k, _)| !target_keys.contains(k))
            .map(|(k, _)| k.clone())
            .collect();
        cp.seeded_for = Some(seed_key);
    }

    let mut apply: Option<Vec<(String, String)>> = None;
    let mut cancel = false;
    let modal = egui::Modal::new(egui::Id::new("hs-env-copy")).show(ui.ctx(), |ui| {
        ui.set_width(520.0);
        ui.heading(s.t("env-copy-title"));
        ui.add_space(6.0);
        ui.label(s.i18n.t_args("env-copy-into", &[("name", &target_name)]));
        ui.add_space(10.0);
        let cp = state.env_copy.as_mut().unwrap();
        egui::Grid::new("env-copy-src")
            .num_columns(2)
            .show(ui, |ui| {
                ui.label(s.t("env-copy-workspace"));
                hs_ui::form::match_field_height(ui);
                let grown = hs_ui::form::growing_combo(ui, egui::Id::new("env-copy-ws"));
                form::mark_combo(
                    ui,
                    grown,
                    ws_dropdown_mark(s, &registry, &cp.source_ws),
                    cp.source_ws.clone(),
                    |ui| {
                        for n in &ws_names {
                            form::mark_selectable_value(
                                ui,
                                &mut cp.source_ws,
                                n.clone(),
                                ws_dropdown_mark(s, &registry, n),
                                n,
                            );
                        }
                    },
                );
                ui.end_row();
                ui.label(s.t("env-copy-environment"));
                let sel_name = source_envs
                    .iter()
                    .find(|(id, ..)| *id == cp.source_env)
                    .map(|(_, n, _)| n.clone())
                    .unwrap_or_else(|| "—".into());
                hs_ui::form::match_field_height(ui);
                hs_ui::form::growing_combo(ui, egui::Id::new("env-copy-env"))
                    .selected_text(sel_name)
                    .show_ui(ui, |ui| {
                        for (id, name, _) in &source_envs {
                            hs_ui::form::selectable_value(ui, &mut cp.source_env, id.clone(), name);
                        }
                    });
                ui.end_row();
            });
        ui.add_space(8.0);
        ui.separator();
        if source_vars.is_empty() {
            form::hint(ui, theme, &s.t("env-copy-empty"));
        } else {
            form::centred_row_wrapped(ui, |ui| {
                if form::button(
                    ui,
                    theme,
                    hs_ui::icons::ph::CHECK_SQUARE,
                    &s.t("env-copy-all"),
                )
                .clicked()
                {
                    cp.selected = source_vars.iter().map(|(k, _)| k.clone()).collect();
                }
                if form::button(
                    ui,
                    theme,
                    hs_ui::icons::ph::PLUS_SQUARE,
                    &s.t("env-copy-missing"),
                )
                .clicked()
                {
                    cp.selected = source_vars
                        .iter()
                        .filter(|(k, _)| !target_keys.contains(k))
                        .map(|(k, _)| k.clone())
                        .collect();
                }
                if form::button(
                    ui,
                    theme,
                    hs_ui::icons::ph::SQUARE,
                    &s.t("env-copy-none-btn"),
                )
                .clicked()
                {
                    cp.selected.clear();
                }
            });
            ui.add_space(6.0);
            egui::ScrollArea::vertical()
                .max_height(320.0)
                .show(ui, |ui| {
                    for (k, v) in &source_vars {
                        ui.horizontal(|ui| {
                            let mut on = cp.selected.contains(k);
                            if ui.checkbox(&mut on, "").changed() {
                                if on {
                                    cp.selected.insert(k.clone());
                                } else {
                                    cp.selected.remove(k);
                                }
                            }
                            let exists = target_keys.contains(k);
                            let tag = if exists {
                                egui::RichText::new(s.t("env-copy-exists"))
                                    .small()
                                    .color(theme.warning)
                            } else {
                                egui::RichText::new(s.t("env-copy-new"))
                                    .small()
                                    .color(theme.success)
                            };
                            ui.label(egui::RichText::new(k).strong());
                            ui.label(tag);
                            let preview: String = v.chars().take(40).collect();
                            ui.label(egui::RichText::new(preview).color(theme.text_muted));
                        });
                    }
                });
        }
        ui.add_space(10.0);
        hs_ui::dialog::button_row(ui, |ui| {
            let n = cp.selected.len();
            let label = s.i18n.t_args("env-copy-apply", &[("n", &n.to_string())]);
            let enabled = n > 0;
            if ui
                .add_enabled_ui(enabled, |ui| {
                    form::button(ui, theme, hs_ui::icons::ph::COPY, &label)
                })
                .inner
                .clicked()
            {
                apply = Some(
                    source_vars
                        .iter()
                        .filter(|(k, _)| cp.selected.contains(k))
                        .cloned()
                        .collect(),
                );
            }
            if form::button(ui, theme, hs_ui::icons::ph::X, &s.t("cancel")).clicked() {
                cancel = true;
            }
        });
    });
    if modal.should_close() {
        cancel = true;
    }

    if let Some(pairs) = apply {
        if let Some((_, vars)) = state.env_draft.as_mut() {
            for (k, v) in &pairs {
                let secret = SecretRef::parse(v).is_some();
                if let Some(row) = vars.iter_mut().find(|r| r.key.trim() == k) {
                    row.value = v.clone();
                    row.secret = secret;
                    row.enabled = true;
                } else {
                    vars.push(KvRow {
                        enabled: true,
                        key: k.clone(),
                        value: v.clone(),
                        secret,
                    });
                }
            }
            vars.sort_by(|a, b| a.key.cmp(&b.key));
        }
        effects.push(SettingsEffect::Toast(
            hs_core::tool::ToastLevel::Success,
            s.i18n
                .t_args("env-copy-done", &[("n", &pairs.len().to_string())]),
        ));
        state.env_copy = None;
    } else if cancel {
        state.env_copy = None;
    }
}

/// Settings → Containers (ADR-026, `docs/tools/containers.md` §10.7).
///
/// The Container List is a **kind-filtered view of the connection
/// store**, not a second store: a container host is an ordinary
/// `ConnectionProfile` of kind `docker`, `podman`, `k8s` or
/// `wincontainer`. That is what makes the vault, per-environment hosts,
/// read-only handling, folders, tags, pinning and ordering work here
/// without being written again — and it is why this list and Settings →
/// Connections can never disagree about the same host.
fn containers(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    state: &mut SettingsState,
    effects: &mut Vec<SettingsEffect>,
) {
    form::page_title(
        ui,
        theme,
        &s.t("settings-containers"),
        Some(&s.t("settings-containers-sub")),
    );
    container_list(ui, theme, s, state, effects);
    container_defaults(ui, theme, s, effects);
    container_registries(ui, theme, s, effects, state);
    container_tools(ui, theme, s);
}

/// The list, and the form for whichever host is chosen.
fn container_list(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    state: &mut SettingsState,
    effects: &mut Vec<SettingsEffect>,
) {
    use hs_core::connections::CONTAINER_KINDS;
    form::section(ui, theme, &s.t("settings-container-list"), |ui| {
        form::hint(ui, theme, &s.t("settings-container-list-hint"));
        // The right column needs a real width: inside a horizontal
        // layout `available_width` is unbounded and a wrapped row would
        // never wrap.
        let list_width = 260.0;
        let right_width = (ui.available_width() - list_width - 16.0).max(340.0);
        // One Add button, as Settings -> Connections has; the form's
        // Kind field picks among this page's kinds (CR-0044).
        if form::primary_button(
            ui,
            theme,
            &format!(
                "{} {}",
                hs_ui::icons::TAB_NEW,
                s.t("settings-container-add-host")
            ),
        )
        .clicked()
        {
            state.open_kind_draft(CONTAINER_KINDS[0]);
            state.focus_form = true;
        }
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(list_width);
                let hosts: Vec<(String, String, String)> = s
                    .connections
                    .read()
                    .all()
                    .iter()
                    .filter(|c| CONTAINER_KINDS.contains(&c.kind.as_str()))
                    .map(|c| (c.id.clone(), c.kind.clone(), c.name.clone()))
                    .collect();
                if hosts.is_empty() {
                    form::hint(ui, theme, &s.t("settings-container-none"));
                }
                // Dragging here is the order the activity's sidebar
                // inherits, and `reorder` takes the same kind filter, so
                // moving a container never disturbs a database.
                let mut reorder = hs_ui::reorder::Reorder::new("container-list-reorder");
                let mut pick: Option<String> = None;
                for (i, (id, kind, name)) in hosts.iter().enumerate() {
                    let selected = state.conn_selected.as_deref() == Some(id.as_str());
                    let subtitle = container_subtitle(s, id, kind);
                    reorder.row(ui, i, |ui| {
                        if form::conn_list_row(
                            ui,
                            theme,
                            selected,
                            hs_ui::icons::conn_icon(kind, ""),
                            name,
                            Some(&subtitle),
                        )
                        .clicked()
                        {
                            pick = Some(id.clone());
                        }
                    });
                }
                if let Some((from, to)) = reorder.finish(ui, theme.accent)
                    && let Err(e) = s.connections.write().reorder(CONTAINER_KINDS, from, to)
                {
                    effects.push(SettingsEffect::Toast(
                        hs_core::tool::ToastLevel::Error,
                        e.to_string(),
                    ));
                }
                if let Some(id) = pick
                    && let Some(p) = s.connections.read().by_id(&id).cloned()
                {
                    state.conn_selected = Some(id);
                    let text = toml::to_string_pretty(&p.fields).unwrap_or_default();
                    state.conn_draft = Some((p, text));
                }
            });
            ui.add_space(12.0);
            ui.vertical(|ui| {
                ui.set_width(right_width);
                let is_container = state
                    .conn_draft
                    .as_ref()
                    .is_some_and(|(d, _)| hs_core::connections::is_container_kind(&d.kind));
                if !is_container {
                    form::note(
                        ui,
                        theme,
                        hs_ui::icons::INFO,
                        &s.t("settings-container-select-hint"),
                    );
                    return;
                }
                conn_detail(ui, theme, s, state, effects);
            });
        });
    });
}

/// What a row says under the name: the kind, and how it is reached.
fn container_subtitle(s: &Services, id: &str, kind: &str) -> String {
    let label = hs_core::connections::kind_label(kind);
    let Some(p) = s.connections.read().by_id(id).cloned() else {
        return label.to_string();
    };
    let f = hs_container::profile::ContainerFields::from_table(&p.fields);
    format!("{label} · {}", f.describe(kind))
}

/// Defaults and Safety: the guards that apply to every container host.
fn container_defaults(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    effects: &mut Vec<SettingsEffect>,
) {
    let mut changed = false;
    form::section(ui, theme, &s.t("settings-container-safety"), |ui| {
        let mut st = s.settings.write();
        let c = &mut st.containers;
        form::field_grid(ui, "container-safety", |ui| {
            form::label(ui, &s.t("settings-container-confirm-stop"));
            changed |= ui.checkbox(&mut c.confirm_stop, "").changed();
            ui.end_row();
            form::label(ui, &s.t("settings-container-confirm-remove"));
            changed |= ui.checkbox(&mut c.confirm_remove_by_name, "").changed();
            ui.end_row();
            form::label(ui, &s.t("settings-container-protected-read-only"));
            changed |= ui
                .checkbox(&mut c.protected_read_only, "")
                .tip(s.t("settings-container-protected-read-only-hint"))
                .changed();
            ui.end_row();
            form::row_hint(
                ui,
                theme,
                &s.t("settings-container-protected-read-only-hint"),
            );
            form::label(ui, &s.t("settings-container-mask-secrets"));
            changed |= ui.checkbox(&mut c.mask_secret_values, "").changed();
            ui.end_row();
            form::label(ui, &s.t("settings-container-allow-prune"));
            changed |= ui.checkbox(&mut c.allow_prune, "").changed();
            ui.end_row();
        });
        form::field_grid(ui, "container-limits", |ui| {
            form::label(ui, &s.t("settings-container-refresh"));
            changed |= ui
                .add(hs_ui::scroll::Wheel(
                    egui::DragValue::new(&mut c.refresh_secs)
                        .range(1..=300)
                        .suffix("s"),
                ))
                .changed();
            ui.end_row();
            form::label(ui, &s.t("settings-container-stream-stats"));
            changed |= ui
                .checkbox(&mut c.stream_stats, "")
                .tip(s.t("settings-container-stream-stats-hint"))
                .changed();
            ui.end_row();
            form::label(ui, &s.t("settings-container-page-size"));
            changed |= ui
                .add(hs_ui::scroll::Wheel(
                    egui::DragValue::new(&mut c.page_size).range(20..=5000),
                ))
                .changed();
            ui.end_row();
            form::label(ui, &s.t("settings-container-log-tail"));
            changed |= ui
                .add(hs_ui::scroll::Wheel(
                    egui::DragValue::new(&mut c.log_tail_lines).range(50..=100_000),
                ))
                .changed();
            ui.end_row();
            form::label(ui, &s.t("settings-container-dry-run-first"));
            changed |= ui
                .checkbox(&mut c.apply_dry_run_first, "")
                .tip(s.t("settings-container-dry-run-first-hint"))
                .changed();
            ui.end_row();
            form::row_hint(ui, theme, &s.t("settings-container-dry-run-first-hint"));
            form::label(ui, &s.t("settings-container-manifest-dir"));
            changed |= form::text_field(ui, &mut c.manifest_dir, "").changed();
            ui.end_row();
            form::label(ui, &s.t("settings-container-exec-shell"));
            changed |= form::text_field(ui, &mut c.exec_shell, "/bin/sh")
                .tip(s.t("settings-container-exec-shell-hint"))
                .changed();
            ui.end_row();
            form::row_hint(ui, theme, &s.t("settings-container-exec-shell-hint"));
        });
    });
    if changed {
        effects.push(SettingsEffect::SettingsChanged);
    }
}

/// Settings → Containers → Registries and Chart Repositories (owner's
/// request, 2026-10-24).
///
/// Credentials go to the vault on save like every other secret here,
/// and **Sign In** hands the password to `docker login` on stdin: an
/// argument list is readable by anything that can see the process
/// table, which is why `--password` is never used.
fn container_registries(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    effects: &mut Vec<SettingsEffect>,
    state: &mut SettingsState,
) {
    let mut changed = false;
    form::section(ui, theme, &s.t("settings-container-registries"), |ui| {
        form::hint(ui, theme, &s.t("settings-container-registries-hint"));
        let mut remove: Option<usize> = None;
        let mut sign_in: Option<usize> = None;
        {
            let mut st = s.settings.write();
            let list = &mut st.containers.registries;
            for (i, r) in list.iter_mut().enumerate() {
                ui.push_id(("registry", i), |ui| {
                    form::field_grid(ui, "registry-row", |ui| {
                        form::label(ui, &s.t("settings-container-registry-name"));
                        changed |= form::text_field(ui, &mut r.name, "Docker Hub").changed();
                        ui.end_row();
                        form::label(ui, &s.t("settings-container-registry-host"));
                        changed |= form::text_field(
                            ui,
                            &mut r.url,
                            &s.t("settings-container-registry-host-hint"),
                        )
                        .changed();
                        ui.end_row();
                        form::label(ui, &s.t("conn-user"));
                        changed |= form::text_field(ui, &mut r.user, "").changed();
                        ui.end_row();
                        form::label(ui, &s.t("conn-password"));
                        changed |= secret_field(
                            ui,
                            theme,
                            s,
                            "registry-pw",
                            &mut r.password,
                            &mut state.registry_scratch,
                            i,
                        );
                        ui.end_row();
                    });
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled_ui(r.is_usable(), |ui| {
                                form::button(
                                    ui,
                                    theme,
                                    hs_ui::icons::ph::SIGN_IN,
                                    &s.t("settings-container-sign-in"),
                                )
                            })
                            .inner
                            .tip_disabled(s.t("settings-container-sign-in-needs-user"))
                            .clicked()
                        {
                            sign_in = Some(i);
                        }
                        if form::button(ui, theme, hs_ui::icons::ph::TRASH, &s.t("remove"))
                            .clicked()
                        {
                            remove = Some(i);
                        }
                    });
                    ui.separator();
                });
            }
        }
        if let Some(i) = remove {
            s.settings.write().containers.registries.remove(i);
            changed = true;
        }
        if let Some(i) = sign_in {
            effects.push(SettingsEffect::RegistrySignIn(i));
        }
        if form::button(
            ui,
            theme,
            hs_ui::icons::ph::PLUS,
            &s.t("settings-container-add-registry"),
        )
        .clicked()
        {
            s.settings
                .write()
                .containers
                .registries
                .push(hs_core::settings::Registry::default());
            changed = true;
        }
    });

    form::section(ui, theme, &s.t("settings-container-charts"), |ui| {
        form::hint(ui, theme, &s.t("settings-container-charts-hint"));
        let mut remove: Option<usize> = None;
        let mut add_repo: Option<usize> = None;
        {
            let mut st = s.settings.write();
            let list = &mut st.containers.chart_repos;
            for (i, r) in list.iter_mut().enumerate() {
                ui.push_id(("chart", i), |ui| {
                    form::field_grid(ui, "chart-row", |ui| {
                        form::label(ui, &s.t("settings-container-chart-name"));
                        changed |= form::text_field(ui, &mut r.name, "bitnami").changed();
                        ui.end_row();
                        form::label(ui, &s.t("settings-container-chart-url"));
                        changed |= form::text_field(ui, &mut r.url, "https://charts.example.com")
                            .changed();
                        ui.end_row();
                        form::label(ui, &s.t("conn-user"));
                        changed |= form::text_field(ui, &mut r.user, "").changed();
                        ui.end_row();
                        form::label(ui, &s.t("conn-password"));
                        changed |= secret_field(
                            ui,
                            theme,
                            s,
                            "chart-pw",
                            &mut r.password,
                            &mut state.registry_scratch,
                            100 + i,
                        );
                        ui.end_row();
                    });
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled_ui(
                                !r.name.trim().is_empty() && !r.url.trim().is_empty(),
                                |ui| {
                                    form::button(
                                        ui,
                                        theme,
                                        hs_ui::icons::ph::PLUS,
                                        &s.t("settings-container-add-repo"),
                                    )
                                },
                            )
                            .inner
                            .tip_disabled(s.t("settings-container-add-repo-needs"))
                            .clicked()
                        {
                            add_repo = Some(i);
                        }
                        if form::button(ui, theme, hs_ui::icons::ph::TRASH, &s.t("remove"))
                            .clicked()
                        {
                            remove = Some(i);
                        }
                    });
                    ui.separator();
                });
            }
        }
        if let Some(i) = remove {
            s.settings.write().containers.chart_repos.remove(i);
            changed = true;
        }
        if let Some(i) = add_repo {
            effects.push(SettingsEffect::ChartRepoAdd(i));
        }
        if form::button(
            ui,
            theme,
            hs_ui::icons::ph::PLUS,
            &s.t("settings-container-add-chart"),
        )
        .clicked()
        {
            s.settings
                .write()
                .containers
                .chart_repos
                .push(hs_core::settings::ChartRepo::default());
            changed = true;
        }
    });
    if changed {
        effects.push(SettingsEffect::SettingsChanged);
    }
}

/// The command-line tools the activity can use, and whether they are
/// here. The same shape the Editor page uses for language servers,
/// including its note that a tool installed while the app is open is not
/// seen until Refresh Status.
fn container_tools(ui: &mut egui::Ui, theme: &Theme, s: &Services) {
    const TOOLS: &[(&str, &str)] = &[
        ("docker", "Docker"),
        ("podman", "Podman"),
        ("kubectl", "kubectl"),
        ("helm", "Helm"),
    ];
    form::section(ui, theme, &s.t("settings-container-tools"), |ui| {
        form::hint(ui, theme, &s.t("settings-container-tools-hint"));
        form::field_grid(ui, "container-tools", |ui| {
            for (cmd, label) in TOOLS {
                form::label(ui, label);
                let found = hs_core::env_path::find(cmd).is_some();
                ui.label(if found {
                    egui::RichText::new(s.t("settings-editor-lsp-found")).color(theme.accent)
                } else {
                    egui::RichText::new(s.t("settings-editor-lsp-not-found"))
                        .color(theme.text_muted)
                });
                ui.end_row();
            }
        });
    });
}

/// Settings → Queue (docs/tools/queue.md §3): the saved brokers, list
/// left and form right, and the bounds every broker tab works within.
/// The brokers are ordinary connection profiles, so this is a filtered
/// view of the one store, as Settings → Containers is.
fn queue(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    state: &mut SettingsState,
    effects: &mut Vec<SettingsEffect>,
) {
    use hs_core::connections::QUEUE_KINDS;
    form::page_title(
        ui,
        theme,
        &s.t("settings-queue"),
        Some(&s.t("settings-queue-sub")),
    );
    form::section(ui, theme, &s.t("settings-queue-brokers"), |ui| {
        let list_width = 260.0;
        let right_width = (ui.available_width() - list_width - 16.0).max(340.0);
        // One Add button, as Settings -> Connections has; the form's
        // Kind field picks among this page's kinds (CR-0044).
        if form::primary_button(
            ui,
            theme,
            &format!("{} {}", hs_ui::icons::TAB_NEW, s.t("queue-add-broker")),
        )
        .clicked()
        {
            state.open_kind_draft(QUEUE_KINDS[0]);
            state.focus_form = true;
        }
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(list_width);
                let brokers: Vec<(String, String, String, String)> = s
                    .connections
                    .read()
                    .of_queue_kinds()
                    .map(|c| {
                        let f = tool_queue::profile::QueueFields::from_table(&c.kind, &c.fields);
                        (
                            c.id.clone(),
                            c.kind.clone(),
                            c.name.clone(),
                            f.label_for(&c.kind),
                        )
                    })
                    .collect();
                if brokers.is_empty() {
                    form::hint(ui, theme, &s.t("settings-queue-none"));
                }
                // The order the activity's sidebar inherits.
                let mut reorder = hs_ui::reorder::Reorder::new("queue-settings-reorder");
                let mut pick: Option<String> = None;
                for (i, (id, kind, name, subtitle)) in brokers.iter().enumerate() {
                    let selected = state.conn_selected.as_deref() == Some(id.as_str());
                    reorder.row(ui, i, |ui| {
                        if form::conn_list_row(
                            ui,
                            theme,
                            selected,
                            hs_ui::icons::conn_icon(kind, ""),
                            name,
                            Some(subtitle),
                        )
                        .clicked()
                        {
                            pick = Some(id.clone());
                        }
                    });
                }
                if let Some((from, to)) = reorder.finish(ui, theme.accent)
                    && let Err(e) = s.connections.write().reorder(QUEUE_KINDS, from, to)
                {
                    effects.push(SettingsEffect::Toast(
                        hs_core::tool::ToastLevel::Error,
                        e.to_string(),
                    ));
                }
                if let Some(id) = pick
                    && let Some(p) = s.connections.read().by_id(&id).cloned()
                {
                    state.conn_selected = Some(id);
                    let text = toml::to_string_pretty(&p.fields).unwrap_or_default();
                    state.conn_draft = Some((p, text));
                }
            });
            ui.add_space(12.0);
            ui.vertical(|ui| {
                ui.set_width(right_width);
                let is_broker = state
                    .conn_draft
                    .as_ref()
                    .is_some_and(|(d, _)| hs_core::connections::is_queue_kind(&d.kind));
                if !is_broker {
                    form::note(
                        ui,
                        theme,
                        hs_ui::icons::INFO,
                        &s.t("settings-queue-select-hint"),
                    );
                    return;
                }
                conn_detail(ui, theme, s, state, effects);
            });
        });
    });
    let mut changed = false;
    form::section(ui, theme, &s.t("settings-queue-limits"), |ui| {
        let mut st = s.settings.write();
        let q = &mut st.queue;
        form::field_grid(ui, "queue-limits", |ui| {
            form::label(ui, &s.t("settings-queue-peek-count"));
            changed |= ui
                .add(hs_ui::scroll::Wheel(
                    egui::DragValue::new(&mut q.peek_count).range(1..=50),
                ))
                .changed();
            ui.end_row();
            form::label(ui, &s.t("settings-queue-poll"));
            changed |= ui
                .add(hs_ui::scroll::Wheel(
                    egui::DragValue::new(&mut q.poll_secs)
                        .range(1..=300)
                        .suffix("s"),
                ))
                .changed();
            ui.end_row();
            form::label(ui, &s.t("settings-queue-mqtt-window"));
            changed |= ui
                .add(hs_ui::scroll::Wheel(
                    egui::DragValue::new(&mut q.mqtt_window_secs)
                        .range(1..=60)
                        .suffix("s"),
                ))
                .changed();
            ui.end_row();
            form::row_hint(ui, theme, &s.t("settings-queue-limits-hint"));
        });
    });
    if changed {
        effects.push(SettingsEffect::SettingsChanged);
    }
}

/// Settings → Automation (docs/tools/automation.md §3): the saved servers,
/// kind buttons across the top, list left and form right, and the limits.
/// The servers are ordinary connection profiles, so this is a filtered view
/// of the one store, as Settings → Queue is.
fn automation(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    state: &mut SettingsState,
    effects: &mut Vec<SettingsEffect>,
) {
    use hs_core::connections::AUTOMATION_KINDS;
    form::page_title(
        ui,
        theme,
        &s.t("settings-automation"),
        Some(&s.t("settings-automation-sub")),
    );
    form::section(ui, theme, &s.t("settings-automation-servers"), |ui| {
        let list_width = 260.0;
        let right_width = (ui.available_width() - list_width - 16.0).max(340.0);
        // One Add button, as Settings -> Connections has; the form's
        // Kind field picks among this page's kinds (CR-0044).
        if form::primary_button(
            ui,
            theme,
            &format!("{} {}", hs_ui::icons::TAB_NEW, s.t("automation-add-server")),
        )
        .clicked()
        {
            state.open_kind_draft(AUTOMATION_KINDS[0]);
            state.focus_form = true;
        }
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(list_width);
                let servers: Vec<(String, String, String, String)> = s
                    .connections
                    .read()
                    .of_automation_kinds()
                    .map(|c| {
                        let f = tool_automation::profile::AutomationFields::from_table(
                            &c.kind, &c.fields,
                        );
                        (
                            c.id.clone(),
                            c.kind.clone(),
                            c.name.clone(),
                            f.label_for(&c.kind),
                        )
                    })
                    .collect();
                if servers.is_empty() {
                    form::hint(ui, theme, &s.t("settings-automation-none"));
                }
                let mut reorder = hs_ui::reorder::Reorder::new("automation-settings-reorder");
                let mut pick: Option<String> = None;
                for (i, (id, kind, name, subtitle)) in servers.iter().enumerate() {
                    let selected = state.conn_selected.as_deref() == Some(id.as_str());
                    reorder.row(ui, i, |ui| {
                        if form::conn_list_row(
                            ui,
                            theme,
                            selected,
                            hs_ui::icons::conn_icon(kind, ""),
                            name,
                            Some(subtitle),
                        )
                        .clicked()
                        {
                            pick = Some(id.clone());
                        }
                    });
                }
                if let Some((from, to)) = reorder.finish(ui, theme.accent)
                    && let Err(e) = s.connections.write().reorder(AUTOMATION_KINDS, from, to)
                {
                    effects.push(SettingsEffect::Toast(
                        hs_core::tool::ToastLevel::Error,
                        e.to_string(),
                    ));
                }
                if let Some(id) = pick
                    && let Some(p) = s.connections.read().by_id(&id).cloned()
                {
                    state.conn_selected = Some(id);
                    let text = toml::to_string_pretty(&p.fields).unwrap_or_default();
                    state.conn_draft = Some((p, text));
                }
            });
            ui.add_space(12.0);
            ui.vertical(|ui| {
                ui.set_width(right_width);
                let is_server = state
                    .conn_draft
                    .as_ref()
                    .is_some_and(|(d, _)| hs_core::connections::is_automation_kind(&d.kind));
                if !is_server {
                    form::note(
                        ui,
                        theme,
                        hs_ui::icons::INFO,
                        &s.t("settings-automation-select-hint"),
                    );
                    return;
                }
                conn_detail(ui, theme, s, state, effects);
            });
        });
    });
    let mut changed = false;
    form::section(ui, theme, &s.t("settings-automation-limits"), |ui| {
        let mut st = s.settings.write();
        let a = &mut st.automation;
        form::field_grid(ui, "automation-limits", |ui| {
            form::label(ui, &s.t("settings-automation-poll"));
            changed |= ui
                .add(hs_ui::scroll::Wheel(
                    egui::DragValue::new(&mut a.poll_secs)
                        .range(2..=600)
                        .suffix("s"),
                ))
                .changed();
            ui.end_row();
            form::label(ui, &s.t("settings-automation-log"));
            changed |= ui
                .add(hs_ui::scroll::Wheel(
                    egui::DragValue::new(&mut a.log_mb)
                        .range(1..=100)
                        .suffix(" MB"),
                ))
                .changed();
            ui.end_row();
            form::row_hint(ui, theme, &s.t("settings-automation-limits-hint"));
        });
    });
    if changed {
        effects.push(SettingsEffect::SettingsChanged);
    }
}

/// Settings → Tracker (docs/tools/tracker.md §3): the saved trackers, kind
/// buttons across the top, list left and form right, and the limits. The
/// trackers are ordinary connection profiles, so this is a filtered view of
/// the one store, as Settings → Automation is.
fn tracker(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    state: &mut SettingsState,
    effects: &mut Vec<SettingsEffect>,
) {
    use hs_core::connections::TRACKER_KINDS;
    form::page_title(
        ui,
        theme,
        &s.t("settings-tracker"),
        Some(&s.t("settings-tracker-sub")),
    );
    form::section(ui, theme, &s.t("settings-tracker-servers"), |ui| {
        let list_width = 260.0;
        let right_width = (ui.available_width() - list_width - 16.0).max(340.0);
        // One Add button, as Settings -> Connections has; the form's
        // Kind field picks among this page's kinds (CR-0044).
        if form::primary_button(
            ui,
            theme,
            &format!("{} {}", hs_ui::icons::TAB_NEW, s.t("tracker-add")),
        )
        .clicked()
        {
            state.open_kind_draft(TRACKER_KINDS[0]);
            state.focus_form = true;
        }
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(list_width);
                let trackers: Vec<(String, String, String, String)> = s
                    .connections
                    .read()
                    .of_tracker_kinds()
                    .map(|c| {
                        let f =
                            tool_tracker::profile::TrackerFields::from_table(&c.kind, &c.fields);
                        (
                            c.id.clone(),
                            c.kind.clone(),
                            c.name.clone(),
                            f.label_for(&c.kind),
                        )
                    })
                    .collect();
                if trackers.is_empty() {
                    form::hint(ui, theme, &s.t("settings-tracker-none"));
                }
                let mut reorder = hs_ui::reorder::Reorder::new("tracker-settings-reorder");
                let mut pick: Option<String> = None;
                for (i, (id, kind, name, subtitle)) in trackers.iter().enumerate() {
                    let selected = state.conn_selected.as_deref() == Some(id.as_str());
                    reorder.row(ui, i, |ui| {
                        if form::conn_list_row(
                            ui,
                            theme,
                            selected,
                            hs_ui::icons::conn_icon(kind, ""),
                            name,
                            Some(subtitle),
                        )
                        .clicked()
                        {
                            pick = Some(id.clone());
                        }
                    });
                }
                if let Some((from, to)) = reorder.finish(ui, theme.accent)
                    && let Err(e) = s.connections.write().reorder(TRACKER_KINDS, from, to)
                {
                    effects.push(SettingsEffect::Toast(
                        hs_core::tool::ToastLevel::Error,
                        e.to_string(),
                    ));
                }
                if let Some(id) = pick
                    && let Some(p) = s.connections.read().by_id(&id).cloned()
                {
                    state.conn_selected = Some(id);
                    let text = toml::to_string_pretty(&p.fields).unwrap_or_default();
                    state.conn_draft = Some((p, text));
                }
            });
            ui.add_space(12.0);
            ui.vertical(|ui| {
                ui.set_width(right_width);
                let is_tracker = state
                    .conn_draft
                    .as_ref()
                    .is_some_and(|(d, _)| hs_core::connections::is_tracker_kind(&d.kind));
                if !is_tracker {
                    form::note(
                        ui,
                        theme,
                        hs_ui::icons::INFO,
                        &s.t("settings-tracker-select-hint"),
                    );
                    return;
                }
                conn_detail(ui, theme, s, state, effects);
            });
        });
    });
    let mut changed = false;
    form::section(ui, theme, &s.t("settings-tracker-limits"), |ui| {
        let mut st = s.settings.write();
        let t = &mut st.tracker;
        form::field_grid(ui, "tracker-limits", |ui| {
            form::label(ui, &s.t("settings-tracker-poll"));
            changed |= ui
                .add(hs_ui::scroll::Wheel(
                    egui::DragValue::new(&mut t.poll_secs)
                        .range(10..=3600)
                        .suffix("s"),
                ))
                .changed();
            ui.end_row();
            form::row_hint(ui, theme, &s.t("settings-tracker-limits-hint"));
        });
    });
    if changed {
        effects.push(SettingsEffect::SettingsChanged);
    }
}

/// Settings -> Identity (docs/tools/idm.md §3.4): the identity servers
/// listed left and the chosen one's form right, as Settings -> Tracker
/// draws them, then the activity's defaults.
fn identity(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    state: &mut SettingsState,
    effects: &mut Vec<SettingsEffect>,
) {
    use hs_core::connections::IDM_KINDS;
    form::page_title(
        ui,
        theme,
        &s.t("settings-identity"),
        Some(&s.t("settings-identity-sub")),
    );
    form::section(ui, theme, &s.t("settings-identity-servers"), |ui| {
        let list_width = 260.0;
        let right_width = (ui.available_width() - list_width - 16.0).max(340.0);
        if form::primary_button(
            ui,
            theme,
            &format!("{} {}", hs_ui::icons::TAB_NEW, s.t("idm-add")),
        )
        .clicked()
        {
            state.open_kind_draft(IDM_KINDS[0]);
            state.focus_form = true;
        }
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(list_width);
                let servers: Vec<(String, String, String, String)> = s
                    .connections
                    .read()
                    .of_idm_kinds()
                    .map(|c| {
                        let f = tool_idm::profile::IdmFields::from_table(&c.kind, &c.fields);
                        (
                            c.id.clone(),
                            c.kind.clone(),
                            c.name.clone(),
                            f.label_for(&c.kind),
                        )
                    })
                    .collect();
                if servers.is_empty() {
                    form::hint(ui, theme, &s.t("settings-identity-none"));
                }
                let mut reorder = hs_ui::reorder::Reorder::new("identity-settings-reorder");
                let mut pick: Option<String> = None;
                for (i, (id, kind, name, subtitle)) in servers.iter().enumerate() {
                    let selected = state.conn_selected.as_deref() == Some(id.as_str());
                    reorder.row(ui, i, |ui| {
                        if form::conn_list_row(
                            ui,
                            theme,
                            selected,
                            hs_ui::icons::conn_icon(kind, ""),
                            name,
                            Some(subtitle),
                        )
                        .clicked()
                        {
                            pick = Some(id.clone());
                        }
                    });
                }
                if let Some((from, to)) = reorder.finish(ui, theme.accent)
                    && let Err(e) = s.connections.write().reorder(IDM_KINDS, from, to)
                {
                    effects.push(SettingsEffect::Toast(
                        hs_core::tool::ToastLevel::Error,
                        e.to_string(),
                    ));
                }
                if let Some(id) = pick
                    && let Some(p) = s.connections.read().by_id(&id).cloned()
                {
                    state.conn_selected = Some(id);
                    let text = toml::to_string_pretty(&p.fields).unwrap_or_default();
                    state.conn_draft = Some((p, text));
                }
            });
            ui.add_space(12.0);
            ui.vertical(|ui| {
                ui.set_width(right_width);
                let is_idm = state
                    .conn_draft
                    .as_ref()
                    .is_some_and(|(d, _)| hs_core::connections::is_idm_kind(&d.kind));
                if !is_idm {
                    form::note(
                        ui,
                        theme,
                        hs_ui::icons::INFO,
                        &s.t("settings-identity-select-hint"),
                    );
                    return;
                }
                conn_detail(ui, theme, s, state, effects);
            });
        });
    });
    let mut changed = false;
    form::section(ui, theme, &s.t("settings-identity-limits"), |ui| {
        let mut st = s.settings.write();
        let d = &mut st.idm;
        form::field_grid(ui, "identity-limits", |ui| {
            form::label(ui, &s.t("settings-identity-page-size"));
            changed |= ui
                .add(hs_ui::scroll::Wheel(
                    egui::DragValue::new(&mut d.page_size)
                        .range(tool_idm::provider::PAGE_MIN..=tool_idm::provider::PAGE_MAX),
                ))
                .changed();
            ui.end_row();
            form::label(ui, &s.t("settings-identity-timeout"));
            changed |= ui
                .add(hs_ui::scroll::Wheel(
                    egui::DragValue::new(&mut d.timeout_secs)
                        .range(5..=120)
                        .suffix("s"),
                ))
                .changed();
            ui.end_row();
            form::row_hint(ui, theme, &s.t("settings-identity-limits-hint"));
        });
    });
    if changed {
        effects.push(SettingsEffect::SettingsChanged);
    }
}

/// Settings -> Analytics (docs/tools/analytics.md §5): the BI servers
/// listed left and the chosen one's form right, then the activity's
/// limits.
fn analytics(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    state: &mut SettingsState,
    effects: &mut Vec<SettingsEffect>,
) {
    use hs_core::connections::ANALYTICS_KINDS;
    form::page_title(
        ui,
        theme,
        &s.t("settings-analytics"),
        Some(&s.t("settings-analytics-sub")),
    );
    form::section(ui, theme, &s.t("settings-analytics-servers"), |ui| {
        let list_width = 260.0;
        let right_width = (ui.available_width() - list_width - 16.0).max(340.0);
        if form::primary_button(
            ui,
            theme,
            &format!("{} {}", hs_ui::icons::TAB_NEW, s.t("analytics-add")),
        )
        .clicked()
        {
            state.open_kind_draft(ANALYTICS_KINDS[0]);
            state.focus_form = true;
        }
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(list_width);
                let servers: Vec<(String, String, String, String)> = s
                    .connections
                    .read()
                    .of_analytics_kinds()
                    .map(|c| {
                        let f = tool_analytics::profile::AnalyticsFields::from_table(
                            &c.kind, &c.fields,
                        );
                        (
                            c.id.clone(),
                            c.kind.clone(),
                            c.name.clone(),
                            f.label_for(&c.kind),
                        )
                    })
                    .collect();
                if servers.is_empty() {
                    form::hint(ui, theme, &s.t("settings-analytics-none"));
                }
                let mut reorder = hs_ui::reorder::Reorder::new("analytics-settings-reorder");
                let mut pick: Option<String> = None;
                for (i, (id, kind, name, subtitle)) in servers.iter().enumerate() {
                    let selected = state.conn_selected.as_deref() == Some(id.as_str());
                    reorder.row(ui, i, |ui| {
                        if form::conn_list_row(
                            ui,
                            theme,
                            selected,
                            hs_ui::icons::conn_icon(kind, ""),
                            name,
                            Some(subtitle),
                        )
                        .clicked()
                        {
                            pick = Some(id.clone());
                        }
                    });
                }
                if let Some((from, to)) = reorder.finish(ui, theme.accent)
                    && let Err(e) = s.connections.write().reorder(ANALYTICS_KINDS, from, to)
                {
                    effects.push(SettingsEffect::Toast(
                        hs_core::tool::ToastLevel::Error,
                        e.to_string(),
                    ));
                }
                if let Some(id) = pick
                    && let Some(p) = s.connections.read().by_id(&id).cloned()
                {
                    state.conn_selected = Some(id);
                    let text = toml::to_string_pretty(&p.fields).unwrap_or_default();
                    state.conn_draft = Some((p, text));
                }
            });
            ui.add_space(12.0);
            ui.vertical(|ui| {
                ui.set_width(right_width);
                let is_bi = state
                    .conn_draft
                    .as_ref()
                    .is_some_and(|(d, _)| hs_core::connections::is_analytics_kind(&d.kind));
                if !is_bi {
                    form::note(
                        ui,
                        theme,
                        hs_ui::icons::INFO,
                        &s.t("settings-analytics-select-hint"),
                    );
                    return;
                }
                conn_detail(ui, theme, s, state, effects);
            });
        });
    });
    let mut changed = false;
    form::section(ui, theme, &s.t("settings-analytics-limits"), |ui| {
        let mut st = s.settings.write();
        let d = &mut st.analytics;
        form::field_grid(ui, "analytics-limits", |ui| {
            form::label(ui, &s.t("settings-analytics-rows"));
            changed |= ui
                .add(hs_ui::scroll::Wheel(
                    egui::DragValue::new(&mut d.rows_per_run).range(100..=50_000),
                ))
                .changed();
            ui.end_row();
            form::label(ui, &s.t("settings-analytics-timeout"));
            changed |= ui
                .add(hs_ui::scroll::Wheel(
                    egui::DragValue::new(&mut d.timeout_secs)
                        .range(5..=300)
                        .suffix("s"),
                ))
                .changed();
            ui.end_row();
            form::label(ui, &s.t("settings-analytics-cards"));
            changed |= ui
                .add(hs_ui::scroll::Wheel(
                    egui::DragValue::new(&mut d.cards_at_once).range(1..=8),
                ))
                .changed();
            ui.end_row();
            form::row_hint(ui, theme, &s.t("settings-analytics-limits-hint"));
        });
    });
    if changed {
        effects.push(SettingsEffect::SettingsChanged);
    }
}

/// Settings -> Email (docs/tools/email.md §3.4, §5): the mail servers
/// listed left and the chosen one's form right, then the activity's three
/// settings.
fn email(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    state: &mut SettingsState,
    effects: &mut Vec<SettingsEffect>,
) {
    use hs_core::connections::EMAIL_KINDS;
    form::page_title(
        ui,
        theme,
        &s.t("settings-email"),
        Some(&s.t("settings-email-sub")),
    );
    form::section(ui, theme, &s.t("settings-email-servers"), |ui| {
        let list_width = 260.0;
        let right_width = (ui.available_width() - list_width - 16.0).max(340.0);
        if form::primary_button(
            ui,
            theme,
            &format!("{} {}", hs_ui::icons::TAB_NEW, s.t("email-add")),
        )
        .clicked()
        {
            state.open_kind_draft(EMAIL_KINDS[0]);
            state.focus_form = true;
        }
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(list_width);
                let servers: Vec<(String, String, String, String)> = s
                    .connections
                    .read()
                    .of_email_kinds()
                    .map(|c| {
                        let f = tool_email::profile::EmailFields::from_table(&c.kind, &c.fields);
                        (
                            c.id.clone(),
                            c.kind.clone(),
                            c.name.clone(),
                            f.label_for(&c.kind),
                        )
                    })
                    .collect();
                if servers.is_empty() {
                    form::hint(ui, theme, &s.t("settings-email-none"));
                }
                let mut reorder = hs_ui::reorder::Reorder::new("email-settings-reorder");
                let mut pick: Option<String> = None;
                for (i, (id, kind, name, subtitle)) in servers.iter().enumerate() {
                    let selected = state.conn_selected.as_deref() == Some(id.as_str());
                    reorder.row(ui, i, |ui| {
                        if form::conn_list_row(
                            ui,
                            theme,
                            selected,
                            hs_ui::icons::conn_icon(kind, ""),
                            name,
                            Some(subtitle),
                        )
                        .clicked()
                        {
                            pick = Some(id.clone());
                        }
                    });
                }
                if let Some((from, to)) = reorder.finish(ui, theme.accent)
                    && let Err(e) = s.connections.write().reorder(EMAIL_KINDS, from, to)
                {
                    effects.push(SettingsEffect::Toast(
                        hs_core::tool::ToastLevel::Error,
                        e.to_string(),
                    ));
                }
                if let Some(id) = pick
                    && let Some(p) = s.connections.read().by_id(&id).cloned()
                {
                    state.conn_selected = Some(id);
                    let text = toml::to_string_pretty(&p.fields).unwrap_or_default();
                    state.conn_draft = Some((p, text));
                }
            });
            ui.add_space(12.0);
            ui.vertical(|ui| {
                ui.set_width(right_width);
                let is_mail = state
                    .conn_draft
                    .as_ref()
                    .is_some_and(|(d, _)| hs_core::connections::is_email_kind(&d.kind));
                if !is_mail {
                    form::note(
                        ui,
                        theme,
                        hs_ui::icons::INFO,
                        &s.t("settings-email-select-hint"),
                    );
                    return;
                }
                conn_detail(ui, theme, s, state, effects);
            });
        });
    });
    let mut changed = false;
    form::section(ui, theme, &s.t("settings-email-limits"), |ui| {
        let mut st = s.settings.write();
        let d = &mut st.email;
        form::field_grid(ui, "email-limits", |ui| {
            form::label(ui, &s.t("settings-email-live"));
            changed |= ui
                .add(hs_ui::scroll::Wheel(
                    egui::DragValue::new(&mut d.live_secs)
                        .range(1..=300)
                        .suffix(" s"),
                ))
                .changed();
            ui.end_row();
            form::label(ui, &s.t("settings-email-page"));
            changed |= ui
                .add(hs_ui::scroll::Wheel(
                    egui::DragValue::new(&mut d.page_size).range(10..=500),
                ))
                .changed();
            ui.end_row();
            form::label(ui, &s.t("settings-email-preview"));
            changed |= ui
                .add(hs_ui::scroll::Wheel(
                    egui::DragValue::new(&mut d.preview_mb)
                        .range(1..=100)
                        .suffix(" MB"),
                ))
                .changed();
            ui.end_row();
            form::row_hint(ui, theme, &s.t("settings-email-limits-hint"));
        });
    });
    if changed {
        effects.push(SettingsEffect::SettingsChanged);
    }
}

/// Settings -> ETL (docs/tools/etl.md §3.4): the saved Hop projects listed
/// left and the form right, then the limits a project's tab works within.
/// A project is a name, a folder and an optional environment: there is no
/// connection and no credential.
fn etl(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    state: &mut SettingsState,
    effects: &mut Vec<SettingsEffect>,
) {
    form::page_title(
        ui,
        theme,
        &s.t("settings-etl"),
        Some(&s.t("settings-etl-sub")),
    );
    let list = tool_etl::project::list(s);
    let list_w = (ui.available_width() * 0.4).clamp(320.0, 460.0);
    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            ui.set_min_width(320.0);
            ui.set_width(list_w);
            form::section(ui, theme, &s.t("settings-etl-projects"), |ui| {
                if form::primary_button(
                    ui,
                    theme,
                    &format!("{} {}", hs_ui::icons::ph::PLUS, s.t("etl-add")),
                )
                .clicked()
                {
                    state.etl_selected = None;
                    state.etl_draft = Some(hs_core::projects::ProjectEntry::default());
                    state.conn_draft = None;
                    state.conn_selected = None;
                    state.focus_form = true;
                }
                ui.add_space(form::ROW_GAP);
                let rows: Vec<(String, String, String)> = list
                    .read()
                    .all()
                    .iter()
                    .map(|p| (p.id.clone(), p.label(), p.root.display().to_string()))
                    .collect();
                if rows.is_empty() {
                    form::hint(ui, theme, &s.t("etl-none"));
                }
                let mark = hs_ui::icons::conn_icon("hop", "");
                let mut reorder = hs_ui::reorder::Reorder::new("etl-settings-reorder");
                let mut pick: Option<String> = None;
                for (i, (id, name, path)) in rows.iter().enumerate() {
                    let selected = state.etl_selected.as_deref() == Some(id.as_str());
                    reorder.row(ui, i, |ui| {
                        if form::conn_list_row(ui, theme, selected, mark, name, Some(path))
                            .clicked()
                        {
                            pick = Some(id.clone());
                        }
                    });
                }
                if let Some((from, to)) = reorder.finish(ui, theme.accent)
                    && let Err(e) = list.write().reorder(from, to)
                {
                    effects.push(SettingsEffect::Toast(
                        hs_core::tool::ToastLevel::Error,
                        e.to_string(),
                    ));
                }
                if let Some(id) = pick {
                    state.etl_draft = list.read().by_id(&id).cloned();
                    state.etl_selected = Some(id);
                    state.conn_draft = None;
                    state.conn_selected = None;
                }
            });
            etl_servers(ui, theme, s, state, effects);
        });
        ui.add_space(12.0);
        ui.vertical(|ui| {
            let server = state
                .conn_draft
                .as_ref()
                .is_some_and(|(d, _)| hs_core::connections::is_etl_kind(&d.kind));
            if server {
                conn_detail(ui, theme, s, state, effects);
            } else if state.etl_draft.is_some() {
                etl_detail(ui, theme, s, state, effects);
            } else {
                form::note(
                    ui,
                    theme,
                    hs_ui::icons::INFO,
                    &s.t("settings-etl-select-hint"),
                );
            }
        });
    });
    ui.add_space(12.0);
    let mut changed = false;
    form::section(ui, theme, &s.t("settings-etl-limits"), |ui| {
        let mut st = s.settings.write();
        let d = &mut st.etl;
        form::field_grid(ui, "etl-limits", |ui| {
            form::label(ui, &s.t("settings-etl-max-file"));
            changed |= ui
                .add(hs_ui::scroll::Wheel(
                    egui::DragValue::new(&mut d.max_file_mb)
                        .range(1..=256)
                        .suffix(" MB"),
                ))
                .changed();
            ui.end_row();
            form::label(ui, &s.t("settings-etl-max-nodes"));
            changed |= ui
                .add(hs_ui::scroll::Wheel(
                    egui::DragValue::new(&mut d.max_nodes).range(100..=20_000),
                ))
                .changed();
            ui.end_row();
            form::row_hint(ui, theme, &s.t("settings-etl-limits-hint"));
        });
    });
    if changed {
        effects.push(SettingsEffect::SettingsChanged);
    }
}

/// Settings → ETL's Hop Servers (docs/tools/etl.md §4.9.1): the saved
/// `hop-server` connections under the projects. A server's form is the
/// shared connection form, drawn in the page's right column.
fn etl_servers(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    state: &mut SettingsState,
    effects: &mut Vec<SettingsEffect>,
) {
    use hs_core::connections::ETL_KINDS;
    form::section(ui, theme, &s.t("settings-etl-servers"), |ui| {
        if form::primary_button(
            ui,
            theme,
            &format!("{} {}", hs_ui::icons::ph::PLUS, s.t("etl-server-add")),
        )
        .clicked()
        {
            state.etl_selected = None;
            state.etl_draft = None;
            state.open_kind_draft(ETL_KINDS[0]);
            state.focus_form = true;
        }
        ui.add_space(form::ROW_GAP);
        let servers: Vec<(String, String, String, String)> = s
            .connections
            .read()
            .of_etl_kinds()
            .map(|c| {
                let f = tool_etl::server::profile::HopFields::from_table(&c.fields);
                (
                    c.id.clone(),
                    c.kind.clone(),
                    c.name.clone(),
                    tool_etl::server::profile::short(&f.url),
                )
            })
            .collect();
        if servers.is_empty() {
            form::hint(ui, theme, &s.t("etl-server-none"));
        }
        let mut reorder = hs_ui::reorder::Reorder::new("etl-servers-settings-reorder");
        let mut pick: Option<String> = None;
        for (i, (id, kind, name, address)) in servers.iter().enumerate() {
            let selected = state.conn_selected.as_deref() == Some(id.as_str());
            reorder.row(ui, i, |ui| {
                if form::conn_list_row(
                    ui,
                    theme,
                    selected,
                    hs_ui::icons::conn_icon(kind, ""),
                    name,
                    Some(address),
                )
                .clicked()
                {
                    pick = Some(id.clone());
                }
            });
        }
        if let Some((from, to)) = reorder.finish(ui, theme.accent)
            && let Err(e) = s.connections.write().reorder(ETL_KINDS, from, to)
        {
            effects.push(SettingsEffect::Toast(
                hs_core::tool::ToastLevel::Error,
                e.to_string(),
            ));
        }
        if let Some(id) = pick
            && let Some(p) = s.connections.read().by_id(&id).cloned()
        {
            state.conn_selected = Some(id);
            let text = toml::to_string_pretty(&p.fields).unwrap_or_default();
            state.conn_draft = Some((p, text));
            state.etl_draft = None;
            state.etl_selected = None;
        }
    });
}

/// One Hop project's form: its name, its folder and its environment.
fn etl_detail(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    state: &mut SettingsState,
    effects: &mut Vec<SettingsEffect>,
) {
    let Some(draft) = state.etl_draft.as_mut() else {
        return;
    };
    let list = tool_etl::project::list(s);
    let is_new = state.etl_selected.is_none();
    let (mut save, mut remove, mut close) = (false, false, false);
    let title = if draft.label().is_empty() {
        s.t("etl-add")
    } else {
        draft.label()
    };
    form::section(ui, theme, &title, |ui| {
        form::field_grid(ui, "etl-project", |ui| {
            form::label(ui, &s.t("settings-project-name"));
            let name = form::text_field(ui, &mut draft.name, &s.t("settings-project-name-hint"));
            take_focus(&mut state.focus_form, &name);
            ui.end_row();

            form::label(ui, &s.t("settings-project-root"));
            // The field leaves its Browse button room, so the row stops
            // inside the card (BUG-0069).
            form::centred_row_wrapped(ui, |ui| {
                let browse = s.t("browse");
                let w = (ui.available_width()
                    - form::button_width(ui, hs_ui::icons::ph::FOLDER_OPEN, &browse)
                    - form::BUTTON_GAP)
                    .clamp(160.0, form::FIELD_MAX_WIDTH);
                let mut path = draft.root.display().to_string();
                if form::text_field_width(ui, &mut path, &s.t("settings-etl-path-hint"), w)
                    .changed()
                {
                    draft.root = std::path::PathBuf::from(path);
                }
                if let Some(p) = hs_core::file_dialog::one(
                    "settings-etl-root",
                    form::button(ui, theme, hs_ui::icons::ph::FOLDER_OPEN, &browse).clicked(),
                    || hs_core::file_dialog::Dialog::new().pick_folder(),
                ) {
                    draft.root = p;
                }
            });
            ui.end_row();
            form::row_hint(ui, theme, &s.t("settings-etl-path-note"));

            form::label(ui, &s.t("conn-environment"));
            let envs: Vec<(String, String, form::Mark)> = s
                .environments
                .read()
                .all()
                .iter()
                .map(|e| {
                    (
                        e.id.clone(),
                        e.name.clone(),
                        crate::app::env_dropdown_mark(theme, Some(e)),
                    )
                })
                .collect();
            let cur = draft
                .environment
                .clone()
                .and_then(|id| envs.iter().find(|(i, ..)| *i == id));
            let cur_mark = cur
                .map(|(_, _, m)| m.clone())
                .unwrap_or_else(|| crate::app::env_dropdown_mark(theme, None));
            let cur = cur.map(|(_, n, _)| n.clone()).unwrap_or_else(|| "—".into());
            let grown = hs_ui::form::growing_combo(ui, egui::Id::new("etl-env"))
                .width(form::FIELD_MIN_WIDTH);
            form::mark_combo(ui, grown, cur_mark, cur, |ui| {
                if form::mark_selectable(
                    ui,
                    draft.environment.is_none(),
                    crate::app::env_dropdown_mark(theme, None),
                    "—",
                )
                .clicked()
                {
                    draft.environment = None;
                }
                for (id, name, mark) in &envs {
                    if form::mark_selectable(
                        ui,
                        draft.environment.as_deref() == Some(id.as_str()),
                        mark.clone(),
                        name,
                    )
                    .clicked()
                    {
                        draft.environment = Some(id.clone());
                    }
                }
            });
            ui.end_row();
        });
        ui.add_space(form::ROW_GAP);
        form::centred_row_wrapped(ui, |ui| {
            let can_save = !draft.root.as_os_str().is_empty();
            if ui
                .add_enabled(can_save, |ui: &mut egui::Ui| {
                    form::primary_button(
                        ui,
                        theme,
                        &format!("{} {}", hs_ui::icons::ph::FLOPPY_DISK, s.t("save")),
                    )
                })
                .clicked()
            {
                save = true;
            }
            ui.add_space(form::BUTTON_GAP);
            if !is_new {
                if form::button(ui, theme, hs_ui::icons::ph::TRASH, &s.t("delete")).clicked() {
                    remove = true;
                }
                ui.add_space(form::BUTTON_GAP);
            }
            if form::button(ui, theme, hs_ui::icons::ph::X, &s.t("cancel")).clicked() {
                close = true;
            }
        });
    });
    if save {
        let entry = draft.clone();
        let id = entry.id.clone();
        match list.write().upsert(entry) {
            Ok(()) => {
                state.etl_selected = Some(id);
                tool_etl::project::notify_changed(s);
            }
            Err(e) => effects.push(SettingsEffect::Toast(
                hs_core::tool::ToastLevel::Error,
                e.to_string(),
            )),
        }
    }
    if remove {
        state.etl_confirm_remove = state.etl_selected.clone();
    }
    if close {
        state.etl_draft = None;
        state.etl_selected = None;
    }
    // Delete asks first; it removes the entry from the list and nothing
    // from the disk (CR-0067).
    if let Some(id) = state.etl_confirm_remove.clone() {
        let name = list
            .read()
            .by_id(&id)
            .map(|p| p.label())
            .unwrap_or_default();
        match hs_ui::dialog::confirm(
            ui.ctx(),
            theme,
            "settings-etl-delete",
            &s.t("etl-delete-title"),
            &s.i18n.t_args("etl-delete-body", &[("name", &name)]),
            &s.t("delete"),
            &s.t("cancel"),
            true,
        ) {
            hs_ui::dialog::DialogResult::Ok => {
                state.etl_confirm_remove = None;
                match list.write().remove(&id) {
                    Ok(()) => {
                        state.etl_draft = None;
                        state.etl_selected = None;
                        tool_etl::recent::forget_project(s, &id);
                        tool_etl::project::notify_changed(s);
                        effects.push(SettingsEffect::CloseTabsShowing(tool_etl::project_uri(&id)));
                    }
                    Err(e) => effects.push(SettingsEffect::Toast(
                        hs_core::tool::ToastLevel::Error,
                        e.to_string(),
                    )),
                }
            }
            hs_ui::dialog::DialogResult::Cancel => state.etl_confirm_remove = None,
            hs_ui::dialog::DialogResult::Open => {}
        }
    }
}

fn connections(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    state: &mut SettingsState,
    effects: &mut Vec<SettingsEffect>,
) {
    form::page_title(
        ui,
        theme,
        &s.t("settings-connections"),
        Some(&s.t("settings-connections-sub")),
    );
    // The list on the left and the whole form on the right. The form's
    // sections must be stacked inside a vertical of their own: drawn
    // straight into this horizontal layout, Details and the kind-specific
    // section became two columns side by side.
    let list_width = 260.0;
    let right_width = (ui.available_width() - list_width - 16.0).max(340.0);
    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            ui.set_width(list_width);
            form::section(ui, theme, &s.t("settings-connections"), |ui| {
                if form::primary_button(
                    ui,
                    theme,
                    &format!("{} {}", hs_ui::icons::TAB_NEW, s.t("conn-new")),
                )
                .clicked()
                {
                    let c = ConnectionProfile {
                        name: "new".into(),
                        kind: "db".into(),
                        ..Default::default()
                    };
                    state.conn_selected = Some(c.id.clone());
                    state.conn_draft = Some((c, String::new()));
                }
                // The engine travels with the kind: a `db` profile's
                // icon is PostgreSQL's or MySQL's, not a generic plug.
                let conns: Vec<(String, String, String, hs_ui::icons::ConnIcon)> = s
                    .connections
                    .read()
                    .all()
                    .iter()
                    .map(|c| {
                        // Reads the engine for a database and the
                        // detected OS for an SSH host, so this list
                        // agrees with the activity sidebars.
                        let icon = hs_ui::icons::profile_conn_icon(c);
                        (c.id.clone(), c.kind.clone(), c.name.clone(), icon)
                    })
                    .collect();
                if conns.is_empty() {
                    form::hint(ui, theme, &s.t("conn-none"));
                }
                // The whole list, every kind together: dragging here is the
                // order the tools' own sidebars inherit.
                let mut reorder = hs_ui::reorder::Reorder::new("conn-list-reorder");
                let mut pick: Option<String> = None;
                for (i, (id, kind, name, icon)) in conns.iter().enumerate() {
                    let selected = state.conn_selected.as_deref() == Some(id.as_str());
                    reorder.row(ui, i, |ui| {
                        if form::conn_list_row(
                            ui,
                            theme,
                            selected,
                            *icon,
                            name,
                            Some(hs_core::connections::kind_label(kind)),
                        )
                        .clicked()
                        {
                            pick = Some(id.clone());
                        }
                    });
                }
                if let Some((from, to)) = reorder.finish(ui, theme.accent)
                    && let Err(e) = s.connections.write().reorder(&[], from, to)
                {
                    effects.push(SettingsEffect::Toast(
                        hs_core::tool::ToastLevel::Error,
                        e.to_string(),
                    ));
                }
                if let Some(id) = pick {
                    state.conn_selected = Some(id.clone());
                    if let Some(c) = s.connections.read().by_id(&id) {
                        let fields = toml::to_string_pretty(&c.fields).unwrap_or_default();
                        state.conn_draft = Some((c.clone(), fields));
                    }
                }
            });
        });
        ui.add_space(12.0);
        ui.vertical(|ui| {
            ui.set_width(right_width);
            conn_detail(ui, theme, s, state, effects);
        });
    });
}

/// The connection detail column: the shared form for one profile, with
/// its kind-specific section, Save, Test and Delete.
///
/// Extracted from `connections()` so Settings -> Containers can show the
/// same form for a container host (ADR-026). Duplicating a form that
/// moves secrets into the vault would be the worst thing in this file to
/// have two copies of.
/// Save the open draft: move its typed secrets into the vault, write the
/// profile, and un-hide the activity it belongs to.
///
/// A function rather than the body of the Save button, because Connect
/// saves too: what it opens has to be what is on disk, not a draft the
/// user never wrote. `false` means nothing was saved and the caller must
/// not act as though it was.
fn save_draft(
    s: &Services,
    draft: &mut ConnectionProfile,
    fields_text: &str,
    effects: &mut Vec<SettingsEffect>,
) -> bool {
    let is_ssh = draft.kind == "ssh";
    let is_s3 = draft.kind == "s3";
    let is_db = draft.kind == "db";
    let is_container = hs_core::connections::is_container_kind(&draft.kind);
    let mut saved = false;
    let is_http_store = matches!(draft.kind.as_str(), "webdav" | "nexus");
    let is_redis = draft.kind == "redis";
    let is_nosql = matches!(
        draft.kind.as_str(),
        "mongodb" | "couchdb" | "qdrant" | "cassandra" | "dynamodb"
    );
    let is_queue = hs_core::connections::is_queue_kind(&draft.kind);
    let is_automation = hs_core::connections::is_automation_kind(&draft.kind);
    let is_tracker = hs_core::connections::is_tracker_kind(&draft.kind);
    let is_idm = hs_core::connections::is_idm_kind(&draft.kind);
    let is_analytics = hs_core::connections::is_analytics_kind(&draft.kind);
    let is_email = hs_core::connections::is_email_kind(&draft.kind);
    let is_hop = hs_core::connections::is_etl_kind(&draft.kind);
    let is_elastic = draft.kind == "elasticsearch";
    let parsed = if is_ssh
        || is_s3
        || is_db
        || is_container
        || is_http_store
        || is_redis
        || is_nosql
        || is_queue
        || is_automation
        || is_tracker
        || is_idm
        || is_analytics
        || is_email
        || is_hop
        || is_elastic
    {
        // These forms write into `draft.fields` directly,
        // so the text box is a view rather than the truth.
        Ok(draft.fields.clone())
    } else {
        toml::from_str::<toml::Table>(fields_text)
    };
    match parsed {
        Ok(mut table) => {
            let mut secrets_ok = true;
            if is_ssh {
                let mut f = hs_ssh::SshFields::from_table(&table);
                secrets_ok = store_typed_secrets(
                    s,
                    &draft.name,
                    [
                        ("password", &mut f.password),
                        ("key passphrase", &mut f.key_passphrase),
                    ],
                    effects,
                );
                f.write_into(&mut table);
                draft.fields = table.clone();
            } else if is_s3 {
                let mut f = S3Fields::from_table(&table);
                secrets_ok = store_typed_secrets(
                    s,
                    &draft.name,
                    [
                        ("secret key", &mut f.secret_key),
                        ("session token", &mut f.session_token),
                    ],
                    effects,
                );
                f.write_into(&mut table);
                draft.fields = table.clone();
            } else if is_db {
                let mut f = DbFields::from_table(&table);
                secrets_ok =
                    store_typed_secrets(s, &draft.name, [("password", &mut f.password)], effects);
                f.write_into(&mut table);
                draft.fields = table.clone();
            } else if draft.kind == "webdav" {
                let mut f = hs_core::objstore::http_profile::WebdavFields::from_table(&table);
                secrets_ok =
                    store_typed_secrets(s, &draft.name, [("password", &mut f.password)], effects);
                f.write_into(&mut table);
                draft.fields = table.clone();
            } else if draft.kind == "nexus" {
                let mut f = hs_core::objstore::http_profile::NexusFields::from_table(&table);
                secrets_ok =
                    store_typed_secrets(s, &draft.name, [("password", &mut f.password)], effects);
                f.write_into(&mut table);
                draft.fields = table.clone();
            } else if is_container {
                // Every sensitive field at once, from the
                // one list that knows which they are, so a
                // field added later cannot be forgotten
                // here and written in the clear.
                let mut f = hs_container::profile::ContainerFields::from_table(&table);
                secrets_ok = store_typed_secrets(s, &draft.name, f.secret_fields(), effects);
                f.write_into(&mut table);
                draft.fields = table.clone();
            } else if is_redis {
                // Redis and the NoSQL stores had no branch here, so a
                // password typed into their forms reached the profile as
                // typed (found 2026-10-30 while adding API keys).
                let mut f = tool_redis::profile::RedisFields::from_table(&table);
                secrets_ok =
                    store_typed_secrets(s, &draft.name, [("password", &mut f.password)], effects);
                f.write_into(&mut table);
                draft.fields = table.clone();
            } else if is_automation {
                let mut f =
                    tool_automation::profile::AutomationFields::from_table(&draft.kind, &table);
                secrets_ok =
                    store_typed_secrets(s, &draft.name, f.credential.secret_fields(), effects);
                f.write_into(&mut table);
                draft.fields = table.clone();
            } else if is_tracker {
                let mut f = tool_tracker::profile::TrackerFields::from_table(&draft.kind, &table);
                secrets_ok =
                    store_typed_secrets(s, &draft.name, f.credential.secret_fields(), effects);
                f.write_into(&mut table);
                draft.fields = table.clone();
            } else if is_idm {
                let mut f = tool_idm::profile::IdmFields::from_table(&draft.kind, &table);
                let [main] = f.credential.secret_fields();
                // The Version Lookup account's secret too (CR-0099).
                secrets_ok = store_typed_secrets(
                    s,
                    &draft.name,
                    [
                        main,
                        ("version lookup secret", &mut f.lookup_credential.secret),
                    ],
                    effects,
                );
                f.write_into(&mut table);
                draft.fields = table.clone();
            } else if is_email {
                let mut f = tool_email::profile::EmailFields::from_table(&draft.kind, &table);
                secrets_ok =
                    store_typed_secrets(s, &draft.name, f.credential.secret_fields(), effects);
                f.write_into(&mut table);
                draft.fields = table.clone();
            } else if is_hop {
                let mut f = tool_etl::server::profile::HopFields::from_table(&table);
                // A sign-in typed into the URL would be written to the
                // profile as it is, in plain text: nothing is saved.
                if f.address_has_sign_in() {
                    effects.push(SettingsEffect::Toast(
                        hs_core::tool::ToastLevel::Warning,
                        s.t("conn-elastic-url-sign-in"),
                    ));
                    return false;
                }
                secrets_ok =
                    store_typed_secrets(s, &draft.name, f.credential.secret_fields(), effects);
                f.write_into(&mut table);
                draft.fields = table.clone();
            } else if is_analytics {
                let mut f =
                    tool_analytics::profile::AnalyticsFields::from_table(&draft.kind, &table);
                secrets_ok = store_typed_secrets(s, &draft.name, f.secret_fields(), effects);
                f.write_into(&mut table);
                draft.fields = table.clone();
            } else if is_queue {
                let mut f = tool_queue::profile::QueueFields::from_table(&draft.kind, &table);
                secrets_ok = store_typed_secrets(s, &draft.name, f.secret_fields(), effects);
                f.write_into(&mut table);
                draft.fields = table.clone();
            } else if is_nosql {
                let mut f = tool_nosql::profile::NoSqlFields::from_table(&draft.kind, &table);
                // An Address Translation row that does not parse is said
                // under the table; nothing is saved until it does.
                if draft.kind == "cassandra" && !translation_problem_lines(s, &f).is_empty() {
                    effects.push(SettingsEffect::Toast(
                        hs_core::tool::ToastLevel::Warning,
                        s.t("conn-cql-translation-fix"),
                    ));
                    return false;
                }
                secrets_ok = store_typed_secrets(
                    s,
                    &draft.name,
                    [
                        ("password", &mut f.password),
                        ("API key", &mut f.api_key),
                        ("session token", &mut f.session_token),
                    ],
                    effects,
                );
                f.write_into(&mut table);
                draft.fields = table.clone();
            } else if is_elastic {
                let mut f = hs_core::elastic::ElasticFields::from_table(&table);
                // A sign-in typed into an address would be written to the
                // profile as it is, in plain text: nothing is saved.
                if f.address_has_sign_in() {
                    effects.push(SettingsEffect::Toast(
                        hs_core::tool::ToastLevel::Warning,
                        s.t("conn-elastic-url-sign-in"),
                    ));
                    return false;
                }
                secrets_ok = store_typed_secrets(s, &draft.name, f.secret_fields(), effects);
                f.write_into(&mut table);
                draft.fields = table.clone();
            }
            if !secrets_ok {
                // Never write a typed secret to disk.
                return false;
            }
            let mut c = draft.clone();
            c.fields = table;
            // A connection for a tool whose rail entry is
            // hidden would otherwise have nowhere to open.
            let tool = crate::launcher::tool_for_kind(&c.kind);
            match s.connections.write().upsert(c) {
                Ok(()) => {
                    if let Some(tool) = tool {
                        let appearance = s.settings.read().appearance.clone();
                        let mut ws = s.workspace.write();
                        let prefs = ws.meta.rail_prefs_mut(&appearance);
                        let before = prefs.hidden.len();
                        prefs.hidden.retain(|h| h != tool);
                        if prefs.hidden.len() != before {
                            let _ = ws.save_meta();
                        }
                    }
                    saved = true;
                    effects.push(SettingsEffect::ConnectionsChanged);
                }
                Err(e) => effects.push(SettingsEffect::Toast(
                    hs_core::tool::ToastLevel::Error,
                    e.to_string(),
                )),
            }
        }
        Err(e) => effects.push(SettingsEffect::Toast(
            hs_core::tool::ToastLevel::Error,
            s.i18n
                .t_args("conn-toml-error", &[("error", &e.to_string())]),
        )),
    }
    saved
}

/// The Use Saved Credential dropdown (FEAT-0125): every other saved
/// credential held in the vault, by name, user and kind - never its
/// secret. Read only while the list is open, not every frame. A token or
/// an API key is offered only to a `kind` that takes it as one
/// (`credentials::offered`), and its row says which it is.
fn reuse_credential_pick(
    ui: &mut egui::Ui,
    s: &Services,
    own_id: &str,
    kind: &str,
) -> Option<crate::credentials::Row> {
    use crate::credentials::Password;
    let mut picked = None;
    // The list is as long as the connections saved so far (BUG-0170).
    form::growing_combo(ui, egui::Id::new("conn-reuse-credential"))
        .width(form::FIELD_MIN_WIDTH)
        .selected_text(s.t("conn-reuse-credential-pick"))
        .show_ui(ui, |ui| {
            let rows: Vec<_> = crate::credentials::rows(s)
                .into_iter()
                .filter(|r| r.id != own_id && matches!(r.password, Password::Vault(_)))
                .filter(|r| crate::credentials::offered(r, kind))
                .collect();
            if rows.is_empty() {
                ui.label(s.t("conn-reuse-credential-none"));
            }
            for r in rows {
                let mut kind = credential_type(s, &r);
                match r.auth.as_str() {
                    "token" => kind = format!("{kind} · {}", s.t("conn-queue-auth-token")),
                    "api-key" => kind = format!("{kind} · {}", s.t("conn-queue-auth-api-key")),
                    _ => {}
                }
                let label = if r.user.is_empty() {
                    format!("{} · {kind}", r.name)
                } else {
                    format!("{} · {} · {kind}", r.name, r.user)
                };
                if form::selectable_label(ui, false, label).clicked() {
                    picked = Some(r);
                }
            }
        });
    picked
}

/// Copy `from`'s user and secret into `draft`: the secret as a new vault
/// entry of its own, so editing or deleting either connection later
/// leaves the other's alone (FEAT-0125).
pub(crate) fn reuse_credential(
    s: &Services,
    draft: &mut ConnectionProfile,
    from: &crate::credentials::Row,
    effects: &mut Vec<SettingsEffect>,
) {
    use crate::credentials::Password;
    use hs_core::tool::ToastLevel;
    let Password::Vault(source) = &from.password else {
        return;
    };
    if s.secrets.is_locked() {
        effects.push(SettingsEffect::Toast(
            ToastLevel::Warning,
            s.t("settings-vault-unlock-first"),
        ));
        return;
    }
    let copied = s.secrets.get(source).and_then(|value| {
        s.secrets
            .create(&format!("{}: password", draft.name), &value)
    });
    match copied {
        Ok(new) => {
            crate::credentials::apply(draft, &from.auth, &from.user, &new.to_string_ref());
            effects.push(SettingsEffect::Toast(
                ToastLevel::Info,
                s.i18n
                    .t_args("conn-reuse-credential-done", &[("name", &from.name)]),
            ));
        }
        Err(e) => effects.push(SettingsEffect::Toast(ToastLevel::Error, e.to_string())),
    }
}

fn conn_detail(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    state: &mut SettingsState,
    effects: &mut Vec<SettingsEffect>,
) {
    let Some((draft, fields_text)) = &mut state.conn_draft else {
        form::note(ui, theme, hs_ui::icons::INFO, &s.t("conn-select-hint"));
        return;
    };
    let mut reused: Option<crate::credentials::Row> = None;
    form::section(ui, theme, &s.t("conn-section-details"), |ui| {
        form::field_grid(ui, "conn-form", |ui| {
            form::label(ui, &s.t("conn-name"));
            let name = form::text_field(ui, &mut draft.name, &s.t("conn-name"));
            take_focus(&mut state.focus_form, &name);
            ui.end_row();
            form::label(ui, &s.t("conn-kind"));
            // A container, queue, automation or tracker profile chooses
            // among its own page's kinds only (CR-0044).
            let (family, own_page) = kind_family(&draft.kind);
            let before = draft.kind.clone();
            let grown = hs_ui::form::growing_combo(ui, egui::Id::new("conn-kind"))
                .width(form::FIELD_MIN_WIDTH);
            form::mark_combo(
                ui,
                grown,
                form::Mark::conn(hs_ui::icons::conn_icon(&draft.kind, ""), theme),
                hs_core::connections::kind_label(&draft.kind).to_string(),
                |ui| {
                    for k in family {
                        form::mark_selectable_value(
                            ui,
                            &mut draft.kind,
                            (*k).to_string(),
                            form::Mark::conn(hs_ui::icons::conn_icon(k, ""), theme),
                            hs_core::connections::kind_label(k),
                        );
                    }
                },
            );
            // The Kind field is how a new one is chosen there, so a new
            // profile takes the chosen kind's defaults, and its name when
            // it still has the old kind's.
            if own_page && draft.kind != before && s.connections.read().by_id(&draft.id).is_none() {
                let fresh = new_kind_draft(&draft.kind);
                if draft.name == new_kind_draft(&before).name {
                    draft.name = fresh.name;
                }
                *fields_text = toml::to_string_pretty(&fresh.fields).unwrap_or_default();
                draft.fields = fresh.fields;
            }
            ui.end_row();
            form::label(ui, &s.t("conn-folder"));
            form::text_field(ui, &mut draft.folder, &s.t("conn-folder-hint"));
            ui.end_row();
            form::label(ui, &s.t("conn-tags"));
            let mut tags = draft.tags.join(", ");
            if form::text_field(ui, &mut tags, &s.t("conn-tags-hint")).changed() {
                draft.tags = tags
                    .split(',')
                    .map(|t| t.trim().to_string())
                    .filter(|t| !t.is_empty())
                    .collect();
            }
            ui.end_row();
            form::label(ui, &s.t("conn-environment"));
            let envs: Vec<(String, String, form::Mark)> = s
                .environments
                .read()
                .all()
                .iter()
                .map(|e| {
                    (
                        e.id.clone(),
                        e.name.clone(),
                        crate::app::env_dropdown_mark(theme, Some(e)),
                    )
                })
                .collect();
            let cur = draft
                .environment
                .clone()
                .and_then(|id| envs.iter().find(|(i, ..)| *i == id));
            let cur_mark = cur
                .map(|(_, _, m)| m.clone())
                .unwrap_or_else(|| crate::app::env_dropdown_mark(theme, None));
            let cur = cur.map(|(_, n, _)| n.clone()).unwrap_or_else(|| "—".into());
            let grown = hs_ui::form::growing_combo(ui, egui::Id::new("conn-env"))
                .width(form::FIELD_MIN_WIDTH);
            form::mark_combo(ui, grown, cur_mark, cur, |ui| {
                if form::mark_selectable(
                    ui,
                    draft.environment.is_none(),
                    crate::app::env_dropdown_mark(theme, None),
                    "—",
                )
                .clicked()
                {
                    draft.environment = None;
                }
                for (id, name, mark) in &envs {
                    if form::mark_selectable(
                        ui,
                        draft.environment.as_deref() == Some(id.as_str()),
                        mark.clone(),
                        name,
                    )
                    .clicked()
                    {
                        draft.environment = Some(id.clone());
                    }
                }
            });
            ui.end_row();
            form::label(ui, "");
            ui.checkbox(&mut draft.read_only, s.t("conn-read-only"));
            ui.end_row();
            if crate::credentials::accepts(&draft.kind) {
                form::label(ui, &s.t("conn-reuse-credential"));
                reused = reuse_credential_pick(ui, s, &draft.id, &draft.kind);
                ui.end_row();
                form::row_hint(ui, theme, &s.t("conn-reuse-credential-hint"));
            }
        });
    });
    if let Some(from) = reused {
        reuse_credential(s, draft, &from, effects);
    }
    let is_ssh = draft.kind == "ssh";
    let is_s3 = draft.kind == "s3";
    let is_db = draft.kind == "db";
    let is_redis = hs_core::connections::is_redis_kind(&draft.kind);
    if is_ssh {
        ssh_form(ui, theme, s, draft, fields_text, effects);
    } else if is_s3 {
        s3_form(ui, theme, s, draft, fields_text);
    } else if is_db {
        db_form(ui, theme, s, draft, fields_text);
    } else if is_redis {
        redis_form(ui, theme, s, draft, fields_text);
    } else if draft.kind == "webdav" {
        webdav_form(ui, theme, s, draft, fields_text);
    } else if draft.kind == "nexus" {
        nexus_form(ui, theme, s, draft, fields_text);
    } else if matches!(
        draft.kind.as_str(),
        "mongodb" | "couchdb" | "qdrant" | "cassandra"
    ) {
        // What the last Test Connection of this profile listed (a
        // Cassandra cluster's keyspaces and datacenters), for its pickers.
        let lists = state
            .conn_test
            .as_ref()
            .filter(|t| t.profile_id == draft.id)
            .map(|t| t.server_lists())
            .unwrap_or_default();
        nosql_form(ui, theme, s, &lists, draft, fields_text);
    } else if draft.kind == "dynamodb" {
        dynamo_form(ui, theme, s, draft, fields_text);
    } else if hs_core::connections::is_container_kind(&draft.kind) {
        container_form(ui, theme, s, draft, fields_text);
    } else if hs_core::connections::is_queue_kind(&draft.kind) {
        queue_form(ui, theme, s, draft, fields_text);
    } else if hs_core::connections::is_automation_kind(&draft.kind) {
        automation_form(ui, theme, s, draft, fields_text);
    } else if hs_core::connections::is_tracker_kind(&draft.kind) {
        tracker_form(ui, theme, s, draft, fields_text);
    } else if hs_core::connections::is_idm_kind(&draft.kind) {
        // The realms the last Test Connection of this profile read, for
        // the Auth Realm and Default Realm pickers.
        let realms = state
            .conn_test
            .as_ref()
            .filter(|t| t.profile_id == draft.id)
            .map(|t| t.realms())
            .unwrap_or_default();
        idm_form(ui, theme, s, &realms, draft, fields_text);
    } else if hs_core::connections::is_analytics_kind(&draft.kind) {
        analytics_form(ui, theme, s, draft, fields_text);
    } else if hs_core::connections::is_email_kind(&draft.kind) {
        email_form(ui, theme, s, draft, fields_text);
    } else if hs_core::connections::is_etl_kind(&draft.kind) {
        hop_form(ui, theme, s, draft, fields_text);
    } else if draft.kind == "elasticsearch" {
        elastic_form(ui, theme, s, draft, fields_text);
    } else {
        form::section(ui, theme, &s.t("conn-fields"), |ui| {
            form::code_field(ui, fields_text, 8);
            form::hint(ui, theme, &s.t("conn-fields-hint"));
        });
    }
    // Testing is offered between Save and Delete: try it, read the
    // answer, then decide whether to keep the profile.
    let mut start_test = false;
    let mut do_save = false;
    let mut do_connect = false;
    let mut close = false;
    form::centred_row_wrapped(ui, |ui| {
        if form::primary_button(
            ui,
            theme,
            &format!("{} {}", hs_ui::icons::ph::FLOPPY_DISK, s.t("save")),
        )
        .clicked()
        {
            do_save = true;
        }
        if form::button(ui, theme, hs_ui::icons::ph::X, &s.t("close")).clicked() {
            close = true;
        }

        // A kind with no driver has nothing to open, so the button
        // is there but says why it cannot do anything.
        let can_test = crate::conn_test::testable(&draft.kind);
        let busy = state
            .conn_test
            .as_ref()
            .is_some_and(|t| t.profile_id == draft.id && t.running());
        let label = if busy {
            s.t("conn-test-running")
        } else {
            s.t("conn-test")
        };
        if ui
            .add_enabled(can_test && !busy, |ui: &mut egui::Ui| {
                form::button(ui, theme, hs_ui::icons::ph::PLUGS, &label)
            })
            .tip_disabled(if can_test {
                s.t("conn-test-running")
            } else {
                s.t("conn-test-not-testable")
            })
            .clicked()
        {
            start_test = true;
        }
        // Connect saves first and then opens the activity's tab, so what
        // opens is the profile on the form rather than a stale copy of it.
        let can_open = crate::launcher::tool_for_kind(&draft.kind).is_some();
        if ui
            .add_enabled(can_open, |ui: &mut egui::Ui| {
                form::button(ui, theme, hs_ui::icons::ph::PLUG, &s.t("conn-connect"))
            })
            .tip(s.t("conn-connect-tip"))
            .tip_disabled(s.t("conn-connect-not-openable"))
            .clicked()
        {
            do_connect = true;
        }
        if form::danger_button(
            ui,
            theme,
            &format!("{} {}", hs_ui::icons::ph::TRASH, s.t("delete")),
        )
        .clicked()
        {
            state.confirm_delete = Some((draft.id.clone(), draft.name.clone(), false));
        }
    });
    if do_save || do_connect {
        // Decided before the save puts it in the store.
        let is_new = s.connections.read().by_id(&draft.id).is_none();
        let saved = save_draft(s, draft, fields_text, effects);
        // A profile just added opens in its activity, as Connect does,
        // and the form closes behind it (FEAT-0093).
        if saved
            && (do_connect || is_new)
            && let Some(tool) = crate::launcher::tool_for_kind(&draft.kind)
        {
            effects.push(SettingsEffect::OpenConnection {
                tool: tool.to_string(),
                id: draft.id.clone(),
            });
        }
        close |= saved && is_new;
    }
    if close {
        state.conn_draft = None;
        state.conn_selected = None;
        return;
    }
    if let Some(test) = &state.conn_test
        && test.profile_id == draft.id
    {
        match test.outcome() {
            crate::conn_test::Outcome::Running => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.colored_label(theme.text_muted, s.t("conn-test-running"));
                });
            }
            crate::conn_test::Outcome::Ok(detail) => {
                let text = if detail.is_empty() {
                    s.t("conn-test-ok")
                } else {
                    s.i18n.t_args("conn-test-ok-detail", &[("detail", &detail)])
                };
                ui.colored_label(theme.success, format!("{} {text}", hs_ui::icons::CHECK));
            }
            crate::conn_test::Outcome::Failed(e) => {
                // A driver's own words, in sentence case like every hint.
                ui.colored_label(
                    theme.error,
                    format!("{} {}", hs_ui::icons::WARNING, hs_core::fmt::sentence(&e)),
                );
                // A Cassandra node advertised at an address this machine
                // does not reach: Add a Translation puts a row from it to
                // the first contact point in the form, to check and save
                // (FEAT-0175).
                if draft.kind == "cassandra" {
                    for addr in tool_nosql::cassandra::advertised_addresses(&e) {
                        ui.add_space(form::ROW_GAP);
                        if form::button(
                            ui,
                            theme,
                            hs_ui::icons::ph::ARROWS_LEFT_RIGHT,
                            &s.i18n
                                .t_args("conn-cql-translation-add-for", &[("address", &addr)]),
                        )
                        .clicked()
                        {
                            add_translation_to_draft(draft, &addr);
                        }
                    }
                }
            }
            crate::conn_test::Outcome::UnknownHostKey(fingerprint) => {
                ui.colored_label(
                    theme.warning,
                    s.i18n
                        .t_args("conn-test-host-key", &[("fingerprint", &fingerprint)]),
                );
            }
            crate::conn_test::Outcome::NotTestable => {
                form::hint(ui, theme, &s.t("conn-test-not-testable"));
            }
            // Nothing was tried: say what is missing, not what a
            // driver would have said.
            crate::conn_test::Outcome::VaultLocked => {
                ui.colored_label(theme.warning, s.t("conn-test-vault-locked"));
            }
            crate::conn_test::Outcome::MissingVariables(names) => {
                ui.colored_label(
                    theme.warning,
                    s.i18n.t_args("conn-test-missing", &[("names", &names)]),
                );
            }
            crate::conn_test::Outcome::NoPassword => {
                ui.colored_label(theme.warning, s.t("conn-test-no-password"));
            }
            crate::conn_test::Outcome::NoKeys => {
                ui.colored_label(theme.warning, s.t("conn-test-no-keys"));
            }
            crate::conn_test::Outcome::UnknownEngine(engine) => {
                ui.colored_label(
                    theme.error,
                    s.i18n.t_args("db-unknown-engine", &[("engine", &engine)]),
                );
            }
        }
    }
    if start_test {
        let probe = test_profile(draft, fields_text);
        state.conn_test = Some(crate::conn_test::start(s, &probe));
    }
}

fn security(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    state: &mut SettingsState,
    effects: &mut Vec<SettingsEffect>,
) {
    form::page_title(
        ui,
        theme,
        &s.t("settings-security"),
        Some(&s.t("settings-security-sub")),
    );
    form::section(ui, theme, &s.t("settings-vault-status"), |ui| {
        form::centred_row(ui, |ui| {
            if s.secrets.is_locked() {
                ui.colored_label(
                    theme.warning,
                    format!("{} {}", hs_ui::icons::LOCK, s.t("settings-vault-locked")),
                );
            } else {
                ui.colored_label(
                    theme.success,
                    format!(
                        "{} {}",
                        hs_ui::icons::UNLOCK,
                        s.t("settings-vault-unlocked")
                    ),
                );
                if form::button(
                    ui,
                    theme,
                    hs_ui::icons::ph::LOCK,
                    &s.t("settings-vault-lock"),
                )
                .clicked()
                {
                    effects.push(SettingsEffect::LockVault);
                }
                if form::button(
                    ui,
                    theme,
                    hs_ui::icons::ph::KEY,
                    &s.t("settings-vault-change"),
                )
                .clicked()
                {
                    effects.push(SettingsEffect::ChangeMasterPassword);
                }
            }
        });
        form::hint(ui, theme, &s.t("settings-vault-hint"));
    });
    let mut settings = s.settings.write();
    let mut changed = false;
    form::section(ui, theme, &s.t("settings-section-timers"), |ui| {
        form::field_grid(ui, "security-timers", |ui| {
            form::label(ui, &s.t("settings-vault-relock"));
            changed |= ui
                .add(hs_ui::scroll::Wheel(
                    egui::DragValue::new(&mut settings.security.relock_after_minutes)
                        .range(0..=600),
                ))
                .changed();
            ui.end_row();
            form::label(ui, &s.t("settings-clipboard-clear"));
            changed |= ui
                .add(hs_ui::scroll::Wheel(
                    egui::DragValue::new(&mut settings.security.clear_clipboard_after_seconds)
                        .range(0..=600),
                ))
                .changed();
            ui.end_row();
            form::row_hint(ui, theme, &s.t("settings-timers-hint"));
        });
    });
    if changed {
        effects.push(SettingsEffect::SettingsChanged);
    }
    drop(settings);
    credentials_section(ui, theme, s, state, effects);
}

/// How long one revealed password stays uncovered. Short on purpose: the
/// reveal is for reading a value once, not for leaving it on the screen.
const REVEAL_SECONDS: f64 = 30.0;

fn credentials_section(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    state: &mut SettingsState,
    effects: &mut Vec<SettingsEffect>,
) {
    let now = ui.input(|i| i.time);
    if let Some((_, until)) = &state.reveal {
        if now >= *until {
            state.reveal = None;
        } else {
            // The lapse is a promise, so it cannot wait for the next
            // keystroke: ask for the frame that will cover it again.
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(250));
        }
    }
    let rows = crate::credentials::rows(s);
    // The Key column is for SSH key files and their passphrases; with no
    // such row it is an empty column pushing the actions off the right
    // edge, so it is not drawn (CR-0038).
    let show_key = rows
        .iter()
        .any(|r| !r.key.is_empty() || r.key_secret != crate::credentials::Password::None);
    // The one card that is wider than the page's others: it holds a table
    // of up to eight columns, and a card capped at the usual width made
    // it scroll sideways on a window that had the room (CR-0038).
    form::section_max(
        ui,
        theme,
        &s.t("settings-credentials"),
        f32::INFINITY,
        |ui| {
            form::hint(ui, theme, &s.t("settings-credentials-hint"));
            if rows.is_empty() {
                form::note(ui, theme, hs_ui::icons::INFO, &s.t("conn-none"));
                return;
            }
            // Username and Password share one width — the wider of the two —
            // so the two columns a reader compares line up instead of jumping
            // about with the length of each value. Every other column is left
            // to the grid, which sizes it to its own content.
            let pair_width = credentials_pair_width(ui, s, &rows, state, now);
            // Host/URL gets one width too, so its Copy buttons stand in one
            // line like the Username and Password ones (BUG-0073); a long
            // URL truncates past 360 px rather than widening the page.
            let host_width = {
                let body = egui::TextStyle::Body.resolve(ui.style());
                rows.iter()
                    .map(|r| {
                        ui.painter()
                            .layout_no_wrap(r.host.clone(), body.clone(), egui::Color32::WHITE)
                            .rect
                            .width()
                    })
                    .fold(0.0_f32, f32::max)
                    .min(360.0)
            };
            // Eight columns do not fit a narrow window, and squeezing them
            // would hide the values this page exists to show.
            egui::ScrollArea::horizontal()
                .id_salt("sec-cred-scroll")
                .show(ui, |ui| {
                    egui::Grid::new("sec-cred-grid")
                        .num_columns(if show_key { 8 } else { 7 })
                        .spacing([18.0, form::ROW_GAP])
                        .striped(true)
                        .show(ui, |ui| {
                            for key in [
                                "settings-cred-name",
                                "settings-cred-type",
                                "settings-cred-host",
                                "settings-cred-port",
                                "settings-cred-user",
                                "settings-cred-password",
                                "settings-cred-key",
                                "settings-cred-actions",
                            ] {
                                if key == "settings-cred-key" && !show_key {
                                    continue;
                                }
                                ui.label(
                                    egui::RichText::new(s.t(key))
                                        .color(theme.text_muted)
                                        .small(),
                                );
                            }
                            ui.end_row();
                            for r in &rows {
                                // Every cell on the Copy buttons' middle
                                // line: a plain label would sit at the top
                                // of a row the buttons make taller.
                                form::centred_row(ui, |ui| ui.label(&r.name));
                                form::centred_row(ui, |ui| ui.label(credential_type(s, r)));
                                cred_cell(ui, s, theme, &r.host, Some(host_width), effects);
                                form::centred_row(ui, |ui| ui.label(&r.port));
                                cred_cell(ui, s, theme, &r.user, Some(pair_width), effects);
                                secret_cell(
                                    ui,
                                    s,
                                    theme,
                                    state,
                                    r,
                                    &r.password,
                                    now,
                                    pair_width,
                                    effects,
                                );
                                // A key-auth host shows its passphrase here and
                                // keeps the file path as the tooltip; every
                                // other row shows the path (or nothing).
                                if !show_key {
                                    // No column at all; see above.
                                } else if r.key_secret == crate::credentials::Password::None {
                                    cred_cell(ui, s, theme, &r.key, None, effects);
                                } else {
                                    secret_cell(
                                        ui,
                                        s,
                                        theme,
                                        state,
                                        r,
                                        &r.key_secret,
                                        now,
                                        pair_width,
                                        effects,
                                    )
                                    .tip(if r.key.is_empty() {
                                        s.t("settings-cred-key-passphrase")
                                    } else {
                                        r.key.clone()
                                    });
                                }
                                actions_cell(ui, s, theme, state, r, now);
                                ui.end_row();
                            }
                        });
                });
        },
    );
    reveal_dialog(ui, theme, s, state, now);
    edit_secret_dialog(ui, theme, s, state, effects);
}

/// The Type column: a connection's kind, or where a credential that is
/// not a connection comes from, with its forge or provider.
fn credential_type(s: &Services, r: &crate::credentials::Row) -> String {
    let source = match r.kind.as_str() {
        "git" => s.t("settings-cred-type-git"),
        "registry" => s.t("settings-cred-type-registry"),
        "ai" => s.t("settings-cred-type-ai"),
        "api-proxy" => s.t("settings-cred-type-api-proxy"),
        "api-cert" => s.t("settings-cred-type-api-cert"),
        kind => return hs_core::connections::kind_label(kind).to_string(),
    };
    if r.detail.is_empty() {
        source
    } else {
        format!("{source} · {}", r.detail)
    }
}

/// How wide the Username and Password columns both are: whatever the
/// widest value in either needs. Measured rather than guessed, so a page of
/// short names does not leave two narrow columns beside a long one.
fn credentials_pair_width(
    ui: &egui::Ui,
    s: &Services,
    rows: &[crate::credentials::Row],
    state: &SettingsState,
    now: f64,
) -> f32 {
    use crate::credentials::Password;
    let body = egui::TextStyle::Body.resolve(ui.style());
    let mono = egui::TextStyle::Monospace.resolve(ui.style());
    let painter = ui.painter();
    let width = |text: &str, font: &egui::FontId| {
        painter
            .layout_no_wrap(text.to_string(), font.clone(), egui::Color32::WHITE)
            .rect
            .width()
    };
    let mut widest = width(&s.t("settings-cred-password"), &body);
    for r in rows {
        widest = widest.max(width(&r.user, &body));
        let revealed = state
            .reveal
            .as_ref()
            .is_some_and(|(id, until)| id == &r.id && now < *until);
        let shown = match (&r.password, revealed) {
            (Password::None, _) => "—".to_string(),
            (Password::Variable(v), _) => v.clone(),
            (Password::Plain(p), true) => p.clone(),
            (Password::Vault(_), true) => s
                .secrets
                .get(match &r.password {
                    Password::Vault(k) => k,
                    _ => unreachable!(),
                })
                .map(|v| secrecy::ExposeSecret::expose_secret(&v).to_string())
                .unwrap_or_else(|_| s.t("settings-cred-missing")),
            _ => MASK.to_string(),
        };
        widest = widest.max(width(&shown, &mono));
        // The Key column shares the same width, so a key passphrase is
        // measured too.
        let key_shown = match (&r.key_secret, revealed) {
            (Password::None, _) => String::new(),
            (Password::Variable(v), _) => v.clone(),
            (Password::Plain(p), true) => p.clone(),
            (Password::Vault(_), true) => s
                .secrets
                .get(match &r.key_secret {
                    Password::Vault(k) => k,
                    _ => unreachable!(),
                })
                .map(|v| secrecy::ExposeSecret::expose_secret(&v).to_string())
                .unwrap_or_else(|_| s.t("settings-cred-missing")),
            _ => MASK.to_string(),
        };
        if !key_shown.is_empty() {
            widest = widest.max(width(&key_shown, &mono));
        }
    }
    widest
}

/// The masked form of a stored password. Fixed width on purpose: its length
/// must say nothing about the password's.
const MASK: &str = "••••••••";

/// A plain cell: the value, and a button that copies it. `width` pins the
/// value's width when the column is one of the pair that share one.
fn cred_cell(
    ui: &mut egui::Ui,
    s: &Services,
    theme: &Theme,
    value: &str,
    width: Option<f32>,
    effects: &mut Vec<SettingsEffect>,
) -> egui::Response {
    form::centred_row(ui, |ui| {
        let show = |ui: &mut egui::Ui| {
            if value.is_empty() {
                ui.label(egui::RichText::new("—").color(theme.text_muted));
            } else {
                ui.add(egui::Label::new(value).selectable(false).truncate());
            }
        };
        match width {
            Some(w) => {
                ui.scope(|ui| {
                    ui.set_min_width(w);
                    ui.set_max_width(w);
                    show(ui);
                });
            }
            None => show(ui),
        }
        if value.is_empty() {
            return;
        }
        if form::button(ui, theme, hs_ui::icons::COPY, "")
            .tip(s.t("dt-copy"))
            .clicked()
        {
            ui.ctx().copy_text(value.to_string());
            effects.push(SettingsEffect::Toast(
                hs_core::tool::ToastLevel::Info,
                s.t("settings-cred-copied"),
            ));
        }
    })
    .response
}

#[allow(clippy::too_many_arguments)] // one cell, one argument each.
fn secret_cell(
    ui: &mut egui::Ui,
    s: &Services,
    theme: &Theme,
    state: &mut SettingsState,
    row: &crate::credentials::Row,
    secret: &crate::credentials::Password,
    now: f64,
    width: f32,
    effects: &mut Vec<SettingsEffect>,
) -> egui::Response {
    use crate::credentials::Password;
    match secret {
        Password::None => return cred_cell(ui, s, theme, "", Some(width), effects),
        // A variable names an environment value; masking it would hide
        // which one, which is the only thing worth reading here.
        Password::Variable(v) => return cred_cell(ui, s, theme, v, Some(width), effects),
        _ => {}
    }
    let revealed = state
        .reveal
        .as_ref()
        .is_some_and(|(id, until)| id == &row.id && now < *until);
    // Read the value out of the vault for this frame only; nothing keeps
    // plaintext while the page is open.
    let shown = revealed.then(|| match secret {
        // A reference the vault does not hold says so; an empty cell
        // would read as "the secret is blank".
        Password::Vault(r) => s
            .secrets
            .get(r)
            .map(|v| secrecy::ExposeSecret::expose_secret(&v).to_string())
            .map_err(|_| s.t("settings-cred-missing")),
        Password::Plain(p) => Ok(p.clone()),
        _ => Ok(String::new()),
    });
    form::centred_row(ui, |ui| {
        ui.scope(|ui| {
            ui.set_min_width(width);
            ui.set_max_width(width);
            match &shown {
                Some(Ok(v)) => {
                    ui.add(
                        egui::Label::new(egui::RichText::new(v).monospace())
                            .selectable(false)
                            .truncate(),
                    );
                }
                Some(Err(e)) => {
                    ui.colored_label(theme.error, e);
                }
                None => {
                    ui.label(
                        egui::RichText::new(MASK)
                            .monospace()
                            .color(theme.text_muted),
                    );
                }
            }
        });
        if form::button(ui, theme, hs_ui::icons::COPY, "")
            .tip(s.t("dt-copy"))
            .clicked()
        {
            match &shown {
                // Copying is a reveal by another route, so it is gated the
                // same way.
                None => {
                    state.ask = Some(Ask {
                        row: row.id.clone(),
                        edit: false,
                        typed: String::new(),
                        error: None,
                        work: None,
                    });
                }
                Some(Ok(v)) => effects.push(SettingsEffect::CopySecret(v.clone())),
                // Nothing to copy when the vault does not have it.
                Some(Err(_)) => {}
            }
        }
    })
    .response
}

/// The Action column: Reveal Secret and Edit Secret, icons only, with space
/// between them (owner's request, 2026-10-19).
fn actions_cell(
    ui: &mut egui::Ui,
    s: &Services,
    theme: &Theme,
    state: &mut SettingsState,
    row: &crate::credentials::Row,
    now: f64,
) {
    let revealed = state
        .reveal
        .as_ref()
        .is_some_and(|(id, until)| id == &row.id && now < *until);
    form::centred_row(ui, |ui| {
        let eye = if revealed {
            hs_ui::icons::EYE_SLASH
        } else {
            hs_ui::icons::EYE
        };
        if form::button(ui, theme, eye, "")
            .tip(if revealed {
                s.t("settings-cred-hide")
            } else {
                s.t("settings-cred-reveal")
            })
            .clicked()
        {
            if revealed {
                state.reveal = None;
            } else {
                state.ask = Some(Ask {
                    row: row.id.clone(),
                    edit: false,
                    typed: String::new(),
                    error: None,
                    work: None,
                });
            }
        }
        if form::button(ui, theme, hs_ui::icons::EDIT, "")
            .tip(s.t("settings-cred-edit"))
            .clicked()
        {
            state.ask = Some(Ask {
                row: row.id.clone(),
                edit: true,
                typed: String::new(),
                error: None,
                work: None,
            });
        }
    });
}

/// The value of a secret as text, for the edit dialog only: the master
/// password has just been accepted, so reading it is the point.
fn read_secret(s: &Services, secret: &crate::credentials::Password) -> String {
    use crate::credentials::Password;
    match secret {
        Password::None => String::new(),
        Password::Variable(v) => v.clone(),
        Password::Plain(p) => p.clone(),
        Password::Vault(r) => s
            .secrets
            .get(r)
            .map(|v| secrecy::ExposeSecret::expose_secret(&v).to_string())
            .unwrap_or_default(),
    }
}

/// The master-password prompt. Revealing or editing a stored secret asks for
/// it every time: the vault being unlocked is not the same as the person at
/// the keyboard being the owner.
fn reveal_dialog(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    state: &mut SettingsState,
    now: f64,
) {
    let (id, edit, unlocked, close) = {
        let Some(ask) = &mut state.ask else {
            return;
        };
        let mut close = false;
        let mut accept = false;
        // The answer to a password typed on an earlier frame.
        let mut unlocked = false;
        if let Some(done) = ask.work.as_ref().and_then(|w| w.finished()) {
            ask.work = None;
            match done {
                Ok(()) => {
                    unlocked = true;
                    close = true;
                }
                Err(_) => ask.error = Some(s.t("settings-cred-wrong-password")),
            }
        }
        let checking = ask.work.is_some();
        let modal = egui::Modal::new(egui::Id::new("hs-cred-reveal")).show(ui.ctx(), |ui| {
            ui.set_width(380.0);
            ui.heading(s.t(if ask.edit {
                "settings-cred-edit"
            } else {
                "settings-cred-reveal"
            }));
            ui.add_space(4.0);
            let hint = if ask.edit {
                "settings-cred-edit-ask-hint"
            } else {
                "settings-cred-reveal-hint"
            };
            form::hint(ui, theme, &s.t(hint));
            ui.add_space(6.0);
            let field = ui
                .add_enabled_ui(!checking, |ui| {
                    form::secret_field(
                        ui,
                        &mut ask.typed,
                        &s.t("settings-cred-master-password"),
                        340.0,
                    )
                })
                .inner;
            if field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                accept = true;
            }
            if !checking && ui.memory(|m| m.focused().is_none()) {
                field.request_focus();
            }
            if let Some(e) = &ask.error {
                ui.add_space(4.0);
                ui.colored_label(theme.error, e);
            }
            ui.add_space(10.0);
            if checking {
                // The key is being derived: say so where the buttons were.
                form::centred_row(ui, |ui| {
                    ui.spinner();
                    ui.label(s.t("vault-unlocking"));
                });
                return;
            }
            // Right-aligned with the action outermost, as every other dialog
            // in the app lays its buttons out.
            hs_ui::dialog::button_row(ui, |ui| {
                let go = if ask.edit {
                    "settings-cred-edit-go"
                } else {
                    "settings-cred-reveal-go"
                };
                if form::primary_button(
                    ui,
                    theme,
                    &format!("{} {}", hs_ui::icons::ph::CHECK, s.t(go)),
                )
                .clicked()
                {
                    accept = true;
                }
                if form::button(ui, theme, hs_ui::icons::ph::X, &s.t("cancel")).clicked() {
                    close = true;
                }
            });
        });
        // Neither Escape nor a click outside ends a check under way.
        if modal.should_close() && !checking {
            close = true;
        }
        if accept && !checking && !unlocked {
            ask.error = None;
            ask.work = Some(crate::vault_work::VaultWork::start(
                &s.runtime,
                s.secrets.clone(),
                crate::vault_work::Step::Unlock,
                secrecy::SecretString::from(ask.typed.clone()),
            ));
        }
        (ask.row.clone(), ask.edit, unlocked, close)
    };
    if unlocked {
        let row = crate::credentials::rows(s).into_iter().find(|r| r.id == id);
        if let Some(r) = row {
            if edit {
                state.edit_secret = Some(EditSecret {
                    row: r.id.clone(),
                    name: r.name.clone(),
                    password: read_secret(s, &r.password),
                    key: read_secret(s, &r.key_secret),
                    key_editable: r.key_secret != crate::credentials::Password::None,
                    error: None,
                });
                state.reveal = None;
            } else {
                state.reveal = Some((r.id.clone(), now + REVEAL_SECONDS));
            }
        }
    }
    if close {
        state.ask = None;
    }
}

/// Edit the password and key of one row. The master password has already
/// been accepted; typed text moves into the vault on Save.
fn edit_secret_dialog(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    state: &mut SettingsState,
    effects: &mut Vec<SettingsEffect>,
) {
    let Some(edit) = &mut state.edit_secret else {
        return;
    };
    let id = edit.row.clone();
    let name = edit.name.clone();
    let key_editable = edit.key_editable;
    let mut close = false;
    let mut save = false;
    let modal = egui::Modal::new(egui::Id::new("hs-cred-edit")).show(ui.ctx(), |ui| {
        ui.set_width(420.0);
        ui.heading(
            s.i18n
                .t_args("settings-cred-edit-title", &[("name", &name)]),
        );
        ui.add_space(4.0);
        form::hint(ui, theme, &s.t("settings-cred-edit-hint"));
        ui.add_space(6.0);
        form::field_grid(ui, "cred-edit-fields", |ui| {
            // A key-auth host has no password of its own; the passphrase is
            // the secret, so only that field is shown.
            if !key_editable {
                form::label(ui, &s.t("settings-cred-password"));
                form::secret_field(
                    ui,
                    &mut edit.password,
                    &s.t("settings-cred-password"),
                    320.0,
                );
                ui.end_row();
            }
            if key_editable {
                form::label(ui, &s.t("settings-cred-key-passphrase"));
                form::secret_field(
                    ui,
                    &mut edit.key,
                    &s.t("settings-cred-key-passphrase"),
                    320.0,
                );
                ui.end_row();
            }
        });
        if let Some(e) = &edit.error {
            ui.add_space(4.0);
            ui.colored_label(theme.error, e);
        }
        ui.add_space(10.0);
        hs_ui::dialog::button_row(ui, |ui| {
            if form::primary_button(
                ui,
                theme,
                &format!("{} {}", hs_ui::icons::ph::FLOPPY_DISK, s.t("save")),
            )
            .clicked()
            {
                save = true;
            }
            if form::button(ui, theme, hs_ui::icons::ph::X, &s.t("cancel")).clicked() {
                close = true;
            }
        });
    });
    if modal.should_close() {
        close = true;
    }
    if save {
        let (mut password, mut key) = (edit.password.clone(), edit.key.clone());
        if apply_secret_edit(s, &id, &mut password, &mut key, key_editable, effects) {
            effects.push(SettingsEffect::Toast(
                hs_core::tool::ToastLevel::Success,
                s.t("settings-cred-saved"),
            ));
            close = true;
        } else {
            edit.error = Some(s.t("settings-cred-save-failed"));
        }
    }
    if close {
        state.edit_secret = None;
    }
}

/// Write the edited secret into the profile and its vault. Only the field
/// the dialog showed is touched, so editing a password cannot clear a key
/// passphrase. Returns false when the vault refused the value, in which
/// case nothing is saved.
fn apply_secret_edit(
    s: &Services,
    id: &str,
    password: &mut String,
    key: &mut String,
    key_editable: bool,
    effects: &mut Vec<SettingsEffect>,
) -> bool {
    if let Some(saved) = apply_other_secret_edit(s, id, password, key, key_editable, effects) {
        return saved;
    }
    let Some(profile) = s.connections.read().by_id(id).cloned() else {
        return false;
    };
    let mut table = profile.fields.clone();
    let ok = match profile.kind.as_str() {
        "ssh" => {
            let mut f = hs_ssh::SshFields::from_table(&table);
            let ok = if key_editable {
                f.key_passphrase = std::mem::take(key);
                store_typed_secrets(
                    s,
                    &profile.name,
                    [("key passphrase", &mut f.key_passphrase)],
                    effects,
                )
            } else {
                f.password = std::mem::take(password);
                store_typed_secrets(s, &profile.name, [("password", &mut f.password)], effects)
            };
            f.write_into(&mut table);
            ok
        }
        "s3" => {
            let mut f = S3Fields::from_table(&table);
            f.secret_key = std::mem::take(password);
            let ok = store_typed_secrets(
                s,
                &profile.name,
                [("secret key", &mut f.secret_key)],
                effects,
            );
            f.write_into(&mut table);
            ok
        }
        "db" => {
            let mut f = DbFields::from_table(&table);
            f.password = std::mem::take(password);
            let ok =
                store_typed_secrets(s, &profile.name, [("password", &mut f.password)], effects);
            f.write_into(&mut table);
            ok
        }
        "redis" | "valkey" => {
            let mut f = tool_redis::profile::RedisFields::from_table(&table);
            f.password = std::mem::take(password);
            let ok =
                store_typed_secrets(s, &profile.name, [("password", &mut f.password)], effects);
            f.write_into(&mut table);
            ok
        }
        "webdav" => {
            let mut f = hs_core::objstore::http_profile::WebdavFields::from_table(&table);
            f.password = std::mem::take(password);
            let ok =
                store_typed_secrets(s, &profile.name, [("password", &mut f.password)], effects);
            f.write_into(&mut table);
            ok
        }
        "nexus" => {
            let mut f = hs_core::objstore::http_profile::NexusFields::from_table(&table);
            f.password = std::mem::take(password);
            let ok =
                store_typed_secrets(s, &profile.name, [("password", &mut f.password)], effects);
            f.write_into(&mut table);
            ok
        }
        kind if hs_core::connections::is_container_kind(kind) => {
            // The same fields the row read: a token or a registry password,
            // and a pasted kubeconfig or a TLS key held in the vault.
            let mut f = hs_container::profile::ContainerFields::from_table(&table);
            let cluster = hs_core::connections::is_cluster_kind(kind);
            if key_editable {
                let k = if cluster {
                    &mut f.kubeconfig_inline
                } else {
                    &mut f.tls_key
                };
                *k = std::mem::take(key);
            } else if cluster {
                f.token = std::mem::take(password);
            } else {
                f.registry_password = std::mem::take(password);
            }
            let ok = store_typed_secrets(s, &profile.name, f.secret_fields(), effects);
            f.write_into(&mut table);
            ok
        }
        kind if hs_core::connections::is_automation_kind(kind) => {
            let mut f = tool_automation::profile::AutomationFields::from_table(kind, &table);
            f.credential.secret = std::mem::take(password);
            let ok = store_typed_secrets(s, &profile.name, f.credential.secret_fields(), effects);
            f.write_into(&mut table);
            ok
        }
        kind if hs_core::connections::is_tracker_kind(kind) => {
            let mut f = tool_tracker::profile::TrackerFields::from_table(kind, &table);
            f.credential.secret = std::mem::take(password);
            let ok = store_typed_secrets(s, &profile.name, f.credential.secret_fields(), effects);
            f.write_into(&mut table);
            ok
        }
        kind if hs_core::connections::is_idm_kind(kind) => {
            let mut f = tool_idm::profile::IdmFields::from_table(kind, &table);
            f.credential.secret = std::mem::take(password);
            let ok = store_typed_secrets(s, &profile.name, f.credential.secret_fields(), effects);
            f.write_into(&mut table);
            ok
        }
        kind if hs_core::connections::is_email_kind(kind) => {
            let mut f = tool_email::profile::EmailFields::from_table(kind, &table);
            f.credential.secret = std::mem::take(password);
            let ok = store_typed_secrets(s, &profile.name, f.credential.secret_fields(), effects);
            f.write_into(&mut table);
            ok
        }
        kind if hs_core::connections::is_etl_kind(kind) => {
            let mut f = tool_etl::server::profile::HopFields::from_table(&table);
            f.credential.secret = std::mem::take(password);
            let ok = store_typed_secrets(s, &profile.name, f.credential.secret_fields(), effects);
            f.write_into(&mut table);
            ok
        }
        kind if hs_core::connections::is_analytics_kind(kind) => {
            let mut f = tool_analytics::profile::AnalyticsFields::from_table(kind, &table);
            f.credential.secret = std::mem::take(password);
            let ok = store_typed_secrets(s, &profile.name, f.secret_fields(), effects);
            f.write_into(&mut table);
            ok
        }
        kind if hs_core::connections::is_queue_kind(kind) => {
            let mut f = tool_queue::profile::QueueFields::from_table(kind, &table);
            f.secret = std::mem::take(password);
            let ok = store_typed_secrets(s, &profile.name, f.secret_fields(), effects);
            f.write_into(&mut table);
            ok
        }
        "mongodb" | "couchdb" | "qdrant" | "cassandra" | "dynamodb" => {
            let mut f = tool_nosql::profile::NoSqlFields::from_table(&profile.kind, &table);
            if profile.kind == "qdrant" {
                f.api_key = std::mem::take(password);
            } else {
                f.password = std::mem::take(password);
            }
            let ok = store_typed_secrets(
                s,
                &profile.name,
                [
                    ("password", &mut f.password),
                    ("API key", &mut f.api_key),
                    ("session token", &mut f.session_token),
                ],
                effects,
            );
            f.write_into(&mut table);
            ok
        }
        "elasticsearch" => {
            let mut f = hs_core::elastic::ElasticFields::from_table(&table);
            f.credential.secret = std::mem::take(password);
            let ok = store_typed_secrets(s, &profile.name, f.secret_fields(), effects);
            f.write_into(&mut table);
            ok
        }
        _ => return false,
    };
    if !ok {
        return false;
    }
    let mut updated = profile;
    updated.fields = table;
    match s.connections.write().upsert(updated) {
        Ok(()) => {
            effects.push(SettingsEffect::ConnectionsChanged);
            true
        }
        Err(e) => {
            effects.push(SettingsEffect::Toast(
                hs_core::tool::ToastLevel::Error,
                e.to_string(),
            ));
            false
        }
    }
}

/// Save an edited secret of a row that is not a connection profile: a Git
/// credential, a container registry or an AI provider. `None` when `id`
/// is a connection's, which the caller handles.
fn apply_other_secret_edit(
    s: &Services,
    id: &str,
    password: &mut String,
    key: &mut String,
    key_editable: bool,
    effects: &mut Vec<SettingsEffect>,
) -> Option<bool> {
    use crate::credentials::{AI, API_CERT, API_PROXY, GIT, REGISTRY};
    if id == API_PROXY {
        let mut value = std::mem::take(password);
        if !store_typed_secrets(s, "API Client proxy", [("password", &mut value)], effects) {
            return Some(false);
        }
        s.settings.write().api.proxy.password = value;
        effects.push(SettingsEffect::SettingsChanged);
        return Some(true);
    }
    if let Some(i) = id.strip_prefix(API_CERT) {
        let i: usize = i.parse().ok()?;
        let mut value = std::mem::take(password);
        if !store_typed_secrets(
            s,
            "API Client certificate",
            [("passphrase", &mut value)],
            effects,
        ) {
            return Some(false);
        }
        s.settings.write().api.certificates.get_mut(i)?.passphrase = value;
        effects.push(SettingsEffect::SettingsChanged);
        return Some(true);
    }
    if let Some(gid) = id.strip_prefix(GIT) {
        let mut g = s.git_credentials.read().by_id(gid).cloned()?;
        g.token = std::mem::take(password);
        let name = g.label();
        if !store_typed_secrets(s, &name, [("token", &mut g.token)], effects) {
            return Some(false);
        }
        return Some(match s.git_credentials.write().upsert(g) {
            Ok(()) => true,
            Err(e) => {
                effects.push(SettingsEffect::Toast(
                    hs_core::tool::ToastLevel::Error,
                    e.to_string(),
                ));
                false
            }
        });
    }
    let saved = if let Some(i) = id.strip_prefix(REGISTRY) {
        let i: usize = i.parse().ok()?;
        let name = s.settings.read().containers.registries.get(i)?.name.clone();
        let mut value = std::mem::take(password);
        if !store_typed_secrets(s, &name, [("registry password", &mut value)], effects) {
            return Some(false);
        }
        let mut st = s.settings.write();
        st.containers.registries.get_mut(i)?.password = value;
        true
    } else {
        // Not a connection's id either way: None for anything unknown.
        let pid = id.strip_prefix(AI)?;
        let (name, mut api_key, mut secret_key) = {
            let st = s.settings.read();
            let p = st.ai.providers.iter().find(|p| p.id == pid)?;
            (p.name.clone(), p.api_key.clone(), p.secret_key.clone())
        };
        // Only the field the dialog showed is replaced.
        if key_editable {
            secret_key = std::mem::take(key);
        } else {
            api_key = std::mem::take(password);
        }
        if !store_typed_secrets(
            s,
            &name,
            [("API key", &mut api_key), ("secret key", &mut secret_key)],
            effects,
        ) {
            return Some(false);
        }
        let mut st = s.settings.write();
        let p = st.ai.providers.iter_mut().find(|p| p.id == pid)?;
        p.api_key = api_key;
        p.secret_key = secret_key;
        true
    };
    if saved {
        effects.push(SettingsEffect::SettingsChanged);
    }
    Some(saved)
}

/// Commands the Terminal page offers when they are found on PATH:
/// `(command, display name, icon key)`.
const CLI_CANDIDATES: &[(&str, &str, &str)] = &[
    ("mysql", "MySQL CLI", "database"),
    ("psql", "PostgreSQL CLI", "database"),
    ("sqlite3", "SQLite CLI", "database"),
    ("mongosh", "MongoDB Shell", "database"),
    ("redis-cli", "Redis CLI", "database"),
    ("aws", "AWS CLI", "cloud"),
    ("kubectl", "kubectl", "cloud"),
    ("docker", "Docker", "cloud"),
    ("claude", "Claude Code", "sparkle"),
    ("opencode", "OpenCode", "sparkle"),
    ("codex", "Codex CLI", "sparkle"),
    ("gemini", "Gemini CLI", "sparkle"),
    ("aider", "Aider", "sparkle"),
    ("ollama", "Ollama", "sparkle"),
    ("kilocode", "Kilo Code", "sparkle"),
    ("cursor-agent", "Cursor CLI", "sparkle"),
    ("deepseek", "DeepSeek CLI", "sparkle"),
];

/// The Phosphor icon for a stored icon key.
fn cli_icon(key: &str) -> &'static str {
    use hs_ui::icons::ph;
    match key {
        "database" => ph::DATABASE,
        "cloud" => ph::CLOUD,
        "sparkle" => ph::SPARKLE,
        _ => ph::TERMINAL_WINDOW,
    }
}

/// A product's mark inline in a row: its logo, or its glyph in the
/// product's colour (CR-0079) - a shell, a CLI.
fn conn_mark(ui: &mut egui::Ui, theme: &Theme, icon: hs_ui::icons::ConnIcon) {
    let size = egui::vec2(16.0, 16.0);
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    match icon.image {
        Some(uri) => egui::Image::from_uri(uri)
            .fit_to_exact_size(size)
            .paint_at(ui, rect),
        None => {
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                icon.glyph,
                egui::FontId::proportional(15.0),
                icon.glyph_colour(theme, theme.text_muted),
            );
        }
    }
}

fn cli_icon_label(key: &str, s: &Services) -> String {
    let text = match key {
        "database" => s.t("settings-terminal-icon-database"),
        "cloud" => s.t("settings-terminal-icon-cloud"),
        "sparkle" => s.t("settings-terminal-icon-ai"),
        _ => s.t("settings-terminal-icon-terminal"),
    };
    format!("{} {text}", cli_icon(key))
}

/// The detected shells in the stored order, then any newly detected ones.
fn ordered_shell_ids(profiles: &[hs_term::shells::ShellProfile], saved: &[String]) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for id in saved {
        if profiles.iter().any(|p| p.id == *id) && !ids.contains(id) {
            ids.push(id.clone());
        }
    }
    for p in profiles {
        if !ids.contains(&p.id) {
            ids.push(p.id.clone());
        }
    }
    ids
}

/// Candidate commands found on PATH and not already in the list.
/// The known command-line tools that are on PATH and not among `have`,
/// the commands already in the list. Looking one up tries its name in
/// every PATH folder under every `PATHEXT` ending - a few hundred file
/// checks a tool - so this runs on the blocking pool: in the frame that
/// first drew Settings → Terminal it held the window 323 ms (BUG-0096,
/// seen on screen 2026-12-02).
fn cli_suggestions(have: &[String]) -> Vec<String> {
    CLI_CANDIDATES
        .iter()
        .filter(|(command, _, _)| !have.iter().any(|c| c.eq_ignore_ascii_case(command)))
        .filter(|(command, _, _)| hs_core::env_path::find(command).is_some())
        .map(|(command, _, _)| (*command).to_string())
        .collect()
}

/// Whether commands are on PATH, each asked for once and off the UI
/// thread.
///
/// Settings → Editor lists every language server and debug adapter with
/// "Found" or "Not found" beside it. Finding one tries its name in every
/// PATH folder under every `PATHEXT` ending, and the page asked for all
/// of them in its first frame - some thirty commands, 300 ms of a window
/// that did not answer, and again on every key typed into a Command field
/// (BUG-0096, measured on screen 2026-12-02: `settings pane` 305 to 323
/// ms). A row says "Looking on PATH…" until its answer is there.
#[derive(Default)]
struct OnPath {
    known: std::collections::HashMap<String, bool>,
    asking: Vec<(String, hs_core::runtime::Offload<bool>)>,
}

impl OnPath {
    /// Whether `command` is on PATH: `None` while it is being looked up,
    /// which this starts if nobody has.
    fn found(
        &mut self,
        command: &str,
        runtime: &hs_core::runtime::AppRuntime,
        find: fn(&str) -> bool,
    ) -> Option<bool> {
        let Self { known, asking } = self;
        asking.retain(|(asked, work)| match work.take() {
            Some(found) => {
                known.insert(asked.clone(), found);
                false
            }
            None => true,
        });
        if let Some(found) = known.get(command) {
            return Some(*found);
        }
        if !asking.iter().any(|(asked, _)| asked == command) {
            let wanted = command.to_string();
            asking.push((command.to_string(), runtime.offload(move || find(&wanted))));
        }
        None
    }
}

thread_local! {
    /// What Settings → Editor knows about the language servers' commands
    /// and the debug adapters'. Forgotten by Refresh, after PATH has been
    /// read again.
    static LSP_ON_PATH: std::cell::RefCell<OnPath> = std::cell::RefCell::default();
    static DAP_ON_PATH: std::cell::RefCell<OnPath> = std::cell::RefCell::default();
}

/// The Status cell of a row whose command is still being looked up.
fn looking_on_path(ui: &mut egui::Ui, theme: &Theme, s: &Services) {
    ui.label(egui::RichText::new(s.t("settings-editor-lsp-looking")).color(theme.text_muted));
}

/// The detected shells without waiting for them: `None` while detection
/// is still running. Waiting (`shells::profiles`) held the window when
/// Settings was opened right after a start (BUG-0096). The page is drawn
/// again when they are found: the app is woken then
/// (`hs_term::shells::wake_when_found`).
fn shells_now() -> Option<std::sync::Arc<Vec<hs_term::shells::ShellProfile>>> {
    hs_term::shells::ready()
}

fn terminal(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    state: &mut SettingsState,
    effects: &mut Vec<SettingsEffect>,
) {
    form::page_title(
        ui,
        theme,
        &s.t("settings-terminal"),
        Some(&s.t("settings-terminal-sub")),
    );
    let known = shells_now();
    let finding = known.is_none();
    let profiles = known.unwrap_or_default();
    let mut settings = s.settings.write();
    let mut changed = false;
    form::section(ui, theme, &s.t("settings-section-shell"), |ui| {
        form::field_grid(ui, "terminal-shell", |ui| {
            form::label(ui, &s.t("settings-terminal-default-profile"));
            let current = profiles
                .iter()
                .find(|p| p.id == settings.terminal.default_profile)
                .or(profiles.first())
                .map(|p| p.name.clone())
                .unwrap_or_default();
            let current_mark = profiles
                .iter()
                .find(|p| p.id == settings.terminal.default_profile)
                .or(profiles.first())
                .map(|p| tool_terminal::shell_conn_icon(&p.id))
                .unwrap_or(hs_ui::icons::ConnIcon::glyph(hs_ui::icons::ph::TERMINAL));
            let grown = hs_ui::form::growing_combo(ui, egui::Id::new("term-default"))
                .width(form::FIELD_MIN_WIDTH);
            form::mark_combo(
                ui,
                grown,
                form::Mark::conn(current_mark, theme),
                current,
                |ui| {
                    for p in profiles.iter() {
                        if form::mark_selectable(
                            ui,
                            settings.terminal.default_profile == p.id,
                            form::Mark::conn(tool_terminal::shell_conn_icon(&p.id), theme),
                            &p.name,
                        )
                        .tip(&p.exe)
                        .clicked()
                        {
                            settings.terminal.default_profile = p.id.clone();
                            changed = true;
                        }
                    }
                },
            );
            ui.end_row();
            if finding {
                form::row_hint(ui, theme, &s.t("terminal-finding-shells"));
            }
            form::label(ui, &s.t("settings-terminal-scrollback"));
            changed |= ui
                .add(hs_ui::scroll::Wheel(
                    egui::DragValue::new(&mut settings.terminal.scrollback)
                        .range(100..=200_000)
                        .speed(100),
                ))
                .changed();
            ui.end_row();
        });
    });
    form::section(ui, theme, &s.t("settings-section-terminal-font"), |ui| {
        form::field_grid(ui, "terminal-font", |ui| {
            form::label(ui, &s.t("settings-terminal-font"));
            if font_combo(
                ui,
                s,
                "terminal-font",
                &mut settings.terminal.font_family,
                true,
                "",
            ) {
                effects.push(SettingsEffect::FontsChanged);
            }
            ui.end_row();
            form::label(ui, &s.t("settings-terminal-font-size"));
            changed |= ui
                .add(hs_ui::scroll::Wheel(
                    egui::Slider::new(&mut settings.terminal.font_size, 9.0..=24.0)
                        .step_by(0.5)
                        .suffix(" px"),
                ))
                .changed();
            ui.end_row();
            form::row_hint(ui, theme, &s.t("settings-terminal-font-size-hint"));
        });
    });
    form::section(ui, theme, &s.t("settings-section-behaviour"), |ui| {
        form::field_grid(ui, "settings-terminal-copy-on-select-checks", |ui| {
            changed |= form::checkbox_row(
                ui,
                &mut settings.terminal.copy_on_select,
                &s.t("settings-terminal-copy-on-select"),
            )
            .changed();
            changed |= form::checkbox_row_with_description(
                ui,
                &mut settings.terminal.right_click_copy_paste,
                &s.t("settings-terminal-right-click"),
                &s.t("settings-terminal-right-click-hint"),
            )
            .changed();
            changed |= form::checkbox_row_with_description(
                ui,
                &mut settings.terminal.link_detection,
                &s.t("settings-terminal-links"),
                &s.t("settings-terminal-links-hint"),
            )
            .changed();
            changed |= form::checkbox_row_with_description(
                ui,
                &mut settings.terminal.shell_integration,
                &s.t("settings-terminal-marks"),
                &s.t("settings-terminal-marks-hint"),
            )
            .changed();
        });
    });
    form::section(ui, theme, &s.t("settings-terminal-list"), |ui| {
        form::hint(ui, theme, &s.t("settings-terminal-list-hint"));
        // The list on the left, the CLI editor on the right (owner's
        // request, 2026-10-30, the Environments page's shape).
        let mut save = false;
        let mut cancel = false;
        let list_w = (ui.available_width() * 0.5).clamp(360.0, 640.0);
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(list_w);
                form::subsection(ui, theme, &s.t("settings-terminal-shells"));
                let ids = ordered_shell_ids(&profiles, &settings.terminal.shell_order);
                let mut move_shell: Option<(usize, usize)> = None;
                for (i, id) in ids.iter().enumerate() {
                    let Some(profile) = profiles.iter().find(|p| p.id == *id) else {
                        continue;
                    };
                    // Standard-size move buttons first, so they form one
                    // aligned column down the list (CR-0080).
                    form::centred_row(ui, |ui| {
                        if ui
                            .add_enabled_ui(i > 0, |ui| {
                                form::button(ui, theme, hs_ui::icons::ph::ARROW_UP, "")
                            })
                            .inner
                            .clicked()
                        {
                            move_shell = Some((i, i - 1));
                        }
                        if ui
                            .add_enabled_ui(i + 1 < ids.len(), |ui| {
                                form::button(ui, theme, hs_ui::icons::ph::ARROW_DOWN, "")
                            })
                            .inner
                            .clicked()
                        {
                            move_shell = Some((i, i + 1));
                        }
                        conn_mark(ui, theme, tool_terminal::shell_conn_icon(&profile.id));
                        ui.label(&profile.name);
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(&profile.exe)
                                    .small()
                                    .color(theme.text_muted),
                            )
                            .truncate()
                            .selectable(false),
                        );
                    });
                }
                if let Some((a, b)) = move_shell {
                    let mut order = ids;
                    order.swap(a, b);
                    settings.terminal.shell_order = order;
                    changed = true;
                }

                form::subsection(ui, theme, &s.t("settings-terminal-cli"));
                if settings.terminal.cli.is_empty() {
                    form::hint(ui, theme, &s.t("settings-terminal-cli-empty"));
                }
                let count = settings.terminal.cli.len();
                let mut move_cli: Option<(usize, usize)> = None;
                let mut edit_cli: Option<String> = None;
                let mut remove_cli: Option<String> = None;
                for (i, cli) in settings.terminal.cli.iter_mut().enumerate() {
                    form::centred_row(ui, |ui| {
                        if ui
                            .add_enabled_ui(i > 0, |ui| {
                                form::button(ui, theme, hs_ui::icons::ph::ARROW_UP, "")
                            })
                            .inner
                            .clicked()
                        {
                            move_cli = Some((i, i - 1));
                        }
                        if ui
                            .add_enabled_ui(i + 1 < count, |ui| {
                                form::button(ui, theme, hs_ui::icons::ph::ARROW_DOWN, "")
                            })
                            .inner
                            .clicked()
                        {
                            move_cli = Some((i, i + 1));
                        }
                        changed |= ui.checkbox(&mut cli.enabled, "").changed();
                        conn_mark(
                            ui,
                            theme,
                            hs_ui::icons::cli_conn_icon(&cli.command, cli_icon(&cli.icon)),
                        );
                        ui.label(&cli.name);
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(cli.command_line())
                                    .small()
                                    .monospace()
                                    .color(theme.text_muted),
                            )
                            .truncate()
                            .selectable(false),
                        );
                        let id = cli.id.clone();
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if form::button(ui, theme, hs_ui::icons::ph::TRASH, "")
                                .tip(s.t("remove"))
                                .clicked()
                            {
                                remove_cli = Some(id.clone());
                            }
                            if form::button(ui, theme, hs_ui::icons::ph::PENCIL_SIMPLE, "")
                                .tip(s.t("settings-terminal-cli-edit"))
                                .clicked()
                            {
                                edit_cli = Some(id.clone());
                            }
                        });
                    });
                }
                if let Some((a, b)) = move_cli {
                    settings.terminal.cli.swap(a, b);
                    changed = true;
                }
                if let Some(id) = edit_cli
                    && let Some(profile) = settings.terminal.cli.iter().find(|c| c.id == id)
                {
                    state.cli_draft = Some(profile.clone());
                }
                if let Some(id) = remove_cli {
                    state.cli_confirm = Some(id);
                }
                if let Some(id) = state.cli_confirm.clone() {
                    let name = settings
                        .terminal
                        .cli
                        .iter()
                        .find(|c| c.id == id)
                        .map(|c| c.name.clone())
                        .unwrap_or_default();
                    form::centred_row(ui, |ui| {
                        ui.label(
                            s.i18n
                                .t_args("settings-terminal-remove-cli", &[("name", &name)]),
                        );
                        if form::danger_button(
                            ui,
                            theme,
                            &format!("{} {}", hs_ui::icons::ph::TRASH, s.t("delete")),
                        )
                        .clicked()
                        {
                            settings.terminal.cli.retain(|c| c.id != id);
                            state.cli_confirm = None;
                            changed = true;
                        }
                        if form::button(ui, theme, hs_ui::icons::ph::X, &s.t("cancel")).clicked() {
                            state.cli_confirm = None;
                        }
                    });
                }
                if form::button(
                    ui,
                    theme,
                    hs_ui::icons::ph::PLUS,
                    &s.t("settings-terminal-add-cli"),
                )
                .clicked()
                {
                    state.cli_draft = Some(hs_core::settings::CliProfile::default());
                }
            });
            ui.add_space(12.0);
            ui.vertical(|ui| {
                if let Some(draft) = &mut state.cli_draft {
                    form::subsection(ui, theme, &s.t("settings-terminal-cli-edit"));
                    form::field_grid(ui, "cli-editor", |ui| {
                        form::label(ui, &s.t("settings-terminal-cli-name"));
                        let name = form::text_field(
                            ui,
                            &mut draft.name,
                            &s.t("settings-terminal-cli-name"),
                        );
                        take_focus(&mut state.focus_form, &name);
                        ui.end_row();
                        form::label(ui, &s.t("settings-terminal-cli-command"));
                        form::text_field(ui, &mut draft.command, "mysql");
                        ui.end_row();
                        form::label(ui, &s.t("settings-terminal-cli-args"));
                        form::text_field(ui, &mut draft.args, "-u root");
                        ui.end_row();
                        form::label(ui, &s.t("settings-terminal-cli-cwd"));
                        form::text_field(ui, &mut draft.cwd, "{{workspace}}");
                        ui.end_row();
                        form::label(ui, &s.t("settings-terminal-cli-icon"));
                        egui::ComboBox::from_id_salt("cli-icon")
                            .width(form::FIELD_MIN_WIDTH)
                            .selected_text(cli_icon_label(&draft.icon, s))
                            .show_ui(ui, |ui| {
                                for key in ["terminal", "database", "cloud", "sparkle"] {
                                    if hs_ui::form::selectable_label(
                                        ui,
                                        draft.icon == key,
                                        cli_icon_label(key, s),
                                    )
                                    .clicked()
                                    {
                                        draft.icon = key.to_string();
                                    }
                                }
                            });
                        ui.end_row();
                        changed |= form::checkbox_row(
                            ui,
                            &mut draft.enabled,
                            &s.t("settings-terminal-cli-enabled"),
                        )
                        .changed();
                    });
                    ui.horizontal(|ui| {
                        if form::primary_button(
                            ui,
                            theme,
                            &format!("{} {}", hs_ui::icons::ph::FLOPPY_DISK, s.t("save")),
                        )
                        .clicked()
                        {
                            save = true;
                        }
                        if form::button(ui, theme, hs_ui::icons::ph::X, &s.t("cancel")).clicked() {
                            cancel = true;
                        }
                    });
                } else {
                    form::note(
                        ui,
                        theme,
                        hs_ui::icons::INFO,
                        &s.t("settings-terminal-cli-select-hint"),
                    );
                }
            });
        });
        if save && let Some(mut draft) = state.cli_draft.take() {
            if draft.id.is_empty() {
                draft.id = hs_core::new_id();
                settings.terminal.cli.push(draft);
            } else if let Some(existing) =
                settings.terminal.cli.iter_mut().find(|c| c.id == draft.id)
            {
                *existing = draft;
            }
            changed = true;
        }
        if cancel {
            state.cli_draft = None;
        }
    });
    form::section(ui, theme, &s.t("settings-terminal-suggestions"), |ui| {
        form::hint(ui, theme, &s.t("settings-terminal-suggestions-hint"));
        if let Some(found) = state.cli_suggesting.as_ref().and_then(|w| w.take()) {
            state.cli_suggestions = Some(found);
            state.cli_suggesting = None;
        }
        if state.cli_suggestions.is_none() && state.cli_suggesting.is_none() {
            let have: Vec<String> = settings
                .terminal
                .cli
                .iter()
                .map(|c| c.command.clone())
                .collect();
            state.cli_suggesting = Some(s.runtime.offload(move || cli_suggestions(&have)));
        }
        let looking = state.cli_suggestions.is_none();
        let suggestions = state.cli_suggestions.clone().unwrap_or_default();
        if looking {
            form::hint(ui, theme, &s.t("settings-terminal-suggestions-looking"));
        } else if suggestions.is_empty() {
            form::hint(ui, theme, &s.t("settings-terminal-suggestions-none"));
        }
        let mut add: Option<String> = None;
        for command in &suggestions {
            let (label, icon) = CLI_CANDIDATES
                .iter()
                .find(|(c, _, _)| c == command)
                .map(|(_, l, i)| (*l, *i))
                .unwrap_or((command.as_str(), "terminal"));
            // Icon, name, command and Add on one middle line, Add in an
            // aligned right-hand column (CR-0080).
            form::centred_row(ui, |ui| {
                conn_mark(
                    ui,
                    theme,
                    hs_ui::icons::cli_conn_icon(command, cli_icon(icon)),
                );
                ui.label(label);
                ui.label(
                    egui::RichText::new(command)
                        .monospace()
                        .small()
                        .color(theme.text_muted),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if form::button(
                        ui,
                        theme,
                        hs_ui::icons::ph::PLUS,
                        &s.t("settings-terminal-add"),
                    )
                    .clicked()
                    {
                        add = Some(command.clone());
                    }
                });
            });
        }
        if let Some(command) = add {
            let (label, icon) = CLI_CANDIDATES
                .iter()
                .find(|(c, _, _)| *c == command)
                .map(|(_, l, i)| (*l, *i))
                .unwrap_or((command.as_str(), "terminal"));
            settings.terminal.cli.push(hs_core::settings::CliProfile {
                id: hs_core::new_id(),
                name: label.to_string(),
                command,
                icon: icon.to_string(),
                enabled: false,
                ..Default::default()
            });
            state.cli_suggestions = None;
            state.cli_suggesting = None;
            changed = true;
        }
        if form::button(
            ui,
            theme,
            hs_ui::icons::ph::ARROWS_CLOCKWISE,
            &s.t("settings-terminal-refresh"),
        )
        .clicked()
        {
            // A CLI installed while the app is open is not in the inherited
            // PATH; re-read the system value before scanning again.
            hs_core::env_path::refresh();
            state.cli_suggestions = None;
            state.cli_suggesting = None;
        }
    });
    if changed {
        effects.push(SettingsEffect::SettingsChanged);
    }
}

/// A project being edited in Settings -> Editor -> Project List.
///
/// The Git identity is read from the repository when the row is opened
/// and written back on Save, so this struct - not the stored entry - is
/// what the form binds to.
#[derive(Debug, Clone)]
pub struct ProjectDraft {
    pub entry: hs_core::projects::ProjectEntry,
    /// The repository's own `--local` configuration, as it reads right
    /// now. Saved back key by key; an empty field unsets rather than
    /// blanks, so the repository inherits the global value again.
    pub git: hs_git::write::RepoConfig,
    /// Whether the folder is a git repository at all; when it is not,
    /// the identity fields are shown disabled rather than hidden, so the
    /// reason is visible.
    pub is_repo: bool,
}

impl ProjectDraft {
    /// A draft for a project being **added**: an empty form in the
    /// detail column, exactly as New Connection gives one.
    ///
    /// Nothing is written until Save, so a folder picked and then
    /// thought better of leaves no entry behind.
    pub fn blank() -> Self {
        Self {
            entry: hs_core::projects::ProjectEntry::default(),
            git: hs_git::write::RepoConfig::default(),
            is_repo: false,
        }
    }

    /// Public so the shell can open this form from the Editor's sidebar
    /// (Edit This Project Settings).
    pub fn open(entry: hs_core::projects::ProjectEntry) -> Self {
        let is_repo = entry.root.join(".git").exists();
        // Reading two config keys is two short `git` runs. That is fine
        // on a click; it would not be fine every frame, which is why it
        // happens here and not in the form.
        let git = if is_repo {
            hs_git::write::repo_config(&entry.root)
        } else {
            hs_git::write::RepoConfig::default()
        };
        Self {
            entry,
            git,
            is_repo,
        }
    }
}

/// Settings -> Editor -> **Project List**: every folder the Editor
/// activity offers, in the order its sidebar shows them.
///
/// This is the same list the activity's sidebar draws, from the same
/// store, so adding or reordering here is immediately what the sidebar
/// does (owner's requirement, 2026-10-26).
fn project_list(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    state: &mut SettingsState,
    effects: &mut Vec<SettingsEffect>,
) {
    // The list on the left, the form on the right - the shape the
    // Environments page set (owner's request, 2026-10-30), so a long list
    // never pushes its own form off the bottom of the page.
    let list_w = (ui.available_width() * 0.4).clamp(320.0, 460.0);
    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            ui.set_min_width(320.0);
            ui.set_width(list_w);
            take_named_focus(ui, state, FocusSection::ProjectList);
            form::section(ui, theme, &s.t("settings-section-project-list"), |ui| {
                // Add leads the card, as New Connection leads the connections
                // list, and opens an empty form in the detail column rather than
                // a file dialog: the folder is one field of several, and picking
                // it first put the cart before the horse (owner's requirement,
                // 2026-10-27).
                if form::primary_button(
                    ui,
                    theme,
                    &format!("{} {}", hs_ui::icons::ph::PLUS, s.t("settings-project-add")),
                )
                .clicked()
                {
                    state.project_selected = None;
                    state.project_draft = Some(ProjectDraft::blank());
                }
                form::hint(ui, theme, &s.t("settings-project-list-hint"));
                let rows: Vec<(String, String, String, hs_ui::icons::ConnIcon)> = s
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
                if rows.is_empty() {
                    form::hint(ui, theme, &s.t("settings-project-list-none"));
                }
                let mut reorder = hs_ui::reorder::Reorder::new("project-list-reorder");
                let mut pick: Option<String> = None;
                for (i, (id, name, root, icon)) in rows.iter().enumerate() {
                    let selected = state.project_selected.as_deref() == Some(id.as_str());
                    reorder.row(ui, i, |ui| {
                        if form::conn_list_row(ui, theme, selected, *icon, name, Some(root))
                            .clicked()
                        {
                            pick = Some(id.clone());
                        }
                    });
                }
                if let Some((from, to)) = reorder.finish(ui, theme.accent)
                    && let Err(e) = s.projects.write().reorder(from, to)
                {
                    effects.push(SettingsEffect::Toast(
                        hs_core::tool::ToastLevel::Error,
                        e.to_string(),
                    ));
                }
                if let Some(id) = pick {
                    state.project_selected = Some(id.clone());
                    if let Some(p) = s.projects.read().by_id(&id) {
                        state.project_draft = Some(ProjectDraft::open(p.clone()));
                    }
                }
            });
        });
        ui.add_space(12.0);
        ui.vertical(|ui| {
            if state.project_draft.is_some() {
                project_detail(ui, theme, s, state, effects);
            } else {
                form::note(
                    ui,
                    theme,
                    hs_ui::icons::INFO,
                    &s.t("settings-project-select-hint"),
                );
            }
        });
    });
    ui.add_space(12.0);
}

/// One project's settings: its name, the folder it refers to, and the
/// identity its commits carry.
fn project_detail(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    state: &mut SettingsState,
    effects: &mut Vec<SettingsEffect>,
) {
    let Some(draft) = state.project_draft.as_mut() else {
        return;
    };
    let mut save = false;
    let mut remove = false;
    let mut close = false;
    form::section(ui, theme, &draft.entry.label(), |ui| {
        form::field_grid(ui, "project-detail", |ui| {
            form::label(ui, &s.t("settings-project-name"));
            let name = form::text_field(
                ui,
                &mut draft.entry.name,
                &s.t("settings-project-name-hint"),
            );
            take_focus(&mut state.focus_form, &name);
            ui.end_row();

            form::label(ui, &s.t("settings-project-root"));
            ui.horizontal(|ui| {
                let mut root = draft.entry.root.display().to_string();
                if form::text_field(ui, &mut root, "").changed() {
                    draft.entry.root = std::path::PathBuf::from(root);
                }
                if let Some(p) = hs_core::file_dialog::one(
                    "settings-project-root",
                    form::button(ui, theme, hs_ui::icons::ph::FOLDER_OPEN, &s.t("browse"))
                        .clicked(),
                    || hs_core::file_dialog::Dialog::new().pick_folder(),
                ) {
                    draft.entry.root = p;
                    // A different folder is a different project: its
                    // language and its repository identity both have to
                    // be read again rather than carried over.
                    draft.entry.language =
                        hs_core::projects::detect_language(&draft.entry.root).to_string();
                    let re = ProjectDraft::open(draft.entry.clone());
                    draft.git = re.git;
                    draft.is_repo = re.is_repo;
                }
            });
            ui.end_row();

            // Detection reads the manifest, which is right most of the
            // time and wrong for a folder that carries none or carries
            // two. The picker starts on whatever was detected and the
            // choice sticks: it is what the tab icon, the sidebar row
            // and the header band all read (owner's requirement,
            // 2026-10-27). "Detect" puts it back.
            form::label(ui, &s.t("settings-project-language"));
            let current = if draft.entry.language.is_empty() {
                s.t("settings-project-language-auto")
            } else {
                let name = hs_core::projects::language_name(&draft.entry.language);
                if name.is_empty() {
                    draft.entry.language.clone()
                } else {
                    name.to_string()
                }
            };
            form::mark_combo(
                ui,
                egui::ComboBox::from_id_salt("project-language").width(form::FIELD_MIN_WIDTH),
                form::Mark::conn(
                    hs_ui::icons::language_conn_icon(&draft.entry.language),
                    theme,
                ),
                current,
                |ui| {
                    form::mark_selectable_value(
                        ui,
                        &mut draft.entry.language,
                        String::new(),
                        form::Mark::conn(hs_ui::icons::language_conn_icon(""), theme),
                        s.t("settings-project-language-auto"),
                    );
                    for (id, name) in hs_core::projects::LANGUAGES {
                        form::mark_selectable_value(
                            ui,
                            &mut draft.entry.language,
                            (*id).to_string(),
                            form::Mark::conn(hs_ui::icons::language_conn_icon(id), theme),
                            *name,
                        );
                    }
                },
            );
            ui.end_row();
        });
        form::subsection(ui, theme, &s.t("settings-project-git"));
        if !draft.is_repo {
            form::hint(ui, theme, &s.t("settings-project-not-a-repo"));
        }
        let is_repo = draft.is_repo;
        ui.add_enabled_ui(is_repo, |ui| {
            form::field_grid(ui, "project-git", |ui| {
                form::label(ui, &s.t("settings-project-git-name"));
                form::text_field(
                    ui,
                    &mut draft.git.name,
                    &s.t("settings-project-git-inherit-hint"),
                );
                ui.end_row();
                form::label(ui, &s.t("settings-project-git-email"));
                form::text_field(
                    ui,
                    &mut draft.git.email,
                    &s.t("settings-project-git-inherit-hint"),
                );
                ui.end_row();
                form::label(ui, &s.t("settings-project-git-signing-key"));
                form::text_field(
                    ui,
                    &mut draft.git.signing_key,
                    &s.t("settings-project-git-inherit-hint"),
                );
                ui.end_row();
                // Three states, because "not set here" is a real answer
                // and a checkbox cannot say it: an unset key inherits,
                // and saving `false` over it is a different instruction.
                form::label(ui, &s.t("settings-project-git-sign"));
                let label = match draft.git.sign_commits {
                    None => s.t("settings-project-git-inherit"),
                    Some(true) => s.t("yes"),
                    Some(false) => s.t("no"),
                };
                egui::ComboBox::from_id_salt("project-git-sign")
                    .selected_text(label)
                    .show_ui(ui, |ui| {
                        hs_ui::form::selectable_value(
                            ui,
                            &mut draft.git.sign_commits,
                            None,
                            s.t("settings-project-git-inherit"),
                        );
                        hs_ui::form::selectable_value(
                            ui,
                            &mut draft.git.sign_commits,
                            Some(true),
                            s.t("yes"),
                        );
                        hs_ui::form::selectable_value(
                            ui,
                            &mut draft.git.sign_commits,
                            Some(false),
                            s.t("no"),
                        );
                    });
                ui.end_row();
                form::label(ui, &s.t("settings-project-git-branch"));
                form::text_field(
                    ui,
                    &mut draft.git.default_branch,
                    &s.t("settings-project-git-branch-hint"),
                );
                ui.end_row();
                form::label(ui, &s.t("settings-project-git-remote"));
                form::text_field(
                    ui,
                    &mut draft.git.remote_url,
                    &s.t("settings-project-git-remote-hint"),
                );
                ui.end_row();
                form::row_hint(ui, theme, &s.t("settings-project-git-hint"));
            });
        });
        form::subsection(ui, theme, &s.t("settings-project-run"));
        form::hint(ui, theme, &s.t("settings-project-run-hint"));
        form::field_grid(ui, "project-run", |ui| {
            form::label(ui, &s.t("settings-project-run-spring"));
            form::text_field(
                ui,
                &mut draft.entry.run.spring_profiles,
                &s.t("settings-project-run-spring-hint"),
            );
            ui.end_row();
            form::label(ui, &s.t("settings-project-run-profiles"));
            form::text_field(
                ui,
                &mut draft.entry.run.build_profiles,
                &s.t("settings-project-run-profiles-hint"),
            );
            ui.end_row();
            form::label(ui, &s.t("settings-project-run-goal"));
            form::text_field(
                ui,
                &mut draft.entry.run.goal,
                &s.t("settings-project-run-goal-hint"),
            );
            ui.end_row();
            form::label(ui, &s.t("settings-project-run-args"));
            form::text_field(
                ui,
                &mut draft.entry.run.args,
                &s.t("settings-project-run-args-hint"),
            );
            ui.end_row();
            form::label(ui, &s.t("settings-project-run-jvm"));
            form::text_field(
                ui,
                &mut draft.entry.run.jvm_args,
                &s.t("settings-project-run-jvm-hint"),
            );
            ui.end_row();
            form::label(ui, &s.t("settings-project-run-skip-tests"));
            ui.checkbox(&mut draft.entry.run.skip_tests, "");
            ui.end_row();
            form::label(ui, &s.t("settings-project-run-env"));
            form::code_field(ui, &mut draft.entry.run.env, 4);
            ui.end_row();
            form::row_hint(ui, theme, &s.t("settings-project-run-env-hint"));
        });
        ui.horizontal(|ui| {
            if form::primary_button(
                ui,
                theme,
                &format!("{} {}", hs_ui::icons::ph::FLOPPY_DISK, s.t("save")),
            )
            .clicked()
            {
                save = true;
            }
            if form::button(ui, theme, hs_ui::icons::ph::X, &s.t("close")).clicked() {
                close = true;
            }
            // A plain right-aligned scope: `toolbar::hard_right` is for a
            // tool's toolbar, where the shell reserves it a corner.
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if form::danger_button(
                    ui,
                    theme,
                    &format!(
                        "{} {}",
                        hs_ui::icons::ph::TRASH,
                        s.t("settings-project-remove")
                    ),
                )
                .clicked()
                {
                    remove = true;
                }
            });
        });
    });

    // The detail is drawn while the draft is `Some`, so clearing only the
    // selection left the form on screen and Close read as a dead button
    // (BUG-0037). Save clears both; so does Close.
    if close {
        state.project_draft = None;
        state.project_selected = None;
    }
    if save && let Some(draft) = state.project_draft.clone() {
        let mut entry = draft.entry.clone();
        // A project with no folder is not a project: saving one would
        // put a row in the list that points at nothing.
        if entry.root.as_os_str().is_empty() {
            effects.push(SettingsEffect::Toast(
                hs_core::tool::ToastLevel::Error,
                s.t("settings-project-needs-folder"),
            ));
            return;
        }
        // Name it after the folder when the user did not, so a row is
        // never blank.
        if entry.name.trim().is_empty() {
            entry.name = entry
                .root
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
        }
        // The language the user chose wins; detection only fills a blank.
        if entry.language.trim().is_empty() {
            entry.language = hs_core::projects::detect_language(&entry.root).to_string();
        }
        // Whether this is a project being added rather than edited,
        // decided before the upsert puts it in the list.
        let is_new = s.projects.read().by_id(&entry.id).is_none();
        let mut failed = None;
        if draft.is_repo {
            if let Err(e) = hs_git::write::set_repo_config(&entry.root, &draft.git) {
                failed = Some(e.to_string());
            } else {
                // The entry keeps a copy of the identity only so a list
                // can show it without running git; the repository is
                // where it actually lives.
                entry.git_name = draft.git.name.clone();
                entry.git_email = draft.git.email.clone();
            }
        }
        match failed {
            Some(e) => effects.push(SettingsEffect::Toast(hs_core::tool::ToastLevel::Error, e)),
            None => match s.projects.write().upsert(entry.clone()) {
                Ok(()) => {
                    // Back to the list, so the next project is one click
                    // away rather than behind a Close (owner's
                    // requirement, 2026-10-26).
                    state.project_draft = None;
                    state.project_selected = None;
                    effects.push(SettingsEffect::Toast(
                        hs_core::tool::ToastLevel::Success,
                        s.t("toast-saved"),
                    ));
                    // A project added here opens, as one added from the
                    // activity does.
                    if is_new {
                        effects.push(SettingsEffect::OpenProject(entry.root.clone()));
                    }
                }
                Err(e) => effects.push(SettingsEffect::Toast(
                    hs_core::tool::ToastLevel::Error,
                    e.to_string(),
                )),
            },
        }
    }
    if remove && let Some(draft) = state.project_draft.clone() {
        // Removing is a list operation: the folder on disk is never
        // touched (owner's requirement, 2026-10-26). The confirmation
        // says so, because "Remove" next to a folder path reads as
        // something much worse than it is.
        effects.push(SettingsEffect::ConfirmRemoveProject(
            draft.entry.id.clone(),
            draft.entry.label(),
        ));
    }
}

// ---------------------------------------------------------------------------
// Settings -> Git (docs/tools/git-activity.md §3)

/// A repository being added or edited in Settings -> Git.
#[derive(Debug, Clone)]
pub struct RepoDraft {
    pub entry: hs_core::git_repos::RepoEntry,
}

impl RepoDraft {
    /// An empty form in the detail column, as Add Project gives one.
    pub fn blank(source: hs_core::git_repos::Source) -> Self {
        Self {
            entry: hs_core::git_repos::RepoEntry {
                source,
                ..Default::default()
            },
        }
    }
    pub fn open(entry: hs_core::git_repos::RepoEntry) -> Self {
        Self { entry }
    }
}

/// A repository added in Settings -> Git is also an Editor project, so
/// its folder is one click away there too (FEAT-0093). A folder already
/// listed is left as the user named it.
fn register_repo_project(
    s: &Services,
    entry: &hs_core::git_repos::RepoEntry,
    effects: &mut Vec<SettingsEffect>,
) {
    if let Err(e) = s.projects.write().add_root(&entry.path, &entry.label()) {
        effects.push(SettingsEffect::Toast(
            hs_core::tool::ToastLevel::Error,
            e.to_string(),
        ));
    }
}

fn git(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    state: &mut SettingsState,
    effects: &mut Vec<SettingsEffect>,
) {
    form::page_title(
        ui,
        theme,
        &s.t("settings-git"),
        Some(&s.t("settings-git-sub")),
    );
    repo_list(ui, theme, s, state, effects);
    credential_list(ui, theme, s, state, effects);
    git_general(ui, theme, s, effects);
}

/// How the Git activity pulls, pushes, protects and branches; until
/// 2026-10-29 the first four lived on the Editor page.
fn git_general(ui: &mut egui::Ui, theme: &Theme, s: &Services, effects: &mut Vec<SettingsEffect>) {
    let mut settings = s.settings.write();
    let mut changed = false;
    form::section(ui, theme, &s.t("settings-section-git-general"), |ui| {
        form::field_grid(ui, "git-general", |ui| {
            form::label(ui, &s.t("settings-git-protected"));
            let mut text = settings.git.protected_patterns.join(", ");
            if form::text_field(ui, &mut text, "prod, release").changed() {
                settings.git.protected_patterns = text
                    .split(',')
                    .map(|p| p.trim().to_string())
                    .filter(|p| !p.is_empty())
                    .collect();
                changed = true;
            }
            ui.end_row();
            form::row_hint(ui, theme, &s.t("settings-git-protected-hint"));

            form::label(ui, &s.t("settings-git-clone-folder"));
            ui.horizontal(|ui| {
                changed |= form::text_field(ui, &mut settings.git.clone_folder, "").changed();
                if let Some(p) = hs_core::file_dialog::one(
                    "settings-git-clone-folder",
                    form::button(ui, theme, hs_ui::icons::ph::FOLDER_OPEN, &s.t("browse"))
                        .clicked(),
                    || hs_core::file_dialog::Dialog::new().pick_folder(),
                ) {
                    settings.git.clone_folder = p.display().to_string();
                    changed = true;
                }
            });
            ui.end_row();
            form::row_hint(ui, theme, &s.t("settings-git-clone-folder-hint"));

            form::label(ui, &s.t("settings-git-terminal-profile"));
            let clis: Vec<(String, String, hs_ui::icons::ConnIcon)> = settings
                .terminal
                .cli
                .iter()
                .map(|c| {
                    let icon = hs_ui::icons::cli_conn_icon(&c.command, cli_icon(&c.icon));
                    (c.id.clone(), c.name.clone(), icon)
                })
                .collect();
            let default_mark = hs_ui::icons::ConnIcon::glyph(hs_ui::icons::ph::TERMINAL);
            let (current, current_mark) = clis
                .iter()
                .find(|(id, ..)| *id == settings.git.terminal_profile)
                .map(|(_, n, icon)| (n.clone(), *icon))
                .unwrap_or_else(|| (s.t("settings-git-terminal-default"), default_mark));
            let grown = hs_ui::form::growing_combo(ui, egui::Id::new("git-terminal-profile"))
                .width(form::FIELD_MIN_WIDTH);
            form::mark_combo(
                ui,
                grown,
                form::Mark::conn(current_mark, theme),
                current,
                |ui| {
                    if form::mark_selectable(
                        ui,
                        settings.git.terminal_profile.is_empty(),
                        form::Mark::conn(default_mark, theme),
                        s.t("settings-git-terminal-default"),
                    )
                    .clicked()
                    {
                        settings.git.terminal_profile.clear();
                        changed = true;
                    }
                    for (id, name, icon) in &clis {
                        if form::mark_selectable(
                            ui,
                            settings.git.terminal_profile == *id,
                            form::Mark::conn(*icon, theme),
                            name,
                        )
                        .clicked()
                        {
                            settings.git.terminal_profile = id.clone();
                            changed = true;
                        }
                    }
                },
            );
            ui.end_row();
            form::row_hint(ui, theme, &s.t("settings-git-terminal-profile-hint"));
        });
        form::field_grid(ui, "settings-git-pull-rebase-checks", |ui| {
            changed |= form::checkbox_row(
                ui,
                &mut settings.git.pull_rebase,
                &s.t("settings-git-pull-rebase"),
            )
            .changed();
            changed |=
                form::checkbox_row(ui, &mut settings.git.signoff, &s.t("settings-git-signoff"))
                    .changed();
            changed |= form::checkbox_row_with_description(
                ui,
                &mut settings.git.shallow_clones,
                &s.t("settings-git-shallow-clones"),
                &s.t("settings-git-shallow-clones-hint"),
            )
            .changed();
            changed |= form::checkbox_row(
                ui,
                &mut settings.git.stash_untracked,
                &s.t("settings-git-stash-untracked"),
            )
            .changed();
        });
    });
    form::section(ui, theme, &s.t("settings-git-flow"), |ui| {
        form::hint(ui, theme, &s.t("settings-git-flow-hint"));
        let flow = &mut settings.git.flow;
        form::field_grid(ui, "git-flow", |ui| {
            for (key, value) in [
                ("settings-git-flow-production", &mut flow.production),
                ("settings-git-flow-develop", &mut flow.develop),
                ("settings-git-flow-feature", &mut flow.feature),
                ("settings-git-flow-release", &mut flow.release),
                ("settings-git-flow-hotfix", &mut flow.hotfix),
                ("settings-git-flow-tag", &mut flow.version_tag_prefix),
            ] {
                form::label(ui, &s.t(key));
                changed |= form::text_field(ui, value, "").changed();
                ui.end_row();
            }
        });
    });
    if changed {
        effects.push(SettingsEffect::SettingsChanged);
    }
}

fn credential_list(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    state: &mut SettingsState,
    effects: &mut Vec<SettingsEffect>,
) {
    // The list on the left, the form on the right - the shape the
    // Environments page set (owner's request, 2026-10-30), so a long list
    // never pushes its own form off the bottom of the page.
    let list_w = (ui.available_width() * 0.4).clamp(320.0, 460.0);
    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            ui.set_min_width(320.0);
            ui.set_width(list_w);
            take_named_focus(ui, state, FocusSection::GitCredentials);
            form::section(ui, theme, &s.t("settings-section-git-credentials"), |ui| {
                if form::primary_button(
                    ui,
                    theme,
                    &format!(
                        "{} {}",
                        hs_ui::icons::ph::PLUS,
                        s.t("settings-git-cred-add")
                    ),
                )
                .clicked()
                {
                    state.cred_selected = None;
                    state.cred_draft = Some(hs_core::git_hosts::GitCredential::default());
                    state.cred_confirm_remove = false;
                }
                form::hint(ui, theme, &s.t("settings-git-cred-hint"));
                let rows: Vec<(String, String, String, hs_core::git_hosts::HostKind)> = s
                    .git_credentials
                    .read()
                    .all()
                    .iter()
                    .map(|c| {
                        (
                            c.id.clone(),
                            c.label(),
                            format!("{} · {}", c.kind.name(), c.host()),
                            c.kind,
                        )
                    })
                    .collect();
                if rows.is_empty() {
                    form::hint(ui, theme, &s.t("settings-git-cred-none"));
                }
                let mut pick: Option<String> = None;
                for (id, name, detail, kind) in &rows {
                    let selected = state.cred_selected.as_deref() == Some(id.as_str());
                    // The forge's mark, as the Git sidebar's Hosts section
                    // draws it (CR-0054).
                    if form::conn_list_row(
                        ui,
                        theme,
                        selected,
                        tool_git::host_conn_icon(*kind),
                        name,
                        Some(detail),
                    )
                    .clicked()
                    {
                        pick = Some(id.clone());
                    }
                }
                if let Some(id) = pick {
                    state.cred_selected = Some(id.clone());
                    state.cred_draft = s.git_credentials.read().by_id(&id).cloned();
                    state.cred_confirm_remove = false;
                }
            });
        });
        ui.add_space(12.0);
        ui.vertical(|ui| {
            if state.cred_draft.is_some() {
                credential_detail(ui, theme, s, state, effects);
            } else {
                form::note(
                    ui,
                    theme,
                    hs_ui::icons::INFO,
                    &s.t("settings-git-cred-select-hint"),
                );
            }
        });
    });
    ui.add_space(12.0);
}

fn credential_detail(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    state: &mut SettingsState,
    effects: &mut Vec<SettingsEffect>,
) {
    let tested = state
        .cred_test
        .as_ref()
        .and_then(|(_, slot)| slot.lock().take());
    if let Some(r) = tested {
        state.cred_test = None;
        match r {
            Ok(login) => effects.push(SettingsEffect::Toast(
                hs_core::tool::ToastLevel::Success,
                s.i18n
                    .t_args("settings-git-cred-test-ok", &[("login", &login)]),
            )),
            Err(e) => effects.push(SettingsEffect::Toast(hs_core::tool::ToastLevel::Error, e)),
        }
    }
    let Some(cred) = state.cred_draft.as_mut() else {
        return;
    };
    let is_new = s.git_credentials.read().by_id(&cred.id).is_none();
    let mut save = false;
    let mut close = false;
    let mut remove = false;
    let title = if cred.name.trim().is_empty() {
        s.t("settings-git-cred-add")
    } else {
        cred.label()
    };
    form::section(ui, theme, &title, |ui| {
        form::field_grid(ui, "git-cred-detail", |ui| {
            form::label(ui, &s.t("settings-git-cred-name"));
            form::text_field(ui, &mut cred.name, &s.t("settings-git-cred-name-hint"));
            ui.end_row();

            form::label(ui, &s.t("settings-git-cred-kind"));
            form::mark_combo(
                ui,
                egui::ComboBox::from_id_salt("git-cred-kind").width(form::FIELD_MIN_WIDTH),
                form::Mark::conn(hs_ui::icons::git_host_icon(cred.kind), theme),
                cred.kind.name(),
                |ui| {
                    for k in hs_core::git_hosts::HostKind::all() {
                        let mark = form::Mark::conn(hs_ui::icons::git_host_icon(k), theme);
                        if form::mark_selectable(ui, cred.kind == k, mark, k.name()).clicked() {
                            // The public host's address follows the kind
                            // until the user has typed one of their own.
                            let was_default = cred.base_url.is_empty()
                                || cred.base_url == cred.kind.default_url();
                            cred.kind = k;
                            if was_default {
                                cred.base_url = k.default_url().to_string();
                            }
                        }
                    }
                },
            );
            ui.end_row();

            form::label(ui, &s.t("settings-git-cred-url"));
            form::text_field(ui, &mut cred.base_url, &s.t("settings-git-cred-url-hint"));
            ui.end_row();

            form::label(ui, &s.t("settings-git-cred-user"));
            form::text_field(ui, &mut cred.username, "");
            ui.end_row();

            form::label(ui, &s.t("settings-git-cred-token"));
            let mut scratch = String::new();
            secret_field(
                ui,
                theme,
                s,
                "git-cred-token",
                &mut cred.token,
                &mut scratch,
                0,
            );
            ui.end_row();
            form::row_hint(ui, theme, &s.t("settings-git-cred-token-hint"));
        });
        ui.horizontal(|ui| {
            let can = !cred.base_url.trim().is_empty() || cred.kind.default_url().is_empty();
            if ui
                .add_enabled_ui(can, |ui| {
                    form::primary_button(
                        ui,
                        theme,
                        &format!("{} {}", hs_ui::icons::ph::FLOPPY_DISK, s.t("save")),
                    )
                })
                .inner
                .clicked()
            {
                save = true;
            }
            if form::button(ui, theme, hs_ui::icons::ph::X, &s.t("close")).clicked() {
                close = true;
            }
            // Test asks the host who the token belongs to.
            let testing = state
                .cred_test
                .as_ref()
                .is_some_and(|(id, _)| *id == cred.id);
            if ui
                .add_enabled_ui(cred.kind.lists_projects() && !testing, |ui| {
                    form::button(
                        ui,
                        theme,
                        hs_ui::icons::ph::PLUGS,
                        &s.t("settings-git-cred-test"),
                    )
                })
                .inner
                .clicked()
            {
                match tool_git::auth::resolve_cred(s, cred) {
                    Err(err) => {
                        effects.push(SettingsEffect::Toast(hs_core::tool::ToastLevel::Error, err))
                    }
                    Ok(resolved) => {
                        let token = resolved.map(|r| r.token).unwrap_or_default();
                        let slot: std::sync::Arc<
                            parking_lot::Mutex<Option<Result<String, String>>>,
                        > = Default::default();
                        let c = cred.clone();
                        let done = slot.clone();
                        s.runtime.spawn(async move {
                            let http = hs_core::ai::http_client();
                            *done.lock() = Some(tool_git::hosts::whoami(&http, &c, &token).await);
                        });
                        state.cred_test = Some((cred.id.clone(), slot));
                    }
                }
            }
            if testing {
                ui.spinner();
            }
            if !is_new {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if state.cred_confirm_remove {
                        if form::danger_button(
                            ui,
                            theme,
                            &format!(
                                "{} {}",
                                hs_ui::icons::ph::TRASH,
                                s.t("settings-git-cred-remove")
                            ),
                        )
                        .clicked()
                        {
                            remove = true;
                        }
                        ui.label(
                            egui::RichText::new(s.i18n.t_args(
                                "settings-git-cred-remove-confirm",
                                &[("name", &cred.label())],
                            ))
                            .color(theme.warning),
                        );
                    } else if form::button(
                        ui,
                        theme,
                        hs_ui::icons::ph::TRASH,
                        &s.t("settings-git-cred-remove"),
                    )
                    .clicked()
                    {
                        state.cred_confirm_remove = true;
                    }
                });
            }
        });
    });
    if close {
        state.cred_draft = None;
        state.cred_selected = None;
        state.cred_confirm_remove = false;
    }
    if save && let Some(mut cred) = state.cred_draft.clone() {
        if cred.name.trim().is_empty() {
            cred.name = cred.label();
        }
        cred.base_url = cred.host();
        // The typed token goes to the vault and the reference stays here;
        // a locked vault refuses the save rather than writing the token.
        let label = cred.label();
        if !store_typed_secrets(s, &label, [("Token", &mut cred.token)], effects) {
            return;
        }
        let is_new = s.git_credentials.read().by_id(&cred.id).is_none();
        let cred_id = cred.id.clone();
        match s.git_credentials.write().upsert(cred) {
            Ok(()) => {
                state.cred_draft = None;
                state.cred_selected = None;
                effects.push(SettingsEffect::Toast(
                    hs_core::tool::ToastLevel::Success,
                    s.t("toast-saved"),
                ));
                // A new host is a row in the Git sidebar at once; Save
                // also lands on its tab, as Add lands on what it added
                // elsewhere (FEAT-0100, FEAT-0093).
                if is_new {
                    effects.push(SettingsEffect::OpenConnection {
                        tool: "git".into(),
                        id: cred_id,
                    });
                }
            }
            Err(e) => effects.push(SettingsEffect::Toast(
                hs_core::tool::ToastLevel::Error,
                e.to_string(),
            )),
        }
    }
    if remove && let Some(cred) = state.cred_draft.clone() {
        match s.git_credentials.write().remove(&cred.id) {
            Ok(()) => {
                state.cred_draft = None;
                state.cred_selected = None;
                state.cred_confirm_remove = false;
                // A Git host's tab is bound to its credential, as a
                // connection's tab is to it: the tab goes too (BUG-0139).
                effects.push(SettingsEffect::CloseTabsForConnection(cred.id.clone()));
            }
            Err(e) => effects.push(SettingsEffect::Toast(
                hs_core::tool::ToastLevel::Error,
                e.to_string(),
            )),
        }
    }
}

fn repo_list(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    state: &mut SettingsState,
    effects: &mut Vec<SettingsEffect>,
) {
    // The list on the left, the form on the right - the shape the
    // Environments page set (owner's request, 2026-10-30), so a long list
    // never pushes its own form off the bottom of the page.
    let list_w = (ui.available_width() * 0.4).clamp(320.0, 460.0);
    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            ui.set_min_width(320.0);
            ui.set_width(list_w);
            take_named_focus(ui, state, FocusSection::GitRepos);
            form::section(ui, theme, &s.t("settings-section-git-repos"), |ui| {
                if form::primary_button(
                    ui,
                    theme,
                    &format!(
                        "{} {}",
                        hs_ui::icons::ph::PLUS,
                        s.t("settings-git-repo-add")
                    ),
                )
                .clicked()
                {
                    state.repo_selected = None;
                    state.repo_draft = Some(RepoDraft::blank(hs_core::git_repos::Source::Local));
                }
                form::hint(ui, theme, &s.t("settings-git-repos-hint"));
                // The same mark as the Git sidebar row: the picture, else
                // the chosen glyph, else the language's logo (CR-0054).
                let rows: Vec<(
                    String,
                    String,
                    String,
                    hs_ui::icons::ConnIcon,
                    Option<String>,
                )> = s
                    .git_repos
                    .read()
                    .all()
                    .iter()
                    .map(|r| {
                        (
                            r.id.clone(),
                            r.label(),
                            r.path.display().to_string(),
                            tool_git::repo_conn_icon(&r.icon, &r.language),
                            repo_image(ui.ctx(), s, &r.id),
                        )
                    })
                    .collect();
                if rows.is_empty() {
                    form::hint(ui, theme, &s.t("settings-git-repos-none"));
                }
                let mut reorder = hs_ui::reorder::Reorder::new("git-repo-list-reorder");
                let mut pick: Option<String> = None;
                for (i, (id, name, path, icon, image)) in rows.iter().enumerate() {
                    let selected = state.repo_selected.as_deref() == Some(id.as_str());
                    reorder.row(ui, i, |ui| {
                        let row = match image.as_deref() {
                            Some(img) => form::list_row_image(
                                ui,
                                theme,
                                selected,
                                Some(img),
                                icon.glyph,
                                name,
                                Some(path),
                            ),
                            None => {
                                form::conn_list_row(ui, theme, selected, *icon, name, Some(path))
                            }
                        };
                        if row.clicked() {
                            pick = Some(id.clone());
                        }
                    });
                }
                if let Some((from, to)) = reorder.finish(ui, theme.accent)
                    && let Err(e) = s.git_repos.write().reorder(from, to)
                {
                    effects.push(SettingsEffect::Toast(
                        hs_core::tool::ToastLevel::Error,
                        e.to_string(),
                    ));
                }
                if let Some(id) = pick {
                    state.repo_selected = Some(id.clone());
                    if let Some(r) = s.git_repos.read().by_id(&id) {
                        state.repo_draft = Some(RepoDraft::open(r.clone()));
                    }
                }
            });
        });
        ui.add_space(12.0);
        ui.vertical(|ui| {
            if state.repo_draft.is_some() {
                repo_detail(ui, theme, s, state, effects);
            } else {
                form::note(
                    ui,
                    theme,
                    hs_ui::icons::INFO,
                    &s.t("settings-git-repo-select-hint"),
                );
            }
        });
    });
    ui.add_space(12.0);
}

/// A saved repository's uploaded icon as an image URI, if it has one.
pub(crate) fn repo_image(ctx: &egui::Context, s: &Services, id: &str) -> Option<String> {
    let file = s.git_repos.read().icon_file(id)?;
    hs_ui::icons::image_uri(ctx, &file)
}

/// The glyph a saved repository draws: its chosen icon, else its
/// language's, else git's branch mark.
pub(crate) fn repo_icon(r: &hs_core::git_repos::RepoEntry) -> &'static str {
    hs_ui::icons::named(&r.icon).unwrap_or_else(|| {
        if r.language.is_empty() {
            hs_ui::icons::ph::GIT_BRANCH
        } else {
            hs_ui::icons::language_icon(&r.language)
        }
    })
}

/// The mark a repository's Source wears in its dropdown: a fitting glyph
/// in the rotating palette colour of its place (BUG-0152).
fn git_source_mark(source: hs_core::git_repos::Source) -> form::Mark {
    use hs_core::git_repos::Source;
    use hs_ui::icons::ph;
    let (glyph, place) = match source {
        Source::Local => (ph::FOLDER, 0),
        Source::Localhost => (ph::DESKTOP, 1),
        Source::Remote => (ph::CLOUD, 2),
    };
    form::Mark::glyph(glyph, Some(hs_ui::palette8::by_index(place)))
}

fn repo_detail(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    state: &mut SettingsState,
    effects: &mut Vec<SettingsEffect>,
) {
    use hs_core::git_repos::Source;
    // Answers from the blocking pool, read before anything borrows the
    // draft: the host's project listing, and a clone Save started.
    let listed = state.repo_projects_slot.lock().take();
    if let Some(r) = listed {
        state.repo_projects_busy = false;
        match r {
            Ok(list) => state.repo_projects = Some(list),
            Err(e) => effects.push(SettingsEffect::Toast(hs_core::tool::ToastLevel::Error, e)),
        }
    }
    let cloned = state
        .repo_clone
        .as_ref()
        .and_then(|(_, slot)| slot.lock().take());
    if let Some(r) = cloned
        && let Some((mut entry, _)) = state.repo_clone.take()
    {
        // The folder exists now, so its language can be read.
        if entry.language.trim().is_empty() {
            entry.language = hs_core::projects::detect_language(&entry.path).to_string();
        }
        match r {
            Ok(()) => match s.git_repos.write().upsert(entry.clone()) {
                Ok(()) => {
                    state.repo_draft = None;
                    state.repo_selected = None;
                    effects.push(SettingsEffect::Toast(
                        hs_core::tool::ToastLevel::Success,
                        s.i18n
                            .t_args("settings-git-repo-cloned", &[("name", &entry.label())]),
                    ));
                    register_repo_project(s, &entry, effects);
                    effects.push(SettingsEffect::OpenRepo(entry.path.clone()));
                }
                Err(e) => effects.push(SettingsEffect::Toast(
                    hs_core::tool::ToastLevel::Error,
                    e.to_string(),
                )),
            },
            Err(e) => effects.push(SettingsEffect::Toast(hs_core::tool::ToastLevel::Error, e)),
        }
    }
    let Some(draft) = state.repo_draft.as_mut() else {
        return;
    };
    let cloning = state.repo_clone.is_some();
    let is_new = s.git_repos.read().by_id(&draft.entry.id).is_none();
    let mut save = false;
    let mut close = false;
    let mut remove = false;
    let title = if draft.entry.name.trim().is_empty() && draft.entry.path.as_os_str().is_empty() {
        s.t("settings-git-repo-add")
    } else {
        draft.entry.label()
    };
    form::section(ui, theme, &title, |ui| {
        let e = &mut draft.entry;
        form::field_grid(ui, "git-repo-detail", |ui| {
            form::label(ui, &s.t("settings-git-repo-source"));
            // A kind dropdown wears marks (ui.md, BUG-0152).
            form::mark_combo(
                ui,
                egui::ComboBox::from_id_salt("git-repo-source").width(form::FIELD_MIN_WIDTH),
                git_source_mark(e.source),
                s.t(e.source.label_key()),
                |ui| {
                    for src in Source::all() {
                        form::mark_selectable_value(
                            ui,
                            &mut e.source,
                            src,
                            git_source_mark(src),
                            s.t(src.label_key()),
                        );
                    }
                },
            );
            ui.end_row();

            form::label(ui, &s.t("settings-git-repo-name"));
            let name = form::text_field(ui, &mut e.name, &s.t("settings-git-repo-name-hint"));
            take_focus(&mut state.focus_form, &name);
            ui.end_row();

            form::label(ui, &s.t("settings-git-repo-icon"));
            // An uploaded picture is the icon the tab, the sidebar and
            // the dashboard wear; it is kept beside the list under
            // <workspace>/git/icons/<id>.<ext> (owner's requirement,
            // 2026-10-29). The glyph picker below stays the fallback.
            ui.horizontal(|ui| {
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(36.0, 36.0), egui::Sense::hover());
                ui.painter().rect_filled(rect, 6.0, theme.surface);
                let image = s.git_repos.read().icon_file(&e.id);
                match &image {
                    Some(file) => {
                        if let Some(uri) = hs_ui::icons::image_uri(ui.ctx(), file) {
                            egui::Image::from_uri(uri)
                                .fit_to_exact_size(egui::vec2(32.0, 32.0))
                                .paint_at(ui, rect.shrink(2.0));
                        }
                    }
                    None => {
                        ui.painter().text(
                            rect.center(),
                            egui::Align2::CENTER_CENTER,
                            repo_icon(e),
                            egui::FontId::proportional(20.0),
                            theme.text_muted,
                        );
                    }
                }
                if let Some(src) = hs_core::file_dialog::one(
                    "settings-git-repo-icon",
                    form::button(
                        ui,
                        theme,
                        hs_ui::icons::ph::UPLOAD_SIMPLE,
                        &s.t("settings-git-repo-icon-upload"),
                    )
                    .clicked(),
                    || {
                        hs_core::file_dialog::Dialog::new()
                            .add_filter("Image", hs_core::workspace::ICON_EXTS)
                            .pick_file()
                    },
                ) {
                    // Copied on the blocking pool (BUG-0166).
                    let (repos, id) = (s.git_repos.clone(), e.id.clone());
                    let done = s.t("settings-git-repo-icon-set");
                    effects.push(SettingsEffect::FileCopied(
                        s.runtime.offload(move || {
                            repos
                                .read()
                                .set_icon(&id, &src)
                                .map(|_| done)
                                .map_err(|e| e.to_string())
                        }),
                        false,
                    ));
                }
                if image.is_some()
                    && form::button(
                        ui,
                        theme,
                        hs_ui::icons::ph::X,
                        &s.t("settings-git-repo-icon-remove"),
                    )
                    .clicked()
                {
                    s.git_repos.read().remove_icon(&e.id);
                }
            });
            ui.end_row();

            form::label(ui, "");
            let current = hs_ui::icons::named(&e.icon)
                .map(|g| format!("{g}  {}", e.icon))
                .unwrap_or_else(|| s.t("settings-git-repo-icon-auto"));
            egui::ComboBox::from_id_salt("git-repo-icon")
                .selected_text(current)
                .width(form::FIELD_MIN_WIDTH)
                .show_ui(ui, |ui| {
                    if hs_ui::form::selectable_label(
                        ui,
                        e.icon.is_empty(),
                        s.t("settings-git-repo-icon-auto"),
                    )
                    .clicked()
                    {
                        e.icon.clear();
                    }
                    for (key, glyph) in hs_ui::icons::REPO_ICONS {
                        if hs_ui::form::selectable_label(
                            ui,
                            e.icon == *key,
                            format!("{glyph}  {key}"),
                        )
                        .clicked()
                        {
                            e.icon = key.to_string();
                        }
                    }
                });
            ui.end_row();
            form::row_hint(ui, theme, &s.t("settings-git-repo-icon-hint"));

            if e.source != Source::Local {
                form::label(ui, &s.t("settings-git-repo-url"));
                form::text_field(ui, &mut e.url, &s.t("settings-git-repo-url-hint"));
                ui.end_row();

                form::label(ui, &s.t("settings-git-repo-credential"));
                let creds: Vec<(String, String, hs_core::git_hosts::HostKind)> = s
                    .git_credentials
                    .read()
                    .all()
                    .iter()
                    .map(|c| (c.id.clone(), c.label(), c.kind))
                    .collect();
                let current = creds.iter().find(|(id, ..)| *id == e.credential);
                // No credential is an anonymous, generic remote.
                let generic = hs_core::git_hosts::HostKind::Generic;
                let current_mark =
                    hs_ui::icons::git_host_icon(current.map_or(generic, |(.., k)| *k));
                let current = current
                    .map(|(_, n, _)| n.clone())
                    .unwrap_or_else(|| s.t("settings-git-repo-credential-none"));
                let grown = hs_ui::form::growing_combo(ui, egui::Id::new("git-repo-credential"))
                    .width(form::FIELD_MIN_WIDTH);
                form::mark_combo(
                    ui,
                    grown,
                    form::Mark::conn(current_mark, theme),
                    current,
                    |ui| {
                        if form::mark_selectable(
                            ui,
                            e.credential.is_empty(),
                            form::Mark::conn(hs_ui::icons::git_host_icon(generic), theme),
                            s.t("settings-git-repo-credential-none"),
                        )
                        .clicked()
                        {
                            e.credential.clear();
                        }
                        for (id, name, kind) in &creds {
                            if form::mark_selectable(
                                ui,
                                e.credential == *id,
                                form::Mark::conn(hs_ui::icons::git_host_icon(*kind), theme),
                                name,
                            )
                            .clicked()
                            {
                                e.credential = id.clone();
                                if let Some(c) = s.git_credentials.read().by_id(id) {
                                    e.host_url = c.host();
                                }
                            }
                        }
                    },
                );
                ui.end_row();

                form::label(ui, &s.t("settings-git-repo-project"));
                form::centred_row(ui, |ui| {
                    // Fetch Project asks the host for everything the
                    // credential can see; the dropdown is searched with
                    // the fuzzy matcher the palette uses.
                    let cred = s.git_credentials.read().by_id(&e.credential).cloned();
                    let lists = cred.as_ref().is_some_and(|c| c.kind.lists_projects());
                    let fetch = ui
                        .add_enabled_ui(lists && !state.repo_projects_busy, |ui| {
                            form::button(
                                ui,
                                theme,
                                hs_ui::icons::ph::CLOUD_ARROW_DOWN,
                                &s.t("settings-git-repo-fetch"),
                            )
                        })
                        .inner
                        .on_disabled_hover_text(s.t("settings-git-repo-fetch-first"))
                        .clicked();
                    if state.repo_projects_busy {
                        ui.spinner();
                    }
                    if let Some(list) = &state.repo_projects {
                        let shown = if e.project.is_empty() {
                            s.i18n.t_args(
                                "settings-git-repo-project-pick",
                                &[("count", &list.len().to_string())],
                            )
                        } else {
                            e.project.clone()
                        };
                        let mut chosen: Option<tool_git::hosts::Project> = None;
                        hs_ui::form::growing_combo(ui, egui::Id::new("git-repo-project"))
                            .selected_text(shown)
                            .width(360.0)
                            .show_ui(ui, |ui| {
                                ui.add(
                                    hs_ui::form::line_edit(&mut state.repo_project_filter)
                                        .hint_text(s.t("settings-git-repo-project-hint"))
                                        .desired_width(f32::INFINITY),
                                );
                                let needle = state.repo_project_filter.trim();
                                let order: Vec<usize> = if needle.is_empty() {
                                    (0..list.len()).collect()
                                } else {
                                    let items: Vec<(&str, Option<&str>)> = list
                                        .iter()
                                        .map(|p| {
                                            (p.full_name.as_str(), Some(p.description.as_str()))
                                        })
                                        .collect();
                                    hs_core::fuzzy::rank(needle, &items)
                                        .into_iter()
                                        .map(|m| m.index)
                                        .collect()
                                };
                                egui::ScrollArea::vertical()
                                    .max_height(320.0)
                                    .show(ui, |ui| {
                                        for i in order.into_iter().take(400) {
                                            let p = &list[i];
                                            let label = if p.private {
                                                format!(
                                                    "{} {}",
                                                    hs_ui::icons::ph::LOCK,
                                                    p.full_name
                                                )
                                            } else {
                                                p.full_name.clone()
                                            };
                                            let r = hs_ui::form::selectable_label(
                                                ui,
                                                e.project == p.full_name,
                                                label,
                                            );
                                            let r = if p.description.is_empty() {
                                                r
                                            } else {
                                                r.on_hover_text(&p.description)
                                            };
                                            if r.clicked() {
                                                chosen = Some(p.clone());
                                            }
                                        }
                                    });
                            });
                        if let Some(p) = chosen {
                            // The project fills what the form would ask
                            // for next: the URL, a name, and the folder
                            // under the default clone folder.
                            let name = p
                                .full_name
                                .rsplit('/')
                                .next()
                                .unwrap_or(&p.full_name)
                                .to_string();
                            if e.name.trim().is_empty()
                                || e.name == e.project.rsplit('/').next().unwrap_or("")
                            {
                                e.name = name.clone();
                            }
                            e.project = p.full_name.clone();
                            e.url = p.clone_url.clone();
                            // The host's picture becomes the icon, unless
                            // one was uploaded already (phase 6).
                            if !p.avatar_url.is_empty()
                                && s.git_repos.read().icon_file(&e.id).is_none()
                            {
                                let id = e.id.clone();
                                let url = p.avatar_url.clone();
                                let repos = s.git_repos.clone();
                                s.runtime.spawn(async move {
                                    let http = hs_core::ai::http_client();
                                    if let Ok((bytes, ext)) =
                                        tool_git::hosts::fetch_avatar(&http, &url).await
                                        && let Err(e) =
                                            repos.read().set_icon_bytes(&id, &ext, &bytes)
                                    {
                                        tracing::warn!("repository avatar not saved: {e}");
                                    }
                                });
                            }
                            let base = s.settings.read().git.clone_folder.clone();
                            if e.path.as_os_str().is_empty() && !base.trim().is_empty() {
                                e.path = std::path::PathBuf::from(base.trim()).join(&name);
                            }
                        }
                    }
                    if fetch && let Some(cred) = cred {
                        match tool_git::auth::resolve_cred(s, &cred) {
                            Err(err) => effects
                                .push(SettingsEffect::Toast(hs_core::tool::ToastLevel::Error, err)),
                            Ok(resolved) => {
                                let token = resolved.map(|r| r.token).unwrap_or_default();
                                let slot = state.repo_projects_slot.clone();
                                state.repo_projects_busy = true;
                                state.repo_project_filter.clear();
                                s.runtime.spawn(async move {
                                    let http = hs_core::ai::http_client();
                                    let r =
                                        tool_git::hosts::list_projects(&http, &cred, &token).await;
                                    *slot.lock() = Some(r);
                                });
                            }
                        }
                    }
                });
                ui.end_row();
            }

            form::label(ui, &s.t("settings-git-repo-path"));
            form::centred_row_wrapped(ui, |ui| {
                // The field leaves room for Browse, so the row stays inside
                // its card instead of pushing it to the window edge.
                let browse_w =
                    form::button_width(ui, hs_ui::icons::ph::FOLDER_OPEN, &s.t("browse"))
                        + ui.spacing().item_spacing.x;
                let w = (ui.available_width() - browse_w)
                    .clamp(form::FIELD_MIN_WIDTH, form::FIELD_MAX_WIDTH);
                let mut path = e.path.display().to_string();
                if form::text_field_width(ui, &mut path, "", w).changed() {
                    e.path = std::path::PathBuf::from(path);
                }
                if let Some(p) = hs_core::file_dialog::one(
                    "settings-git-repo-path",
                    form::button(ui, theme, hs_ui::icons::ph::FOLDER_OPEN, &s.t("browse"))
                        .clicked(),
                    || hs_core::file_dialog::Dialog::new().pick_folder(),
                ) {
                    // A different folder is a different repository: its
                    // name and language are read again.
                    let fresh = hs_core::git_repos::RepoEntry::for_path(&p);
                    if e.name.trim().is_empty() || e.name == fresh.name {
                        e.name = fresh.name;
                    }
                    e.language = fresh.language;
                    e.path = p;
                }
            });
            ui.end_row();

            form::label(ui, &s.t("settings-git-repo-language"));
            let current = if e.language.is_empty() {
                s.t("settings-project-language-auto")
            } else {
                let name = hs_core::projects::language_name(&e.language);
                if name.is_empty() {
                    e.language.clone()
                } else {
                    name.to_string()
                }
            };
            form::mark_combo(
                ui,
                egui::ComboBox::from_id_salt("git-repo-language").width(form::FIELD_MIN_WIDTH),
                form::Mark::conn(hs_ui::icons::language_conn_icon(&e.language), theme),
                current,
                |ui| {
                    if form::mark_selectable(
                        ui,
                        e.language.is_empty(),
                        form::Mark::conn(hs_ui::icons::language_conn_icon(""), theme),
                        s.t("settings-project-language-auto"),
                    )
                    .clicked()
                    {
                        e.language = hs_core::projects::detect_language(&e.path).to_string();
                    }
                    for (id, name) in hs_core::projects::LANGUAGES {
                        if form::mark_selectable(
                            ui,
                            e.language == *id,
                            form::Mark::conn(hs_ui::icons::language_conn_icon(id), theme),
                            *name,
                        )
                        .clicked()
                        {
                            e.language = id.to_string();
                        }
                    }
                },
            );
            ui.end_row();
        });
        let has_path = !e.path.as_os_str().is_empty();
        // A folder that is not a repository: for a host source Save
        // clones into it (it must not exist yet, as git requires); for
        // a local source it is simply not a repository.
        let will_clone = e.source != Source::Local && has_path && !e.is_cloned();
        if will_clone {
            form::hint(ui, theme, &s.t("settings-git-repo-will-clone"));
        } else if has_path && !e.is_cloned() {
            form::hint(ui, theme, &s.t("settings-git-repo-not-a-repo"));
        }
        // Save is disabled until the mandatory fields hold, and the hint
        // under it names what is missing (owner's requirement).
        let missing: Vec<String> = e.missing().iter().map(|k| s.t(k)).collect();
        let can_save = missing.is_empty() && (e.is_cloned() || will_clone) && !cloning;
        ui.horizontal(|ui| {
            let save_label = if will_clone {
                s.t("settings-git-repo-clone-and-save")
            } else {
                s.t("save")
            };
            if ui
                .add_enabled_ui(can_save, |ui| {
                    form::primary_button(
                        ui,
                        theme,
                        &format!("{} {}", hs_ui::icons::ph::FLOPPY_DISK, save_label),
                    )
                })
                .inner
                .clicked()
            {
                save = true;
            }
            if cloning {
                ui.spinner();
                ui.label(
                    egui::RichText::new(s.t("settings-git-repo-cloning")).color(theme.text_muted),
                );
            }
            if form::button(ui, theme, hs_ui::icons::ph::X, &s.t("close")).clicked() {
                close = true;
            }
            if !is_new {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if form::danger_button(
                        ui,
                        theme,
                        &format!("{} {}", hs_ui::icons::ph::TRASH, s.t("git-repo-remove")),
                    )
                    .clicked()
                    {
                        remove = true;
                    }
                });
            }
        });
        if !missing.is_empty() {
            form::hint(
                ui,
                theme,
                &s.i18n.t_args(
                    "settings-git-repo-missing",
                    &[("what", &missing.join(", "))],
                ),
            );
        }
    });
    if close {
        state.repo_draft = None;
        state.repo_selected = None;
    }
    if save && let Some(draft) = state.repo_draft.clone() {
        let mut entry = draft.entry;
        if entry.name.trim().is_empty() {
            entry.name = entry.label();
        }
        // A host source whose folder holds nothing yet: clone first, as a
        // Job with git's progress lines and cancel; the entry is recorded
        // when the clone lands (polled at the top of this function).
        if entry.source != Source::Local && !entry.is_cloned() {
            let resolved = match tool_git::auth::resolve(s, &entry.credential) {
                Ok(r) => r,
                Err(e) => {
                    effects.push(SettingsEffect::Toast(hs_core::tool::ToastLevel::Error, e));
                    return;
                }
            };
            let slot: Slot<Result<(), String>> = Default::default();
            let (url, dest) = (entry.url.clone(), entry.path.clone());
            // The token is for its own server (BUG-0200).
            let at = s
                .git_credentials
                .read()
                .by_id(&entry.credential)
                .map(|c| c.base_url.trim().to_string())
                .filter(|a| !a.is_empty())
                .unwrap_or_else(|| url.clone());
            let done = slot.clone();
            let title = s.i18n.t_args(
                "settings-git-repo-cloning-title",
                &[("name", &entry.label())],
            );
            s.jobs.spawn(title, "git", move |h| async move {
                let cancel = h.clone();
                let progress = h.clone();
                let r = tokio::task::spawn_blocking(move || {
                    tool_git::auth::with_env_at(&at, resolved.as_ref(), |env| {
                        hs_git::write::clone(
                            &url,
                            &dest,
                            None,
                            env,
                            &|| cancel.is_cancelled(),
                            &mut |line| progress.set_message(line.to_string()),
                        )
                        .map_err(|e| e.to_string())
                    })
                    .and_then(|r| r)
                })
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r);
                *done.lock() = Some(r.clone());
                r
            });
            state.repo_clone = Some((entry, slot));
            return;
        }
        if entry.language.trim().is_empty() {
            entry.language = hs_core::projects::detect_language(&entry.path).to_string();
        }
        let is_new = s.git_repos.read().by_id(&entry.id).is_none();
        match s.git_repos.write().upsert(entry.clone()) {
            Ok(()) => {
                state.repo_draft = None;
                state.repo_selected = None;
                effects.push(SettingsEffect::Toast(
                    hs_core::tool::ToastLevel::Success,
                    s.t("toast-saved"),
                ));
                if is_new {
                    register_repo_project(s, &entry, effects);
                    effects.push(SettingsEffect::OpenRepo(entry.path.clone()));
                }
            }
            Err(e) => effects.push(SettingsEffect::Toast(
                hs_core::tool::ToastLevel::Error,
                e.to_string(),
            )),
        }
    }
    if remove && let Some(draft) = state.repo_draft.clone() {
        effects.push(SettingsEffect::ConfirmRemoveRepo(
            draft.entry.id.clone(),
            draft.entry.label(),
        ));
    }
}

fn editor(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    state: &mut SettingsState,
    effects: &mut Vec<SettingsEffect>,
) {
    form::page_title(
        ui,
        theme,
        &s.t("settings-editor"),
        Some(&s.t("settings-editor-sub")),
    );
    project_list(ui, theme, s, state, effects);
    let mut settings = s.settings.write();
    let mut changed = false;
    form::section(ui, theme, &s.t("settings-section-editor-font"), |ui| {
        form::field_grid(ui, "editor-font", |ui| {
            form::label(ui, &s.t("settings-editor-font"));
            if font_combo(
                ui,
                s,
                "editor-font",
                &mut settings.editor.font_family,
                true,
                "",
            ) {
                effects.push(SettingsEffect::FontsChanged);
            }
            ui.end_row();
            form::label(ui, &s.t("settings-editor-font-size"));
            changed |= ui
                .add(hs_ui::scroll::Wheel(
                    egui::Slider::new(&mut settings.editor.font_size, 9.0..=28.0)
                        .step_by(0.5)
                        .suffix(" px"),
                ))
                .changed();
            ui.end_row();
            form::row_hint(ui, theme, &s.t("settings-editor-font-size-hint"));
        });
    });
    form::section(ui, theme, &s.t("settings-section-behaviour"), |ui| {
        form::field_grid(ui, "settings-editor-right-click-checks", |ui| {
            changed |= form::checkbox_row_with_description(
                ui,
                &mut settings.editor.right_click_copy_paste,
                &s.t("settings-editor-right-click"),
                &s.t("settings-terminal-right-click-hint"),
            )
            .changed();
            changed |= form::checkbox_row_with_description(
                ui,
                &mut settings.editor.minimap,
                &s.t("settings-editor-minimap"),
                &s.t("settings-editor-minimap-hint"),
            )
            .changed();
            changed |= form::checkbox_row(
                ui,
                &mut settings.editor.auto_reload,
                &s.t("settings-editor-auto-reload"),
            )
            .changed();
            changed |= form::checkbox_row_with_description(
                ui,
                &mut settings.editor.format_minified_on_open,
                &s.t("settings-editor-format-minified"),
                &s.t("settings-editor-format-minified-hint"),
            )
            .changed();
        });
    });
    form::section(ui, theme, &s.t("settings-section-on-save"), |ui| {
        form::field_grid(ui, "settings-editor-trim-checks", |ui| {
            changed |= form::checkbox_row(
                ui,
                &mut settings.editor.trim_trailing_whitespace,
                &s.t("settings-editor-trim"),
            )
            .changed();
            changed |= form::checkbox_row(
                ui,
                &mut settings.editor.insert_final_newline,
                &s.t("settings-editor-final-newline"),
            )
            .changed();
            changed |= form::checkbox_row_with_description(
                ui,
                &mut settings.editor.local_history,
                &s.t("settings-editor-local-history"),
                &s.t("settings-editor-local-history-hint"),
            )
            .changed();
            let editor = &mut settings.editor;
            let on = editor.local_history;
            for (label, unit, value, range) in [
                (
                    "settings-editor-local-history-days",
                    "settings-editor-local-history-days-unit",
                    &mut editor.local_history_days,
                    1..=365,
                ),
                (
                    "settings-editor-local-history-mb",
                    "settings-editor-local-history-mb-unit",
                    &mut editor.local_history_mb,
                    10..=10_000,
                ),
            ] {
                form::sub_label(ui, &s.t(label));
                let field = hs_ui::scroll::Wheel(
                    egui::DragValue::new(value)
                        .range(range)
                        .suffix(format!(" {}", s.t(unit))),
                );
                changed |= ui.add_enabled(on, field).changed();
                ui.end_row();
            }
        });
    });
    form::section(ui, theme, &s.t("settings-section-editor-terminal"), |ui| {
        form::field_grid(ui, "editor-terminal-shell", |ui| {
            form::label(ui, &s.t("settings-editor-terminal-shell"));
            let known = shells_now();
            let finding = known.is_none();
            let profiles = known.unwrap_or_default();
            let current = profiles
                .iter()
                .find(|p| p.id == settings.editor.terminal_profile)
                .map(|p| p.name.clone())
                .unwrap_or_else(|| s.t("settings-editor-terminal-shell-default"));
            // Each shell with its mark, the chosen one's in the box
            // (CR-0079, CR-0081).
            let default_mark = hs_ui::icons::ConnIcon::glyph(hs_ui::icons::ph::TERMINAL);
            let chosen = profiles
                .iter()
                .find(|p| p.id == settings.editor.terminal_profile)
                .map(|p| tool_terminal::shell_conn_icon(&p.id))
                .unwrap_or(default_mark);
            let grown =
                hs_ui::form::growing_combo(ui, egui::Id::new("editor-terminal-shell")).width(260.0);
            form::mark_combo(ui, grown, form::Mark::conn(chosen, theme), current, |ui| {
                changed |= form::mark_selectable_value(
                    ui,
                    &mut settings.editor.terminal_profile,
                    String::new(),
                    form::Mark::conn(default_mark, theme),
                    s.t("settings-editor-terminal-shell-default"),
                )
                .changed();
                for p in profiles.iter() {
                    changed |= form::mark_selectable_value(
                        ui,
                        &mut settings.editor.terminal_profile,
                        p.id.clone(),
                        form::Mark::conn(tool_terminal::shell_conn_icon(&p.id), theme),
                        &p.name,
                    )
                    .changed();
                }
            });
            ui.end_row();
            if finding {
                form::row_hint(ui, theme, &s.t("terminal-finding-shells"));
            }
            form::row_hint(ui, theme, &s.t("settings-editor-terminal-hint"));
        });
    });
    form::section(ui, theme, &s.t("settings-section-editor-build"), |ui| {
        form::field_grid(ui, "editor-build-tools", |ui| {
            form::label(ui, &s.t("settings-editor-maven"));
            changed |= ui
                .add(
                    hs_ui::form::line_edit(&mut settings.editor.maven_command)
                        .hint_text("mvn")
                        .desired_width(f32::INFINITY),
                )
                .changed();
            ui.end_row();
            form::label(ui, &s.t("settings-editor-gradle"));
            changed |= ui
                .add(
                    hs_ui::form::line_edit(&mut settings.editor.gradle_command)
                        .hint_text("gradle")
                        .desired_width(f32::INFINITY),
                )
                .changed();
            ui.end_row();
        });
        form::field_grid(ui, "settings-editor-prefer-wrapper-checks", |ui| {
            changed |= form::checkbox_row(
                ui,
                &mut settings.editor.prefer_wrapper,
                &s.t("settings-editor-prefer-wrapper"),
            )
            .changed();
            form::row_hint(ui, theme, &s.t("settings-editor-build-hint"));
        });
    });
    form::section(ui, theme, &s.t("settings-section-language-servers"), |ui| {
        form::field_grid(ui, "settings-editor-lsp-checks", |ui| {
            changed |= form::checkbox_row(
                ui,
                &mut settings.editor.lsp_enabled,
                &s.t("settings-editor-lsp"),
            )
            .changed();
            changed |= form::checkbox_row(
                ui,
                &mut settings.editor.completion_on_type,
                &s.t("settings-editor-complete-on-type"),
            )
            .changed();
            form::row_hint(ui, theme, &s.t("settings-editor-lsp-hint"));
        });
        // PATH is read once at start, but it can be read again: the button
        // does that and forgets what the table decided about each command.
        form::hint(ui, theme, &s.t("settings-editor-lsp-path-hint"));
        refresh_button(ui, theme, s);
        let known = hs_lsp::registry::DEFAULTS.iter().map(|l| Extension {
            language: l.language,
            command: l.command,
            args: l.args,
            install: l.install,
            install_command: l.install_command,
            install_url: l.install_url,
        });
        let rows = &mut settings.editor.language_servers;
        changed |= command_table(
            ui,
            theme,
            s,
            "settings-lsp-table",
            true,
            known,
            rows,
            effects,
        );
    });
    form::section(ui, theme, &s.t("settings-section-formatters"), |ui| {
        form::field_grid(ui, "settings-editor-format-checks", |ui| {
            changed |= form::checkbox_row(
                ui,
                &mut settings.editor.format_on_save,
                &s.t("settings-editor-format-on-save"),
            )
            .changed();
            form::row_hint(ui, theme, &s.t("settings-editor-format-on-save-hint"));
        });
        form::hint(ui, theme, &s.t("settings-editor-formatters-hint"));
        refresh_button(ui, theme, s);
        let known = tool_editor::formatter::DEFAULTS.iter().map(|f| Extension {
            language: f.language,
            command: f.command,
            args: f.args,
            install: f.install_command,
            install_command: f.install_command,
            install_url: f.install_url,
        });
        let rows = &mut settings.editor.formatters;
        changed |= command_table(
            ui,
            theme,
            s,
            "settings-formatters",
            false,
            known,
            rows,
            effects,
        );
    });
    form::section(ui, theme, &s.t("settings-section-snippets"), |ui| {
        changed |= snippet_list(ui, theme, s, state, &mut settings.editor.snippets);
    });
    form::section(ui, theme, &s.t("settings-section-debug-adapters"), |ui| {
        form::hint(ui, theme, &s.t("settings-editor-dap-hint"));
        form::hint(ui, theme, &s.t("settings-editor-dap-path-hint"));
        refresh_button(ui, theme, s);
        changed |= debug_adapter_table(ui, theme, s, &mut settings.editor.debug_adapters, effects);
    });
    if changed {
        effects.push(SettingsEffect::SettingsChanged);
    }
}

/// The button beside a "Not found" row: run the install command in a
/// terminal tab, or open the download page when no single command works
/// on every platform.
/// How wide the Command and Arguments fields may be in an extension table.
///
/// A command is often a full path once the default is replaced (a jdtls
/// launcher, a virtual environment's python) and the arguments can be a line
/// of them, so both want all the room the page can spare — but never more
/// than it has: a cell that asks for more than `available_width` makes the
/// panel grow every frame, and egui saves that runaway width with the
/// layout. Every future extension table should use this.
fn extension_field_widths(ui: &egui::Ui) -> (f32, f32) {
    // What the other three columns and the grid spacing need.
    const OTHER: f32 = 440.0;
    let spare = (ui.available_width() - OTHER).clamp(220.0, 700.0);
    (spare * 0.56, spare * 0.44)
}

/// **Refresh Status**: read `PATH` from the system again and forget what the
/// page decided about each command. Installing a server from a terminal does
/// not change this process's environment, so without this the table would go
/// on saying "Not found" until the next start.
fn refresh_extension_status(ui: &mut egui::Ui) {
    let changed = hs_core::env_path::refresh();
    LSP_ON_PATH.with(|c| *c.borrow_mut() = OnPath::default());
    DAP_ON_PATH.with(|c| *c.borrow_mut() = OnPath::default());
    let now = ui.input(|i| i.time);
    ui.ctx()
        .data_mut(|d| d.insert_temp(egui::Id::new(REFRESH_RESULT), (now, changed)));
    tracing::info!(path_changed = changed, "extension status refreshed");
}

/// When the last refresh happened and whether `PATH` had moved, so the
/// button can say what it did instead of appearing to do nothing.
const REFRESH_RESULT: &str = "settings-extensions-refresh-result";
/// How long that answer stays on screen.
const REFRESH_NOTE_SECS: f64 = 8.0;

/// The button that does it, for one extension section.
fn refresh_button(ui: &mut egui::Ui, theme: &Theme, s: &Services) {
    form::centred_row(ui, |ui| {
        if form::button(
            ui,
            theme,
            hs_ui::icons::ph::ARROWS_CLOCKWISE,
            &s.t("settings-extensions-refresh"),
        )
        .tip(s.t("settings-extensions-refresh-tip"))
        .clicked()
        {
            refresh_extension_status(ui);
        }
        let last: Option<(f64, bool)> = ui
            .ctx()
            .data_mut(|d| d.get_temp(egui::Id::new(REFRESH_RESULT)));
        let now = ui.input(|i| i.time);
        if let Some((at, changed)) = last
            && now - at < REFRESH_NOTE_SECS
        {
            let key = if changed {
                "settings-extensions-refresh-changed"
            } else {
                "settings-extensions-refresh-same"
            };
            ui.colored_label(
                if changed {
                    theme.success
                } else {
                    theme.text_muted
                },
                s.t(key),
            );
            // The note goes away on its own, so keep painting until it has.
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(500));
        }
    });
}

fn install_button(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    command: &str,
    url: &str,
    effects: &mut Vec<SettingsEffect>,
) {
    if command.is_empty() && url.is_empty() {
        return;
    }
    let tip = if command.is_empty() {
        s.i18n
            .t_args("editor-lsp-install-page-tip", &[("url", url)])
    } else {
        s.i18n
            .t_args("editor-lsp-install-run-tip", &[("command", command)])
    };
    if form::button(
        ui,
        theme,
        hs_ui::icons::ph::DOWNLOAD_SIMPLE,
        &s.t("editor-lsp-install"),
    )
    .tip(tip)
    .clicked()
    {
        if command.is_empty() {
            effects.push(SettingsEffect::OpenUrl(url.to_string()));
        } else {
            effects.push(SettingsEffect::RunInTerminal(command.to_string()));
        }
    }
}

/// One row per debug adapter: command and arguments (empty keeps the
/// built-in ones), on/off, and whether the command is on PATH.
fn debug_adapter_table(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    rows: &mut Vec<hs_core::settings::DebugAdapter>,
    effects: &mut Vec<SettingsEffect>,
) -> bool {
    use hs_core::settings::DebugAdapter;
    let mut changed = false;
    let (command_w, args_w) = extension_field_widths(ui);
    egui::Grid::new("settings-dap-table")
        .num_columns(5)
        .spacing([12.0, form::ROW_GAP])
        .striped(true)
        .show(ui, |ui| {
            for key in [
                "settings-editor-dap-adapter",
                "settings-editor-lsp-command",
                "settings-editor-lsp-args",
                "settings-editor-lsp-enabled",
                "settings-editor-lsp-status",
            ] {
                ui.label(
                    egui::RichText::new(s.t(key))
                        .strong()
                        .color(theme.text_muted),
                );
            }
            ui.end_row();
            for spec in hs_dap::adapters::ADAPTERS {
                let idx = rows.iter().position(|a| a.id == spec.id);
                let mut row = idx
                    .map(|i| rows[i].clone())
                    .unwrap_or_else(|| DebugAdapter {
                        id: spec.id.to_string(),
                        command: String::new(),
                        args: String::new(),
                        enabled: true,
                    });
                ui.label(format!("{}  ({})", spec.id, spec.languages.join(", ")));
                // A grid cell is as wide as its column was last frame, so a
                // desired_width alone is clamped to the old, narrow value and
                // never grows. The scope gives the cell the width instead.
                let r1 = ui
                    .scope(|ui| {
                        ui.set_min_width(command_w);
                        ui.add(
                            hs_ui::form::line_edit(&mut row.command)
                                .hint_text(spec.command)
                                .desired_width(command_w),
                        )
                    })
                    .inner;
                let r2 = ui
                    .scope(|ui| {
                        ui.set_min_width(args_w);
                        ui.add(
                            hs_ui::form::line_edit(&mut row.args)
                                .hint_text(spec.args.join(" "))
                                .desired_width(args_w),
                        )
                    })
                    .inner;
                let r3 = ui.checkbox(&mut row.enabled, "");
                let command = if row.command.trim().is_empty() {
                    spec.command.to_string()
                } else {
                    row.command.trim().to_string()
                };
                if !row.enabled {
                    ui.label(
                        egui::RichText::new(s.t("settings-editor-lsp-off")).color(theme.text_muted),
                    );
                } else {
                    // Java's debugger is a plugin beside the Java language
                    // server, not a program on PATH (FEAT-0193).
                    let found = if spec.id == "java-debug" {
                        DAP_ON_PATH.with(|c| {
                            c.borrow_mut().found("java-debug plugin", &s.runtime, |_| {
                                hs_lsp::registry::on_path("jdtls")
                                    .and_then(|exe| hs_lsp::registry::java_debug_plugin(&exe))
                                    .is_some()
                            })
                        })
                    } else {
                        DAP_ON_PATH.with(|c| {
                            c.borrow_mut().found(&command, &s.runtime, |c| {
                                hs_dap::adapters::on_path(c).is_some()
                            })
                        })
                    };
                    if found.is_none() {
                        looking_on_path(ui, theme, s);
                    } else if found == Some(true) {
                        ui.colored_label(
                            theme.success,
                            format!(
                                "{} {}",
                                hs_ui::icons::CHECK,
                                s.t("settings-editor-lsp-found")
                            ),
                        );
                    } else {
                        form::centred_row(ui, |ui| {
                            ui.colored_label(
                                theme.warning,
                                format!(
                                    "{} {}",
                                    hs_ui::icons::WARNING,
                                    s.t("settings-editor-lsp-not-found")
                                ),
                            )
                            .tip(s.i18n.t_args(
                                "settings-editor-lsp-install-tip",
                                &[("command", spec.install)],
                            ));
                            install_button(
                                ui,
                                theme,
                                s,
                                spec.install_command,
                                spec.install_url,
                                effects,
                            );
                        });
                    }
                }
                ui.end_row();
                if r1.changed() || r2.changed() || r3.changed() {
                    changed = true;
                    let is_default =
                        row.command.trim().is_empty() && row.args.trim().is_empty() && row.enabled;
                    match (idx, is_default) {
                        (Some(i), true) => {
                            rows.remove(i);
                        }
                        (Some(i), false) => rows[i] = row,
                        (None, true) => {}
                        (None, false) => rows.push(row),
                    }
                }
            }
        });
    changed
}

/// One row per language the editor knows a server for: command and
/// arguments (empty keeps the built-in ones), on/off, and whether the
/// command is on PATH. Returns true when a row changed.
/// Settings → Editor → Snippets: a row for each, which opens to its form.
fn snippet_list(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    state: &mut SettingsState,
    list: &mut Vec<hs_core::settings::Snippet>,
) -> bool {
    use hs_editor::languages::MENU;
    let mark = |language: &str| {
        let ext = MENU.iter().find(|m| m.0 == language).map_or("txt", |m| m.1);
        let picture = hs_ui::fileicons::for_file(&format!("a.{ext}"));
        form::Mark::image(egui::Image::new(picture))
    };
    let name_of = |snippet: &hs_core::settings::Snippet| match snippet.prefix.trim() {
        "" => s.t("settings-snippets-unnamed"),
        prefix => prefix.to_string(),
    };
    let mut changed = false;
    form::hint(ui, theme, &s.t("settings-snippets-hint"));
    ui.add_space(form::ROW_GAP);
    if list.is_empty() {
        form::hint(ui, theme, &s.t("settings-snippets-empty"));
        ui.add_space(form::ROW_GAP);
    }
    for (i, snippet) in list.iter_mut().enumerate() {
        let open = state.snippet_open == Some(i);
        form::centred_row(ui, |ui| {
            let name = name_of(snippet);
            // Delete first, at the right edge: one column for every row.
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if form::button(ui, theme, hs_ui::icons::TRASH, "")
                    .tip(s.t("settings-snippets-delete-tip"))
                    .clicked()
                {
                    state.snippet_remove = Some(i);
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    if form::mark_selectable(ui, open, mark(&snippet.language), name)
                        .tip(s.t("settings-snippets-open-tip"))
                        .clicked()
                    {
                        state.snippet_open = (!open).then_some(i);
                    }
                    let about = egui::RichText::new(&snippet.description).color(theme.text_muted);
                    ui.add(egui::Label::new(about).truncate());
                });
            });
        });
        ui.add_space(form::ROW_GAP);
        if !open {
            continue;
        }
        ui.indent(("snippet", i), |ui| {
            form::field_grid(ui, ("snippet-fields", i), |ui| {
                form::label(ui, &s.t("settings-snippets-language"));
                form::mark_combo(
                    ui,
                    egui::ComboBox::from_id_salt(("snippet-language", i))
                        .width(form::FIELD_MIN_WIDTH),
                    mark(&snippet.language),
                    snippet.language.clone(),
                    |ui| {
                        for (name, _) in MENU {
                            changed |= form::mark_selectable_value(
                                ui,
                                &mut snippet.language,
                                (*name).to_string(),
                                mark(name),
                                *name,
                            )
                            .changed();
                        }
                    },
                );
                ui.end_row();
                form::label(ui, &s.t("settings-snippets-prefix"));
                changed |= form::text_field(ui, &mut snippet.prefix, "").changed();
                ui.end_row();
                form::label(ui, &s.t("settings-snippets-description"));
                changed |= form::text_field(ui, &mut snippet.description, "").changed();
                ui.end_row();
                form::label(ui, &s.t("settings-snippets-body"));
                changed |= form::code_field(ui, &mut snippet.body, 6).changed();
                ui.end_row();
                form::row_hint(ui, theme, &s.t("settings-snippets-body-hint"));
            });
        });
        ui.add_space(form::ROW_GAP);
    }
    if form::button(
        ui,
        theme,
        hs_ui::icons::ph::PLUS,
        &s.t("settings-snippets-add"),
    )
    .clicked()
    {
        // Most often it is another one for the same language.
        let language = list
            .last()
            .map_or_else(|| "Rust".to_string(), |l| l.language.clone());
        list.push(hs_core::settings::Snippet {
            language,
            ..Default::default()
        });
        state.snippet_open = Some(list.len() - 1);
        changed = true;
    }
    if let Some(i) = state.snippet_remove {
        let name = list.get(i).map(name_of).unwrap_or_default();
        match hs_ui::dialog::confirm(
            ui.ctx(),
            theme,
            "settings-snippet-delete",
            &s.t("settings-snippets-delete-title"),
            &s.i18n
                .t_args("settings-snippets-delete-body", &[("name", &name)]),
            &s.t("delete"),
            &s.t("cancel"),
            true,
        ) {
            hs_ui::dialog::DialogResult::Ok => {
                if i < list.len() {
                    list.remove(i);
                    changed = true;
                }
                state.snippet_open = None;
                state.snippet_remove = None;
            }
            hs_ui::dialog::DialogResult::Cancel => state.snippet_remove = None,
            hs_ui::dialog::DialogResult::Open => {}
        }
    }
    changed
}

/// A command the Editor knows for a language: a language server, a
/// formatter.
struct Extension {
    language: &'static str,
    command: &'static str,
    args: &'static [&'static str],
    install: &'static str,
    install_command: &'static str,
    install_url: &'static str,
}

#[allow(clippy::too_many_arguments)] // two tables of one shape
fn command_table(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    id: &str,
    on_by_default: bool,
    known: impl Iterator<Item = Extension>,
    rows: &mut Vec<hs_core::settings::LanguageServer>,
    effects: &mut Vec<SettingsEffect>,
) -> bool {
    use hs_core::settings::LanguageServer;
    let mut changed = false;
    let mut seen: Vec<&str> = Vec::new();
    let (command_w, args_w) = extension_field_widths(ui);
    egui::Grid::new(id)
        .num_columns(5)
        .spacing([12.0, form::ROW_GAP])
        .striped(true)
        .show(ui, |ui| {
            for key in [
                "settings-editor-lsp-language",
                "settings-editor-lsp-command",
                "settings-editor-lsp-args",
                "settings-editor-lsp-enabled",
                "settings-editor-lsp-status",
            ] {
                ui.label(
                    egui::RichText::new(s.t(key))
                        .strong()
                        .color(theme.text_muted),
                );
            }
            ui.end_row();
            for spec in known {
                if seen.contains(&spec.language) {
                    continue;
                }
                seen.push(spec.language);
                let idx = rows.iter().position(|l| l.language == spec.language);
                let mut row = idx
                    .map(|i| rows[i].clone())
                    .unwrap_or_else(|| LanguageServer {
                        language: spec.language.to_string(),
                        command: String::new(),
                        args: String::new(),
                        enabled: on_by_default,
                    });
                ui.label(spec.language);
                // A grid cell is as wide as its column was last frame, so a
                // desired_width alone is clamped to the old, narrow value and
                // never grows. The scope gives the cell the width instead.
                let r1 = ui
                    .scope(|ui| {
                        ui.set_min_width(command_w);
                        ui.add(
                            hs_ui::form::line_edit(&mut row.command)
                                .hint_text(spec.command)
                                .desired_width(command_w),
                        )
                    })
                    .inner;
                let r2 = ui
                    .scope(|ui| {
                        ui.set_min_width(args_w);
                        ui.add(
                            hs_ui::form::line_edit(&mut row.args)
                                .hint_text(spec.args.join(" "))
                                .desired_width(args_w),
                        )
                    })
                    .inner;
                let r3 = ui.checkbox(&mut row.enabled, "");
                let command = if row.command.trim().is_empty() {
                    spec.command.to_string()
                } else {
                    row.command.trim().to_string()
                };
                if !row.enabled || command.is_empty() {
                    ui.label(
                        egui::RichText::new(s.t("settings-editor-lsp-off")).color(theme.text_muted),
                    );
                } else {
                    let found = LSP_ON_PATH.with(|c| {
                        c.borrow_mut().found(&command, &s.runtime, |c| {
                            hs_lsp::registry::on_path(c).is_some()
                        })
                    });
                    if found.is_none() {
                        looking_on_path(ui, theme, s);
                    } else if found == Some(true) {
                        ui.colored_label(
                            theme.success,
                            format!(
                                "{} {}",
                                hs_ui::icons::CHECK,
                                s.t("settings-editor-lsp-found")
                            ),
                        );
                    } else {
                        form::centred_row(ui, |ui| {
                            ui.colored_label(
                                theme.warning,
                                format!(
                                    "{} {}",
                                    hs_ui::icons::WARNING,
                                    s.t("settings-editor-lsp-not-found")
                                ),
                            )
                            .tip(s.i18n.t_args(
                                "settings-editor-lsp-install-tip",
                                &[("command", spec.install)],
                            ));
                            install_button(
                                ui,
                                theme,
                                s,
                                spec.install_command,
                                spec.install_url,
                                effects,
                            );
                        });
                    }
                }
                ui.end_row();
                if r1.changed() || r2.changed() || r3.changed() {
                    changed = true;
                    let is_default = row.command.trim().is_empty()
                        && row.args.trim().is_empty()
                        && row.enabled == on_by_default;
                    match (idx, is_default) {
                        (Some(i), true) => {
                            rows.remove(i);
                        }
                        (Some(i), false) => rows[i] = row,
                        (None, true) => {}
                        (None, false) => rows.push(row),
                    }
                }
            }
        });
    changed
}

/// Settings → Browser: defaults for new pages and the extra blocklist.
fn browser(ui: &mut egui::Ui, theme: &Theme, s: &Services, effects: &mut Vec<SettingsEffect>) {
    form::page_title(
        ui,
        theme,
        &s.t("settings-browser"),
        Some(&s.t("settings-browser-sub")),
    );
    let mut settings = s.settings.write();
    let mut changed = false;
    form::section(ui, theme, &s.t("settings-browser-section-pages"), |ui| {
        form::field_grid(ui, "browser-grid", |ui| {
            form::label(ui, &s.t("settings-browser-home"));
            changed |= form::text_field(ui, &mut settings.browser.home_url, "https://…").changed();
            ui.end_row();
        });
        form::field_grid(ui, "settings-browser-adblock-checks", |ui| {
            changed |= form::checkbox_row(
                ui,
                &mut settings.browser.adblock,
                &s.t("settings-browser-adblock"),
            )
            .changed();
            changed |= form::checkbox_row(
                ui,
                &mut settings.browser.javascript,
                &s.t("settings-browser-js"),
            )
            .changed();
            changed |= form::checkbox_row(
                ui,
                &mut settings.browser.dark,
                &s.t("settings-browser-dark"),
            )
            .changed();
            form::row_hint(ui, theme, &s.t("settings-browser-pages-hint"));
        });
        form::field_grid(ui, "settings-browser-devtools-panel-checks", |ui| {
            changed |= form::checkbox_row(
                ui,
                &mut settings.browser.devtools_panel,
                &s.t("settings-browser-devtools-panel"),
            )
            .changed();
            form::control_row(ui, |ui| {
                form::note(
                    ui,
                    theme,
                    hs_ui::icons::ph::WARNING,
                    &s.t("settings-browser-devtools-panel-hint"),
                );
            });
        });
    });
    form::section(ui, theme, &s.t("settings-browser-section-favbar"), |ui| {
        form::field_grid(ui, "settings-browser-favbar-checks", |ui| {
            changed |= form::checkbox_row_with_description(
                ui,
                &mut settings.browser.favorites_bar,
                &s.t("settings-browser-favbar"),
                &s.t("settings-browser-favbar-hint"),
            )
            .changed();
        });
    });
    form::section(
        ui,
        theme,
        &s.t("settings-browser-section-blocklist"),
        |ui| {
            let mut text = settings.browser.blocklist.join("\n");
            // A fixed six rows that scroll, not a box that grows with the
            // list: a long blocklist pushed everything under it off the
            // page (owner's report, CR-0028).
            const ROWS: f32 = 132.0;
            let edited = egui::ScrollArea::vertical()
                .id_salt("settings-browser-blocklist")
                .max_height(ROWS)
                .min_scrolled_height(ROWS)
                .show(ui, |ui| {
                    ui.add(
                        egui::TextEdit::multiline(&mut text)
                            .hint_text("ads.example.com")
                            .font(egui::TextStyle::Monospace)
                            .desired_width(f32::INFINITY)
                            .desired_rows(6),
                    )
                })
                .inner;
            if edited.changed() {
                settings.browser.blocklist = text
                    .lines()
                    .map(|l| l.trim().to_string())
                    .filter(|l| !l.is_empty())
                    .collect();
                changed = true;
            }
            form::hint(ui, theme, &s.t("settings-browser-blocklist-hint"));
        },
    );
    if changed {
        effects.push(SettingsEffect::SettingsChanged);
    }
}

/// Settings → API Client: the proxy every request goes through unless its
/// own Settings tab says otherwise (docs/tools/api-client.md, the proxy
/// addendum).
fn api(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    state: &mut SettingsState,
    effects: &mut Vec<SettingsEffect>,
) {
    use hs_core::secrets::SecretRef;
    use hs_core::settings::ProxyMode;
    form::page_title(
        ui,
        theme,
        &s.t("settings-api"),
        Some(&s.t("settings-api-sub")),
    );
    let mut proxy = s.settings.read().api.proxy.clone();
    let before = proxy.clone();
    let mode_key = |m: ProxyMode| match m {
        ProxyMode::System => "settings-api-proxy-system",
        ProxyMode::None => "settings-api-proxy-none",
        ProxyMode::Custom => "settings-api-proxy-custom",
    };
    form::section(ui, theme, &s.t("settings-api-proxy"), |ui| {
        form::field_grid(ui, "settings-api-proxy", |ui| {
            form::label(ui, &s.t("settings-api-proxy-mode"));
            egui::ComboBox::from_id_salt("settings-api-proxy-mode")
                .width(form::FIELD_MIN_WIDTH)
                .selected_text(s.t(mode_key(proxy.mode)))
                .show_ui(ui, |ui| {
                    for m in [ProxyMode::System, ProxyMode::None, ProxyMode::Custom] {
                        form::selectable_value(ui, &mut proxy.mode, m, s.t(mode_key(m)));
                    }
                });
            ui.end_row();
            form::row_hint(
                ui,
                theme,
                &s.t(match proxy.mode {
                    ProxyMode::System => "settings-api-proxy-system-hint",
                    ProxyMode::None => "settings-api-proxy-none-hint",
                    ProxyMode::Custom => "settings-api-proxy-custom-hint",
                }),
            );
            if proxy.mode != ProxyMode::Custom {
                return;
            }
            form::label(ui, &s.t("settings-api-proxy-url"));
            form::text_field(ui, &mut proxy.url, "http://127.0.0.1:3128");
            ui.end_row();
            form::label(ui, &s.t("settings-api-proxy-user"));
            form::text_field(ui, &mut proxy.user, "");
            ui.end_row();
            form::label(ui, &s.t("settings-api-proxy-password"));
            form::centred_row(ui, |ui| {
                if let Some(stored) = SecretRef::parse(&proxy.password) {
                    ui.colored_label(
                        theme.success,
                        format!("{} {}", hs_ui::icons::LOCK, s.t("conn-ssh-secret-stored")),
                    );
                    ui.add_space(form::BUTTON_GAP);
                    if form::button(
                        ui,
                        theme,
                        hs_ui::icons::ph::TRASH,
                        &s.t("settings-api-proxy-password-remove"),
                    )
                    .clicked()
                    {
                        // The vault's entry goes with the reference, so
                        // nothing is left that no setting points at.
                        if s.secrets.is_locked() {
                            effects.push(SettingsEffect::Toast(
                                hs_core::tool::ToastLevel::Warning,
                                s.t("settings-api-proxy-unlock"),
                            ));
                        } else {
                            match s.secrets.delete(&stored) {
                                Ok(()) => proxy.password.clear(),
                                Err(e) => effects.push(SettingsEffect::Toast(
                                    hs_core::tool::ToastLevel::Error,
                                    e.to_string(),
                                )),
                            }
                        }
                    }
                } else {
                    let typed = form::secret_field(
                        ui,
                        &mut state.api_proxy_password,
                        &s.t("settings-api-proxy-password-hint"),
                        form::FIELD_MIN_WIDTH,
                    );
                    ui.add_space(form::BUTTON_GAP);
                    let enter = typed.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    let store = ui
                        .add_enabled(!state.api_proxy_password.is_empty(), |ui: &mut egui::Ui| {
                            form::button(
                                ui,
                                theme,
                                hs_ui::icons::ph::LOCK_KEY,
                                &s.t("settings-api-proxy-password-store"),
                            )
                        })
                        .clicked();
                    if (store || enter) && !state.api_proxy_password.is_empty() {
                        let mut value = state.api_proxy_password.clone();
                        if store_typed_secrets(
                            s,
                            "API Client proxy",
                            [("password", &mut value)],
                            effects,
                        ) && SecretRef::parse(&value).is_some()
                        {
                            proxy.password = value;
                            state.api_proxy_password.clear();
                        }
                    }
                }
            });
            ui.end_row();
            form::label(ui, &s.t("settings-api-proxy-no-proxy"));
            form::text_field(
                ui,
                &mut proxy.no_proxy,
                "localhost, .example.com, 10.0.0.0/8",
            );
            ui.end_row();
            form::row_hint(ui, theme, &s.t("settings-api-proxy-no-proxy-hint"));
        });
    });
    let was_on = s.settings.read().api.cookies;
    let mut cookies = was_on;
    form::section(ui, theme, &s.t("settings-api-cookies"), |ui| {
        form::field_grid(ui, "settings-api-cookies", |ui| {
            form::label(ui, &s.t("settings-api-cookies-on"));
            ui.checkbox(&mut cookies, "");
            ui.end_row();
            form::row_hint(ui, theme, &s.t("settings-api-cookies-hint"));
        });
    });
    let certs_before = s.settings.read().api.certificates.clone();
    let mut certs = certs_before.clone();
    api_certificates(ui, theme, s, state, &mut certs, effects);
    if proxy != before || cookies != was_on || certs != certs_before {
        let mut settings = s.settings.write();
        settings.api.proxy = proxy;
        settings.api.cookies = cookies;
        settings.api.certificates = certs;
        drop(settings);
        effects.push(SettingsEffect::SettingsChanged);
    }
}

/// A path field with its Browse button, which leaves the button room.
fn api_cert_path(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    key: (&str, usize),
    path: &mut String,
    hint: &str,
    filter: (&'static str, &'static [&'static str]),
) {
    form::centred_row_wrapped(ui, |ui| {
        let browse = s.t("conn-ssh-browse");
        let room = ui.available_width()
            - form::button_width(ui, hs_ui::icons::ph::FOLDER_OPEN, &browse)
            - form::BUTTON_GAP;
        form::text_field_width(
            ui,
            path,
            hint,
            room.clamp(form::FIELD_MIN_WIDTH, form::FIELD_MAX_WIDTH),
        );
        if let Some(p) = hs_core::file_dialog::one(
            key,
            form::button(ui, theme, hs_ui::icons::ph::FOLDER_OPEN, &browse).clicked(),
            || {
                hs_core::file_dialog::Dialog::new()
                    .add_filter(filter.0, filter.1)
                    .pick_file()
            },
        ) {
            *path = p.to_string_lossy().to_string();
        }
    });
}

/// Settings → API Client → Client Certificates
/// (docs/tools/api-client.md, the certificates addendum).
fn api_certificates(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    state: &mut SettingsState,
    certs: &mut Vec<hs_core::settings::ApiCertificate>,
    effects: &mut Vec<SettingsEffect>,
) {
    use hs_core::secrets::SecretRef;
    state
        .api_cert_passphrases
        .resize(certs.len(), String::new());
    form::section(ui, theme, &s.t("settings-api-certs"), |ui| {
        form::hint(ui, theme, &s.t("settings-api-certs-hint"));
        if certs.is_empty() {
            ui.add_space(form::ROW_GAP);
            form::hint(ui, theme, &s.t("settings-api-certs-empty"));
        }
        let mut remove = None;
        for (i, cert) in certs.iter_mut().enumerate() {
            let n = (i + 1).to_string();
            form::subsection(
                ui,
                theme,
                &s.i18n
                    .t_args("settings-api-cert-title", &[("n", n.as_str())]),
            );
            form::field_grid(ui, ("settings-api-cert", i), |ui| {
                form::label(ui, &s.t("settings-api-cert-host"));
                form::text_field(ui, &mut cert.host, "api.example.com");
                ui.end_row();
                form::row_hint(ui, theme, &s.t("settings-api-cert-host-hint"));
                form::label(ui, &s.t("settings-api-cert-file"));
                api_cert_path(
                    ui,
                    theme,
                    s,
                    ("settings-api-cert-file", i),
                    &mut cert.cert,
                    "client.pem",
                    ("Certificate", &["pem", "crt", "cer", "pfx", "p12"]),
                );
                ui.end_row();
                form::row_hint(ui, theme, &s.t("settings-api-cert-file-hint"));
                form::label(ui, &s.t("settings-api-cert-key"));
                api_cert_path(
                    ui,
                    theme,
                    s,
                    ("settings-api-cert-key", i),
                    &mut cert.key,
                    "client.key",
                    ("PEM", &["key", "pem"]),
                );
                ui.end_row();
                form::row_hint(ui, theme, &s.t("settings-api-cert-key-hint"));
                form::label(ui, &s.t("settings-api-cert-passphrase"));
                form::centred_row(ui, |ui| {
                    if let Some(stored) = SecretRef::parse(&cert.passphrase) {
                        ui.colored_label(
                            theme.success,
                            format!("{} {}", hs_ui::icons::LOCK, s.t("conn-ssh-secret-stored")),
                        );
                        ui.add_space(form::BUTTON_GAP);
                        if form::button(
                            ui,
                            theme,
                            hs_ui::icons::ph::TRASH,
                            &s.t("settings-api-proxy-password-remove"),
                        )
                        .clicked()
                            && api_cert_forget(s, &stored, effects)
                        {
                            cert.passphrase.clear();
                        }
                    } else {
                        let typed = &mut state.api_cert_passphrases[i];
                        let field = form::secret_field(
                            ui,
                            typed,
                            &s.t("settings-api-cert-passphrase-hint"),
                            form::FIELD_MIN_WIDTH,
                        );
                        ui.add_space(form::BUTTON_GAP);
                        let enter =
                            field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        let store = ui
                            .add_enabled(!typed.is_empty(), |ui: &mut egui::Ui| {
                                form::button(
                                    ui,
                                    theme,
                                    hs_ui::icons::ph::LOCK_KEY,
                                    &s.t("settings-api-proxy-password-store"),
                                )
                            })
                            .clicked();
                        if (store || enter) && !typed.is_empty() {
                            let mut value = typed.clone();
                            if store_typed_secrets(
                                s,
                                "API Client certificate",
                                [("passphrase", &mut value)],
                                effects,
                            ) && SecretRef::parse(&value).is_some()
                            {
                                cert.passphrase = value;
                                typed.clear();
                            }
                        }
                    }
                });
                ui.end_row();
                form::label(ui, &s.t("settings-api-cert-ca"));
                api_cert_path(
                    ui,
                    theme,
                    s,
                    ("settings-api-cert-ca", i),
                    &mut cert.ca,
                    "company-ca.pem",
                    ("PEM", &["pem", "crt", "cer"]),
                );
                ui.end_row();
                form::row_hint(ui, theme, &s.t("settings-api-cert-ca-hint"));
            });
            ui.add_space(form::ROW_GAP);
            if form::button(
                ui,
                theme,
                hs_ui::icons::ph::TRASH,
                &s.t("settings-api-cert-remove"),
            )
            .clicked()
            {
                remove = Some(i);
            }
        }
        // An entry with nothing in it goes at once; any other is asked
        // about first.
        if let Some(i) = remove
            && certs[i] != hs_core::settings::ApiCertificate::default()
        {
            state.api_cert_confirm_remove = remove.take();
        }
        if let Some(i) = state.api_cert_confirm_remove {
            let host = certs.get(i).map(|c| c.host.trim().to_string());
            let n = (i + 1).to_string();
            match hs_ui::dialog::confirm(
                ui.ctx(),
                theme,
                "api-cert-remove",
                &s.i18n
                    .t_args("settings-api-cert-remove-title", &[("n", n.as_str())]),
                &s.i18n.t_args(
                    "settings-api-cert-remove-body",
                    &[(
                        "host",
                        host.as_deref().filter(|h| !h.is_empty()).unwrap_or("-"),
                    )],
                ),
                &s.t("settings-api-proxy-password-remove"),
                &s.t("cancel"),
                true,
            ) {
                hs_ui::dialog::DialogResult::Ok => {
                    state.api_cert_confirm_remove = None;
                    remove = host.is_some().then_some(i);
                }
                hs_ui::dialog::DialogResult::Cancel => state.api_cert_confirm_remove = None,
                hs_ui::dialog::DialogResult::Open => {}
            }
        }
        // The passphrase goes with its entry, so the vault keeps nothing
        // that no setting points at.
        if let Some(i) = remove {
            let stored = SecretRef::parse(&certs[i].passphrase);
            if stored.is_none_or(|r| api_cert_forget(s, &r, effects)) {
                certs.remove(i);
                state.api_cert_passphrases.remove(i);
            }
        }
        ui.add_space(form::ROW_GAP);
        if form::button(
            ui,
            theme,
            hs_ui::icons::ph::PLUS,
            &s.t("settings-api-cert-add"),
        )
        .clicked()
        {
            certs.push(hs_core::settings::ApiCertificate::default());
        }
    });
}

/// Delete a stored passphrase from the vault; false, with a toast, when
/// it could not be.
fn api_cert_forget(
    s: &Services,
    stored: &hs_core::secrets::SecretRef,
    effects: &mut Vec<SettingsEffect>,
) -> bool {
    if s.secrets.is_locked() {
        effects.push(SettingsEffect::Toast(
            hs_core::tool::ToastLevel::Warning,
            s.t("settings-api-cert-unlock"),
        ));
        return false;
    }
    match s.secrets.delete(stored) {
        Ok(()) => true,
        Err(e) => {
            effects.push(SettingsEffect::Toast(
                hs_core::tool::ToastLevel::Error,
                e.to_string(),
            ));
            false
        }
    }
}

/// The third-party inventory shown on About. It lives at the repository root
/// and is compiled in so an installed copy can show it without the source
/// tree (docs/03 §7, `THIRD_PARTY_NOTICES.md`).
const THIRD_PARTY_NOTICES: &str = include_str!("../../../THIRD_PARTY_NOTICES.md");

fn about(ui: &mut egui::Ui, theme: &Theme, s: &Services, effects: &mut Vec<SettingsEffect>) {
    form::page_title(
        ui,
        theme,
        &s.t("app-name"),
        Some(&s.t("settings-about-sub")),
    );
    updates(ui, theme, s, effects);
    form::section(ui, theme, &s.t("settings-about-credits"), |ui| {
        form::field_grid(ui, "about", |ui| {
            form::label(ui, &s.t("settings-about-signing-key"));
            ui.vertical(|ui| {
                for k in hs_core::update::SIGNING_KEYS {
                    ui.monospace(*k);
                }
            });
            ui.end_row();
            form::label(ui, &s.t("settings-about-project"));
            ui.hyperlink(hs_core::update::FORGE_URL);
            ui.end_row();
        });
        form::hint(ui, theme, &s.t("settings-about-license"));
        form::hint(ui, theme, &s.t("settings-about-fonts"));
        form::hint(ui, theme, &s.t("settings-about-icons"));
    });
    egui::CollapsingHeader::new(s.t("settings-about-notices"))
        .id_salt("about-notices")
        .show(ui, |ui| {
            let mut text = THIRD_PARTY_NOTICES;
            ui.add(
                egui::TextEdit::multiline(&mut text)
                    .desired_width(f32::INFINITY)
                    .interactive(false),
            );
        });
}

/// SSH host form (docs/tools/ssh-sftp.md §4) bound to the profile's `[ssh]`
/// table. Secrets typed here go to the vault on save and are kept as refs.
fn ssh_form(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    draft: &mut ConnectionProfile,
    scratch: &mut String,
    effects: &mut Vec<SettingsEffect>,
) {
    use hs_ssh::SshFields;
    use hs_ui::varfield;
    let mut f = SshFields::from_table(&draft.fields);
    let mut changed = false;
    // Variables for `{{ }}` autocomplete, from the connection's environment
    // (or the active one). New keys the user adds inline are collected and
    // written back afterwards.
    let vars = s
        .environments
        .read()
        .available_vars(draft.environment.as_deref());
    let mut new_vars: Vec<(String, String)> = Vec::new();
    form::section(ui, theme, &s.t("conn-ssh-section-host"), |ui| {
        form::field_grid(ui, "ssh-host", |ui| {
            form::label(ui, &s.t("conn-ssh-host"));
            hs_ui::form::centred_row(ui, |ui| {
                let o = varfield::var_field_width(
                    ui,
                    theme,
                    "ssh-host-var",
                    &mut f.host,
                    "web-01.example.com",
                    &vars,
                    320.0,
                );
                changed |= o.changed;
                if let Some(kv) = o.add_var {
                    new_vars.push(kv);
                }
                ui.label(s.t("conn-ssh-port"));
                let mut port = f.port as i64;
                if ui
                    .add(hs_ui::scroll::Wheel(
                        egui::DragValue::new(&mut port).range(1..=65535),
                    ))
                    .changed()
                {
                    f.port = port as u16;
                    changed = true;
                }
            });
            ui.end_row();
            form::label(ui, &s.t("conn-ssh-user"));
            let o = varfield::var_field(ui, theme, "ssh-user-var", &mut f.user, "ubuntu", &vars);
            changed |= o.changed;
            if let Some(kv) = o.add_var {
                new_vars.push(kv);
            }
            ui.end_row();
            form::label(ui, &s.t("conn-ssh-remote-dir"));
            let o = varfield::var_field(
                ui,
                theme,
                "ssh-remote-var",
                &mut f.remote_dir,
                "/var/www",
                &vars,
            );
            changed |= o.changed;
            if let Some(kv) = o.add_var {
                new_vars.push(kv);
            }
            ui.end_row();
            form::label(ui, &s.t("conn-ssh-startup"));
            let o = varfield::var_field(
                ui,
                theme,
                "ssh-startup-var",
                &mut f.startup_command,
                "",
                &vars,
            );
            changed |= o.changed;
            if let Some(kv) = o.add_var {
                new_vars.push(kv);
            }
            ui.end_row();
            form::row_hint(ui, theme, &s.t("conn-ssh-startup-hint"));
        });
    });
    if !new_vars.is_empty() {
        let mut envs = s.environments.write();
        for (k, v) in &new_vars {
            match envs.set_var(draft.environment.as_deref(), k, v) {
                Ok(()) => effects.push(SettingsEffect::Toast(
                    hs_core::tool::ToastLevel::Success,
                    s.i18n.t_args("env-var-added", &[("key", k)]),
                )),
                Err(e) => effects.push(SettingsEffect::Toast(
                    hs_core::tool::ToastLevel::Error,
                    e.to_string(),
                )),
            }
        }
        drop(envs);
        effects.push(SettingsEffect::EnvironmentsChanged);
    }
    form::section(ui, theme, &s.t("conn-ssh-section-auth"), |ui| {
        form::field_grid(ui, "ssh-auth", |ui| {
            form::label(ui, &s.t("conn-ssh-auth"));
            egui::ComboBox::from_id_salt("ssh-auth-kind")
                .width(form::FIELD_MIN_WIDTH)
                .selected_text(s.t(match f.auth.as_str() {
                    "key" => "conn-ssh-auth-key",
                    "agent" => "conn-ssh-auth-agent",
                    _ => "conn-ssh-auth-password",
                }))
                .show_ui(ui, |ui| {
                    for (id, key) in [
                        ("password", "conn-ssh-auth-password"),
                        ("key", "conn-ssh-auth-key"),
                        ("agent", "conn-ssh-auth-agent"),
                    ] {
                        if hs_ui::form::selectable_label(ui, f.auth == id, s.t(key)).clicked() {
                            f.auth = id.into();
                            changed = true;
                        }
                    }
                });
            ui.end_row();
            match f.auth.as_str() {
                "key" => {
                    form::label(ui, &s.t("conn-ssh-key-path"));
                    ui.horizontal(|ui| {
                        changed |=
                            form::text_field_width(ui, &mut f.key_path, "~/.ssh/id_ed25519", 320.0)
                                .changed();
                        if let Some(p) = hs_core::file_dialog::one(
                            "settings-ssh-key",
                            form::button(
                                ui,
                                theme,
                                hs_ui::icons::ph::FOLDER_OPEN,
                                &s.t("conn-ssh-browse"),
                            )
                            .clicked(),
                            || hs_core::file_dialog::Dialog::new().pick_file(),
                        ) {
                            f.key_path = p.to_string_lossy().to_string();
                            changed = true;
                        }
                    });
                    ui.end_row();
                    form::label(ui, &s.t("conn-ssh-key-passphrase"));
                    changed |= secret_field(
                        ui,
                        theme,
                        s,
                        "ssh-passphrase",
                        &mut f.key_passphrase,
                        scratch,
                        1,
                    );
                    ui.end_row();
                }
                "agent" => {
                    form::label(ui, "");
                    form::hint(ui, theme, &s.t("conn-ssh-agent-hint"));
                    ui.end_row();
                }
                _ => {
                    form::label(ui, &s.t("conn-ssh-password"));
                    changed |=
                        secret_field(ui, theme, s, "ssh-password", &mut f.password, scratch, 0);
                    ui.end_row();
                }
            }
            form::row_hint(ui, theme, &s.t("conn-ssh-secret-hint"));
        });
    });
    if changed {
        f.write_into(&mut draft.fields);
    }
    let _ = effects;
}

/// Move secrets the user typed into a profile form into the vault, leaving
/// `secret:<id>` references in the profile.
/// Move typed secrets into the vault. Returns false when one could not be
/// stored (vault locked, write failed): the caller must not save the
/// profile then, or the typed text would reach the TOML file in plaintext.
/// `{{variables}}` are references, not secrets, and stay as typed.
/// Takes any iterable of `(what it is, the value)`: an array at a call
/// site that knows its fields, or a `Vec` from a type that owns the list
/// of which of its own fields are sensitive (`ContainerFields`). The
/// second form matters - a field added to such a type later is covered
/// without anyone remembering to edit this call.
pub(crate) fn store_typed_secrets<'a>(
    s: &Services,
    profile_name: &str,
    fields: impl IntoIterator<Item = (&'a str, &'a mut String)>,
    effects: &mut Vec<SettingsEffect>,
) -> bool {
    let mut ok = true;
    for (label, v) in fields {
        if v.is_empty()
            || hs_core::secrets::SecretRef::parse(v).is_some()
            || (v.trim().starts_with("{{") && v.trim().ends_with("}}"))
        {
            continue;
        }
        if s.secrets.is_locked() {
            effects.push(SettingsEffect::Toast(
                hs_core::tool::ToastLevel::Warning,
                s.t("settings-vault-unlock-first"),
            ));
            ok = false;
            continue;
        }
        match s.secrets.create(
            &format!("{profile_name}: {label}"),
            &SecretString::from(v.clone()),
        ) {
            Ok(r) => *v = r.to_string_ref(),
            Err(e) => {
                effects.push(SettingsEffect::Toast(
                    hs_core::tool::ToastLevel::Error,
                    e.to_string(),
                ));
                ok = false;
            }
        }
    }
    ok
}

/// The `kind = "s3"` form: provider preset, endpoint, region, keys (into
/// the vault on save), path style, default bucket.
fn s3_form(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    draft: &mut ConnectionProfile,
    scratch: &mut String,
) {
    use hs_core::objstore::profile::{PROVIDERS, provider_label, provider_preset};
    let mut f = S3Fields::from_table(&draft.fields);
    let mut changed = false;
    form::section(ui, theme, &s.t("conn-s3-section-endpoint"), |ui| {
        form::field_grid(ui, "s3-endpoint", |ui| {
            form::label(ui, &s.t("conn-s3-provider"));
            let label = provider_label(&f.provider).to_string();
            form::mark_combo(
                ui,
                egui::ComboBox::from_id_salt("s3-provider").width(form::FIELD_MIN_WIDTH),
                form::Mark::conn(hs_ui::icons::s3_provider_icon(&f.provider), theme),
                label,
                |ui| {
                    for p in PROVIDERS {
                        let mark = form::Mark::conn(hs_ui::icons::s3_provider_icon(p), theme);
                        if form::mark_selectable(ui, f.provider == *p, mark, provider_label(p))
                            .clicked()
                            && f.provider != *p
                        {
                            f.provider = (*p).to_string();
                            let (endpoint, path_style) = provider_preset(p);
                            f.endpoint = endpoint.to_string();
                            f.path_style = path_style;
                            changed = true;
                        }
                    }
                },
            );
            ui.end_row();
            form::label(ui, &s.t("conn-s3-endpoint"));
            changed |=
                form::text_field(ui, &mut f.endpoint, &s.t("conn-s3-endpoint-hint")).changed();
            ui.end_row();
            form::row_hint(ui, theme, &s.t("conn-s3-endpoint-help"));
            form::label(ui, &s.t("conn-s3-region"));
            changed |= form::text_field(ui, &mut f.region, "us-east-1").changed();
            ui.end_row();
            changed |=
                form::checkbox_row(ui, &mut f.path_style, &s.t("conn-s3-path-style")).changed();
            form::label(ui, &s.t("conn-s3-default-bucket"));
            changed |= form::text_field(ui, &mut f.default_bucket, "").changed();
            ui.end_row();
        });
    });
    form::section(ui, theme, &s.t("conn-ssh-section-auth"), |ui| {
        form::field_grid(ui, "s3-auth", |ui| {
            form::label(ui, &s.t("conn-s3-access-key"));
            changed |= form::text_field(ui, &mut f.access_key, "AKIA…").changed();
            ui.end_row();
            form::label(ui, &s.t("conn-s3-secret-key"));
            changed |= secret_field(ui, theme, s, "s3-secret", &mut f.secret_key, scratch, 0);
            ui.end_row();
            form::label(ui, &s.t("conn-s3-session-token"));
            changed |= secret_field(ui, theme, s, "s3-token", &mut f.session_token, scratch, 1);
            ui.end_row();
            form::row_hint(ui, theme, &s.t("conn-ssh-secret-hint"));
        });
    });
    if changed {
        f.write_into(&mut draft.fields);
    }
}

/// The WebDAV form. One URL, a user and a password: a DAV share has no
/// bucket level and nothing else to configure.
fn webdav_form(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    draft: &mut ConnectionProfile,
    scratch: &mut String,
) {
    use hs_core::objstore::http_profile::WebdavFields;
    let mut f = WebdavFields::from_table(&draft.fields);
    let mut changed = false;
    form::section(ui, theme, &s.t("conn-webdav-section"), |ui| {
        form::field_grid(ui, "webdav-fields", |ui| {
            form::label(ui, &s.t("conn-webdav-url"));
            changed |= form::text_field(ui, &mut f.url, &s.t("conn-webdav-url-hint")).changed();
            ui.end_row();
            form::row_hint(ui, theme, &s.t("conn-webdav-url-help"));
            form::label(ui, &s.t("conn-user"));
            changed |= form::text_field(ui, &mut f.user, "").changed();
            ui.end_row();
            form::label(ui, &s.t("conn-password"));
            changed |= secret_field(ui, theme, s, "webdav-pw", &mut f.password, scratch, 0);
            ui.end_row();
            form::label(ui, "");
            changed |= ui
                .checkbox(&mut f.insecure_tls, s.t("conn-insecure-tls"))
                .tip(s.t("conn-insecure-tls-hint"))
                .changed();
            ui.end_row();
        });
    });
    if changed {
        f.write_into(&mut draft.fields);
    }
}

/// The Nexus form: the **server**, not a repository - the tool lists
/// them. One repository can be named to narrow the list for an account
/// that cannot see them all.
fn nexus_form(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    draft: &mut ConnectionProfile,
    scratch: &mut String,
) {
    use hs_core::objstore::http_profile::NexusFields;
    let mut f = NexusFields::from_table(&draft.fields);
    let mut changed = false;
    form::section(ui, theme, &s.t("conn-nexus-section"), |ui| {
        form::field_grid(ui, "nexus-fields", |ui| {
            form::label(ui, &s.t("conn-nexus-url"));
            changed |= form::text_field(ui, &mut f.url, "https://nexus.example.com").changed();
            ui.end_row();
            form::row_hint(ui, theme, &s.t("conn-nexus-help"));
            form::label(ui, &s.t("conn-user"));
            changed |= form::text_field(ui, &mut f.user, "").changed();
            ui.end_row();
            form::label(ui, &s.t("conn-nexus-token"));
            changed |= secret_field(ui, theme, s, "nexus-pw", &mut f.password, scratch, 0);
            ui.end_row();
            form::label(ui, &s.t("conn-nexus-repository"));
            changed |= form::text_field(ui, &mut f.repository, &s.t("conn-nexus-repository-hint"))
                .changed();
            ui.end_row();
            form::label(ui, "");
            changed |= ui
                .checkbox(&mut f.insecure_tls, s.t("conn-insecure-tls"))
                .tip(s.t("conn-insecure-tls-hint"))
                .changed();
            ui.end_row();
        });
    });
    if changed {
        f.write_into(&mut draft.fields);
    }
}

/// The container form (`docker`, `podman`, `k8s`, `wincontainer` —
/// ADR-026, `docs/tools/containers.md` §10.7). One form for all four
/// kinds, because they overlap heavily and the kind decides which
/// sections are shown.
///
/// Secrets are typed in the clear here and moved into the vault on save
/// by `container_secrets`, exactly as every other kind does. The
/// exception is the kubeconfig **path**, which is a path and stays one
/// (§10.2).
/// Whether `program` (docker or podman) is on this computer's PATH, looked
/// up once per run: the form asks every frame, and a file-system walk per
/// frame is the mistake ui.md warns about.
fn client_on_path(program: &str) -> bool {
    static FOUND: std::sync::OnceLock<(bool, bool)> = std::sync::OnceLock::new();
    let (docker, podman) = *FOUND.get_or_init(|| {
        (
            hs_lsp::registry::on_path("docker").is_some(),
            hs_lsp::registry::on_path("podman").is_some(),
        )
    });
    if program == "podman" { podman } else { docker }
}

fn container_form(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    draft: &mut ConnectionProfile,
    scratch: &mut String,
) {
    use hs_container::profile::{ContainerFields, Transport};
    let cluster = hs_core::connections::is_cluster_kind(&draft.kind);
    let mut f = ContainerFields::from_table(&draft.fields);
    let mut changed = false;

    if cluster {
        form::section(ui, theme, &s.t("conn-container-section-cluster"), |ui| {
            form::field_grid(ui, "container-cluster", |ui| {
                form::label(ui, &s.t("conn-container-kubeconfig"));
                ui.horizontal(|ui| {
                    changed |=
                        form::text_field(ui, &mut f.kubeconfig_path, "~/.kube/config").changed();
                    if let Some(p) = hs_core::file_dialog::one(
                        "settings-kubeconfig",
                        form::button(
                            ui,
                            theme,
                            hs_ui::icons::ph::FOLDER_OPEN,
                            &s.t("settings-container-browse"),
                        )
                        .clicked(),
                        || hs_core::file_dialog::Dialog::new().pick_file(),
                    ) {
                        f.kubeconfig_path = p.to_string_lossy().to_string();
                        changed = true;
                    }
                });
                ui.end_row();
                form::label(ui, &s.t("conn-container-context"));
                changed |= form::text_field(ui, &mut f.context, "").changed();
                ui.end_row();
                form::label(ui, &s.t("conn-container-namespace"));
                changed |= form::text_field(ui, &mut f.namespace, "default").changed();
                ui.end_row();
            });
            // Why a path and not a copy, said where the choice is made.
            form::hint(ui, theme, &s.t("conn-container-kubeconfig-hint"));
            form::field_grid(ui, "container-cluster-auth", |ui| {
                form::label(ui, &s.t("conn-container-paste-kubeconfig"));
                changed |= form::code_field(ui, &mut f.kubeconfig_inline, 4).changed();
                ui.end_row();
                form::label(ui, &s.t("conn-container-token"));
                changed |=
                    form::secret_field(ui, &mut f.token, "", form::FIELD_MIN_WIDTH).changed();
                ui.end_row();
            });
            form::note(
                ui,
                theme,
                hs_ui::icons::INFO,
                &s.t("conn-container-paste-kubeconfig-note"),
            );
            form::field_grid(ui, "container-cluster-extra", |ui| {
                form::label(ui, &s.t("conn-container-impersonate-user"));
                changed |= form::text_field(ui, &mut f.impersonate_user, "").changed();
                ui.end_row();
                form::label(ui, &s.t("conn-container-impersonate-group"));
                changed |= form::text_field(ui, &mut f.impersonate_group, "").changed();
                ui.end_row();
                form::label(ui, &s.t("conn-container-proxy"));
                changed |= form::text_field(ui, &mut f.proxy_url, "").changed();
                ui.end_row();
                form::label(ui, &s.t("conn-container-use-kubectl"));
                changed |= ui
                    .checkbox(&mut f.use_kubectl, "")
                    .tip(s.t("conn-container-use-kubectl-hint"))
                    .changed();
                ui.end_row();
                form::row_hint(ui, theme, &s.t("conn-container-use-kubectl-hint"));
            });
        });
    } else {
        form::section(ui, theme, &s.t("conn-container-section-engine"), |ui| {
            form::field_grid(ui, "container-engine", |ui| {
                form::label(ui, &s.t("conn-container-transport"));
                egui::ComboBox::from_id_salt("container-transport")
                    .width(form::FIELD_MIN_WIDTH)
                    .selected_text(s.t(f.transport.key()))
                    .show_ui(ui, |ui| {
                        for t in Transport::ALL {
                            if hs_ui::form::selectable_label(ui, f.transport == t, s.t(t.key()))
                                .clicked()
                            {
                                f.transport = t;
                                changed = true;
                            }
                        }
                    });
                ui.end_row();
                form::row_hint(ui, theme, &s.t("conn-container-transport-hint"));
                // Only the fields the chosen transport actually uses, so
                // the form says what matters rather than everything.
                match f.transport {
                    Transport::Local => {
                        form::label(ui, &s.t("conn-container-socket"));
                        changed |=
                            form::text_field(ui, &mut f.socket, "/var/run/docker.sock").changed();
                        ui.end_row();
                    }
                    Transport::Tcp => {
                        form::label(ui, &s.t("conn-host"));
                        changed |= form::text_field(ui, &mut f.host, "127.0.0.1").changed();
                        ui.end_row();
                        form::label(ui, &s.t("conn-port"));
                        changed |= ui
                            .add(hs_ui::scroll::Wheel(
                                egui::DragValue::new(&mut f.port).range(1..=65535),
                            ))
                            .changed();
                        ui.end_row();
                        // Over TCP the client on this computer talks to the
                        // far engine, so it must be installed here: said
                        // every time, warned when missing (BUG-0070).
                        let program = if draft.kind == "podman" {
                            "podman"
                        } else {
                            "docker"
                        };
                        form::row_hint(
                            ui,
                            theme,
                            &s.i18n
                                .t_args("conn-container-tcp-client", &[("program", program)]),
                        );
                        if !client_on_path(program) {
                            form::label(ui, "");
                            // Wrapped, so the card keeps its width.
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(s.i18n.t_args(
                                        "conn-container-tcp-client-missing",
                                        &[("program", program)],
                                    ))
                                    .color(theme.warning),
                                )
                                .wrap(),
                            );
                            ui.end_row();
                        }
                    }
                    Transport::Ssh => {
                        form::label(ui, &s.t("conn-container-over-ssh"));
                        changed |= ssh_profile_picker(ui, theme, s, &mut f.tunnel_ssh);
                        ui.end_row();
                        // A host where this user reaches the engine only
                        // as root (FEAT-0177).
                        form::label(ui, &s.t("conn-container-sudo"));
                        changed |= ui.checkbox(&mut f.sudo, "").changed();
                        ui.end_row();
                        if f.sudo {
                            form::sub_label(ui, &s.t("conn-container-sudo-password"));
                            changed |= form::secret_field(
                                ui,
                                &mut f.sudo_password,
                                "",
                                form::FIELD_MIN_WIDTH,
                            )
                            .changed();
                            ui.end_row();
                        }
                        form::row_hint(ui, theme, &s.t("conn-container-sudo-hint"));
                    }
                    Transport::Wsl => {
                        form::label(ui, &s.t("conn-container-distro"));
                        changed |= form::text_field(ui, &mut f.distro, "Ubuntu-24.04").changed();
                        ui.end_row();
                    }
                }
                form::label(ui, &s.t("conn-container-api-version"));
                changed |= form::text_field(ui, &mut f.api_version, "").changed();
                ui.end_row();
            });
        });
        if f.transport == Transport::Tcp {
            form::section(ui, theme, &s.t("conn-container-section-tls"), |ui| {
                form::field_grid(ui, "container-tls", |ui| {
                    form::label(ui, &s.t("conn-container-tls"));
                    changed |= ui.checkbox(&mut f.tls, "").changed();
                    ui.end_row();
                    form::sub_label(ui, &s.t("conn-container-tls-ca"));
                    changed |= form::text_field(ui, &mut f.tls_ca, "").changed();
                    ui.end_row();
                    form::sub_label(ui, &s.t("conn-container-tls-cert"));
                    changed |= form::text_field(ui, &mut f.tls_cert, "").changed();
                    ui.end_row();
                    form::sub_label(ui, &s.t("conn-container-tls-key"));
                    changed |=
                        form::secret_field(ui, &mut f.tls_key, "", form::FIELD_MIN_WIDTH).changed();
                    ui.end_row();
                    form::row_hint(ui, theme, &s.t("conn-container-tls-hint"));
                });
            });
        }
        form::section(ui, theme, &s.t("conn-container-section-registry"), |ui| {
            form::field_grid(ui, "container-registry", |ui| {
                form::label(ui, &s.t("conn-container-registry"));
                changed |= form::text_field(ui, &mut f.registry, "registry.example.com").changed();
                ui.end_row();
                form::label(ui, &s.t("conn-user"));
                changed |= form::text_field(ui, &mut f.registry_user, "").changed();
                ui.end_row();
                form::label(ui, &s.t("conn-password"));
                changed |=
                    form::secret_field(ui, &mut f.registry_password, "", form::FIELD_MIN_WIDTH)
                        .changed();
                ui.end_row();
            });
        });
    }

    form::section(ui, theme, &s.t("conn-container-section-common"), |ui| {
        form::field_grid(ui, "container-common", |ui| {
            form::label(ui, &s.t("conn-container-timeout"));
            changed |= ui
                .add(hs_ui::scroll::Wheel(
                    egui::DragValue::new(&mut f.connect_timeout_secs).range(1..=300),
                ))
                .changed();
            ui.end_row();
            form::label(ui, &s.t("conn-container-insecure-tls"));
            changed |= ui.checkbox(&mut f.insecure_tls, "").changed();
            ui.end_row();
        });
        if f.insecure_tls {
            // Say what it gives up, rather than only that it is on.
            form::note(
                ui,
                theme,
                hs_ui::icons::WARNING,
                &s.t("conn-container-insecure-tls-note"),
            );
        }
    });

    if changed {
        f.write_into(&mut draft.fields);
        *scratch = toml::to_string_pretty(&draft.fields).unwrap_or_default();
    }
}

/// A picker over the saved `ssh` profiles, for reaching an engine on
/// another machine. Returns whether the choice changed.
fn ssh_profile_picker(ui: &mut egui::Ui, theme: &Theme, s: &Services, chosen: &mut String) -> bool {
    let profiles: Vec<(String, String, hs_ui::icons::ConnIcon)> = s
        .connections
        .read()
        .all()
        .iter()
        .filter(|p| p.kind == "ssh")
        .map(|p| {
            (
                p.id.clone(),
                p.name.clone(),
                hs_ui::icons::profile_conn_icon(p),
            )
        })
        .collect();
    let mut changed = false;
    let none_mark = form::Mark::glyph(
        hs_ui::icons::connection_icon("ssh", ""),
        Some(theme.text_muted),
    );
    let current = profiles.iter().find(|(id, ..)| id == chosen);
    let mark = current.map_or(none_mark.clone(), |(.., icon)| {
        form::Mark::conn(*icon, theme)
    });
    let label = current
        .map(|(_, name, _)| name.clone())
        .unwrap_or_else(|| s.t("conn-container-no-ssh"));
    hs_ui::form::match_field_height(ui);
    let grown =
        hs_ui::form::growing_combo(ui, egui::Id::new("container-ssh")).width(form::FIELD_MIN_WIDTH);
    form::mark_combo(ui, grown, mark, label, |ui| {
        if form::mark_selectable(
            ui,
            chosen.is_empty(),
            none_mark,
            s.t("conn-container-no-ssh"),
        )
        .clicked()
        {
            chosen.clear();
            changed = true;
        }
        for (id, name, icon) in &profiles {
            let mark = form::Mark::conn(*icon, theme);
            if form::mark_selectable(ui, chosen == id, mark, name).clicked() {
                *chosen = id.clone();
                changed = true;
            }
        }
    });
    changed
}

/// The `kind = "db"` form: engine, server or file, credentials (password
/// into the vault on save), TLS mode, SSH tunnel, and a pasted connection URL.
fn db_form(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    draft: &mut ConnectionProfile,
    scratch: &mut String,
) {
    use tool_db::driver::Engine;
    use tool_db::profile::{SSL_MODES, parse_url};
    let mut f = DbFields::from_table(&draft.fields);
    let mut changed = false;
    let url_id = egui::Id::new(("db-url", draft.id.clone()));
    let mut url: String = ui.data_mut(|d| d.get_temp(url_id).unwrap_or_default());
    form::section(ui, theme, &s.t("conn-db-section-server"), |ui| {
        form::field_grid(ui, "db-server", |ui| {
            form::label(ui, &s.t("conn-db-url"));
            ui.horizontal(|ui| {
                ui.add(
                    hs_ui::form::line_edit(&mut url)
                        .hint_text("postgres://user@host:5432/db")
                        .desired_width(form::FIELD_MIN_WIDTH - 70.0),
                );
                if ui
                    .add_enabled_ui(!url.trim().is_empty(), |ui| {
                        form::button(ui, theme, hs_ui::icons::ph::LINK, &s.t("conn-db-apply-url"))
                    })
                    .inner
                    .clicked()
                {
                    if let Some((parsed, password)) = parse_url(&url) {
                        let tunnel = std::mem::take(&mut f.tunnel_ssh);
                        f = parsed;
                        f.tunnel_ssh = tunnel;
                        if let Some(p) = password {
                            // Typed text until save moves it into the vault.
                            f.password = p;
                        }
                        url.clear();
                        changed = true;
                    } else {
                        url.clear();
                    }
                }
            });
            ui.end_row();
            form::label(ui, &s.t("conn-db-engine"));
            let engines = [
                ("postgres", "PostgreSQL"),
                ("mysql", "MySQL"),
                ("mariadb", "MariaDB"),
                ("mssql", "SQL Server"),
                ("oracle", "Oracle"),
                ("db2", "Db2"),
                ("clickhouse", "ClickHouse"),
                ("sqlite", "SQLite"),
                ("duckdb", "DuckDB"),
            ];
            let current = engines
                .iter()
                .find(|(id, _)| f.engine.eq_ignore_ascii_case(id))
                .map(|(_, l)| *l)
                .unwrap_or("?");
            form::mark_combo(
                ui,
                egui::ComboBox::from_id_salt("db-engine").width(form::FIELD_MIN_WIDTH),
                form::Mark::conn(hs_ui::icons::conn_icon("db", &f.engine), theme),
                current,
                |ui| {
                    for (id, label) in engines {
                        let mark = form::Mark::conn(hs_ui::icons::conn_icon("db", id), theme);
                        if form::mark_selectable(ui, f.engine == id, mark, label).clicked()
                            && f.engine != id
                        {
                            let old_default = f.engine().map(Engine::default_port);
                            f.engine = id.to_string();
                            if old_default == Some(f.port) || f.port == 0 {
                                f.port = f.engine().map(Engine::default_port).unwrap_or(0);
                            }
                            changed = true;
                        }
                    }
                },
            );
            ui.end_row();
            if f.engine().is_some_and(Engine::is_file) {
                form::label(ui, &s.t("conn-db-file"));
                ui.horizontal(|ui| {
                    let example = if f.engine() == Some(Engine::DuckDb) {
                        "C:/data/app.duckdb  or  :memory:"
                    } else {
                        "C:/data/app.db"
                    };
                    changed |= ui
                        .add(
                            hs_ui::form::line_edit(&mut f.path)
                                .hint_text(example)
                                .desired_width(form::FIELD_MIN_WIDTH - 70.0),
                        )
                        .changed();
                    if let Some(p) = hs_core::file_dialog::one(
                        "settings-db-file",
                        form::button(
                            ui,
                            theme,
                            hs_ui::icons::ph::FOLDER_OPEN,
                            &s.t("conn-db-browse"),
                        )
                        .clicked(),
                        || hs_core::file_dialog::Dialog::new().pick_file(),
                    ) {
                        f.path = p.to_string_lossy().to_string();
                        changed = true;
                    }
                });
                ui.end_row();
            } else {
                form::label(ui, &s.t("conn-db-host"));
                changed |= form::text_field(ui, &mut f.host, "localhost").changed();
                ui.end_row();
                form::label(ui, &s.t("conn-db-port"));
                let mut port = f.port.to_string();
                if form::text_field(ui, &mut port, "5432").changed() {
                    f.port = port.trim().parse().unwrap_or(f.port);
                    changed = true;
                }
                ui.end_row();
                // Oracle connects to a service, not a database.
                let db_label = if f.engine() == Some(Engine::Oracle) {
                    "conn-db-service"
                } else {
                    "conn-db-database"
                };
                form::label(ui, &s.t(db_label));
                changed |= form::text_field(ui, &mut f.database, "").changed();
                ui.end_row();
                if let Some(engine) = f.engine().filter(|e| e.is_odbc()) {
                    // Listing drivers reads the registry, so it is done once
                    // for this form and kept.
                    let drivers_id = egui::Id::new("db-odbc-drivers");
                    let drivers: Vec<String> = ui.data_mut(|d| {
                        d.get_temp_mut_or_insert_with(
                            drivers_id,
                            tool_db::driver::odbc::installed_drivers,
                        )
                        .clone()
                    });
                    let found = tool_db::driver::odbc::default_driver(engine, &drivers);
                    form::label(ui, &s.t("conn-db-odbc-driver"));
                    let shown = if f.odbc_driver.is_empty() {
                        found.clone().unwrap_or_else(|| s.t("conn-db-odbc-none"))
                    } else {
                        f.odbc_driver.clone()
                    };
                    hs_ui::form::growing_combo(ui, egui::Id::new("db-odbc-driver"))
                        .width(form::FIELD_MIN_WIDTH)
                        .selected_text(shown)
                        .show_ui(ui, |ui| {
                            for d in &drivers {
                                if hs_ui::form::selectable_label(ui, &f.odbc_driver == d, d)
                                    .clicked()
                                {
                                    f.odbc_driver = d.clone();
                                    changed = true;
                                }
                            }
                        });
                    ui.end_row();
                    // What these engines need on this machine, said every
                    // time rather than only once the driver is missing
                    // (CR-0038): the client is the user's to install.
                    form::row_hint(
                        ui,
                        theme,
                        &s.t(if engine == Engine::Oracle {
                            "conn-db-odbc-need-oracle"
                        } else {
                            "conn-db-odbc-need-db2"
                        }),
                    );
                    if found.is_none() && f.odbc_driver.is_empty() {
                        form::label(ui, "");
                        ui.colored_label(
                            theme.warning,
                            s.t(if engine == Engine::Oracle {
                                "conn-db-odbc-install-oracle"
                            } else {
                                "conn-db-odbc-install-db2"
                            }),
                        );
                        ui.end_row();
                    }
                }
            }
            form::row_hint(ui, theme, &s.t("conn-db-server-hint"));
        });
    });
    if !f.engine().is_some_and(Engine::is_file) {
        form::section(ui, theme, &s.t("conn-ssh-section-auth"), |ui| {
            form::field_grid(ui, "db-auth", |ui| {
                form::label(ui, &s.t("conn-db-user"));
                changed |= form::text_field(ui, &mut f.user, "").changed();
                ui.end_row();
                form::label(ui, &s.t("conn-db-password"));
                changed |= secret_field(ui, theme, s, "db-password", &mut f.password, scratch, 0);
                ui.end_row();
                form::label(ui, &s.t("conn-db-ssl"));
                egui::ComboBox::from_id_salt("db-ssl")
                    .width(form::FIELD_MIN_WIDTH)
                    .selected_text(f.ssl.clone())
                    .show_ui(ui, |ui| {
                        for m in SSL_MODES {
                            if hs_ui::form::selectable_label(ui, f.ssl == *m, *m).clicked() {
                                f.ssl = (*m).to_string();
                                changed = true;
                            }
                        }
                    });
                ui.end_row();
                if f.ssl.starts_with("verify") {
                    form::sub_label(ui, &s.t("conn-db-ssl-ca"));
                    changed |=
                        form::text_field(ui, &mut f.ssl_ca, &s.t("conn-db-ssl-ca-hint")).changed();
                    ui.end_row();
                }
                form::label(ui, &s.t("conn-db-tunnel"));
                let hosts: Vec<(String, String, hs_ui::icons::ConnIcon)> = s
                    .connections
                    .read()
                    .of_kind("ssh")
                    .map(|c| {
                        (
                            c.id.clone(),
                            c.name.clone(),
                            hs_ui::icons::profile_conn_icon(c),
                        )
                    })
                    .collect();
                let none = s.t("conn-db-no-tunnel");
                let none_mark = form::Mark::glyph(
                    hs_ui::icons::connection_icon("ssh", ""),
                    Some(theme.text_muted),
                );
                let current = hosts.iter().find(|(id, ..)| *id == f.tunnel_ssh);
                let current_mark = current.map_or(none_mark.clone(), |(.., icon)| {
                    form::Mark::conn(*icon, theme)
                });
                let current = current
                    .map(|(_, n, _)| n.clone())
                    .unwrap_or_else(|| none.clone());
                let grown = hs_ui::form::growing_combo(ui, egui::Id::new("db-tunnel"))
                    .width(form::FIELD_MIN_WIDTH);
                form::mark_combo(ui, grown, current_mark, current, |ui| {
                    if form::mark_selectable(ui, f.tunnel_ssh.is_empty(), none_mark, none.clone())
                        .clicked()
                    {
                        f.tunnel_ssh.clear();
                        changed = true;
                    }
                    for (id, name, icon) in hosts {
                        let mark = form::Mark::conn(icon, theme);
                        if form::mark_selectable(ui, f.tunnel_ssh == id, mark, name).clicked() {
                            f.tunnel_ssh = id;
                            changed = true;
                        }
                    }
                });
                ui.end_row();
                form::row_hint(ui, theme, &s.t("conn-db-auth-hint"));
            });
        });
    }
    ui.data_mut(|d| d.insert_temp(url_id, url));
    if changed {
        f.write_into(&mut draft.fields);
    }
}

/// The `kind = "redis"` form: server, ACL credentials (password into the
/// vault on save), TLS, SSH tunnel, the key separator, and a pasted
/// `redis://` URL.
fn redis_form(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    draft: &mut ConnectionProfile,
    scratch: &mut String,
) {
    use tool_redis::profile::{MODES, RedisFields, mode_label, parse_url};
    let mut f = RedisFields::from_table(&draft.fields);
    let mut changed = false;
    let url_id = egui::Id::new(("redis-url", draft.id.clone()));
    let mut url: String = ui.data_mut(|d| d.get_temp(url_id).unwrap_or_default());
    form::section(ui, theme, &s.t("conn-redis-section-server"), |ui| {
        form::field_grid(ui, "redis-server", |ui| {
            form::label(ui, &s.t("conn-redis-url"));
            ui.horizontal(|ui| {
                ui.add(
                    hs_ui::form::line_edit(&mut url)
                        .hint_text("redis://user@host:6379/0")
                        .desired_width(form::FIELD_MIN_WIDTH - 70.0),
                );
                if ui
                    .add_enabled_ui(!url.trim().is_empty(), |ui| {
                        form::button(ui, theme, hs_ui::icons::ph::LINK, &s.t("conn-redis-import"))
                    })
                    .inner
                    .clicked()
                {
                    if let Some(parsed) = parse_url(&url) {
                        // The tunnel and the separator are the user's choice,
                        // not the URL's.
                        let tunnel = std::mem::take(&mut f.tunnel_ssh);
                        let delimiter = std::mem::take(&mut f.delimiter);
                        f = parsed;
                        f.tunnel_ssh = tunnel;
                        f.delimiter = delimiter;
                        changed = true;
                    }
                    url.clear();
                }
            });
            ui.end_row();
            form::row_hint(ui, theme, &s.t("conn-redis-url-hint"));
            form::label(ui, &s.t("conn-redis-host"));
            changed |= form::text_field(ui, &mut f.host, "127.0.0.1").changed();
            ui.end_row();
            form::label(ui, &s.t("conn-redis-port"));
            let mut port = f.port.to_string();
            if form::text_field(ui, &mut port, "6379").changed() {
                f.port = port.trim().parse().unwrap_or(f.port);
                changed = true;
            }
            ui.end_row();
            form::label(ui, &s.t("conn-redis-db"));
            let mut db = f.db.to_string();
            if form::text_field(ui, &mut db, "0").changed() {
                f.db = db.trim().parse().unwrap_or(f.db);
                changed = true;
            }
            ui.end_row();
            form::label(ui, &s.t("conn-redis-mode"));
            egui::ComboBox::from_id_salt("redis-mode")
                .width(form::FIELD_MIN_WIDTH)
                .selected_text(mode_label(&f.mode))
                .show_ui(ui, |ui| {
                    for m in MODES {
                        if hs_ui::form::selectable_label(ui, f.mode == *m, mode_label(m)).clicked()
                        {
                            f.mode = (*m).to_string();
                            changed = true;
                        }
                    }
                });
            ui.end_row();
        });
        if f.mode != "standalone" {
            form::note(
                ui,
                theme,
                hs_ui::icons::ph::WARNING,
                &s.t("conn-redis-mode-hint"),
            );
        }
    });
    form::section(ui, theme, &s.t("conn-ssh-section-auth"), |ui| {
        form::field_grid(ui, "redis-auth", |ui| {
            form::label(ui, &s.t("conn-redis-user"));
            changed |= form::text_field(ui, &mut f.user, "default").changed();
            ui.end_row();
            form::label(ui, &s.t("conn-redis-password"));
            changed |= secret_field(ui, theme, s, "redis-pass", &mut f.password, scratch, 0);
            ui.end_row();
            form::label(ui, &s.t("conn-redis-tls"));
            changed |= ui.checkbox(&mut f.tls, "").changed();
            ui.end_row();
            if f.tls {
                form::sub_label(ui, &s.t("conn-redis-tls-ca"));
                changed |= form::text_field(ui, &mut f.tls_ca, "ca.pem").changed();
                ui.end_row();
            }
            form::label(ui, &s.t("conn-db-tunnel"));
            let hosts: Vec<(String, String, hs_ui::icons::ConnIcon)> = s
                .connections
                .read()
                .of_kind("ssh")
                .map(|c| {
                    (
                        c.id.clone(),
                        c.name.clone(),
                        hs_ui::icons::profile_conn_icon(c),
                    )
                })
                .collect();
            let none = s.t("conn-db-no-tunnel");
            let none_mark = form::Mark::glyph(
                hs_ui::icons::connection_icon("ssh", ""),
                Some(theme.text_muted),
            );
            let current = hosts.iter().find(|(id, ..)| *id == f.tunnel_ssh);
            let current_mark = current.map_or(none_mark.clone(), |(.., icon)| {
                form::Mark::conn(*icon, theme)
            });
            let current = current
                .map(|(_, n, _)| n.clone())
                .unwrap_or_else(|| none.clone());
            let grown = hs_ui::form::growing_combo(ui, egui::Id::new("redis-tunnel"))
                .width(form::FIELD_MIN_WIDTH);
            form::mark_combo(ui, grown, current_mark, current, |ui| {
                if form::mark_selectable(ui, f.tunnel_ssh.is_empty(), none_mark, none.clone())
                    .clicked()
                {
                    f.tunnel_ssh.clear();
                    changed = true;
                }
                for (id, name, icon) in hosts {
                    let mark = form::Mark::conn(icon, theme);
                    if form::mark_selectable(ui, f.tunnel_ssh == id, mark, name).clicked() {
                        f.tunnel_ssh = id;
                        changed = true;
                    }
                }
            });
            ui.end_row();
            form::label(ui, &s.t("conn-redis-delimiter"));
            changed |= form::text_field(ui, &mut f.delimiter, ":").changed();
            ui.end_row();
            form::row_hint(ui, theme, &s.t("conn-redis-delimiter-hint"));
        });
    });
    ui.data_mut(|d| d.insert_temp(url_id, url));
    if changed {
        f.write_into(&mut draft.fields);
    }
}

/// The `kind = "mongodb"` and `kind = "couchdb"` form: server or URI,
/// credentials (password into the vault on save), TLS, the database the tree
/// opens on, and an SSH tunnel.
/// `lists` is what the last Test Connection of this profile listed: the
/// Keyspace and Datacenter fields are pick fields filled from it, plain
/// text before a test or when it failed.
fn nosql_form(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    lists: &crate::conn_test::ServerLists,
    draft: &mut ConnectionProfile,
    scratch: &mut String,
) {
    use tool_nosql::profile::{NoSqlFields, parse_url};
    let mut f = NoSqlFields::from_table(&draft.kind, &draft.fields);
    let mut changed = false;
    let is_mongo = draft.kind == "mongodb";
    let is_qdrant = draft.kind == "qdrant";
    // Cassandra / ScyllaDB (FEAT-0172): contact points rather than one
    // host, a keyspace and a datacenter; no URL to paste and no SSH
    // tunnel, which one forwarded port cannot carry to every node.
    let is_cassandra = draft.kind == "cassandra";
    let url_id = egui::Id::new(("nosql-url", draft.id.clone()));
    let mut url: String = ui.data_mut(|d| d.get_temp(url_id).unwrap_or_default());
    form::section(ui, theme, &s.t("conn-nosql-section-server"), |ui| {
        form::field_grid(ui, "nosql-server", |ui| {
            if !is_cassandra {
                form::label(ui, &s.t("conn-nosql-url"));
                ui.horizontal(|ui| {
                    ui.add(
                        hs_ui::form::line_edit(&mut url)
                            .hint_text(if is_mongo {
                                "mongodb://user@host:27017/shop"
                            } else {
                                "http://admin@host:5984/orders"
                            })
                            .desired_width(form::FIELD_MIN_WIDTH - 70.0),
                    );
                    if ui
                        .add_enabled_ui(!url.trim().is_empty(), |ui| {
                            form::button(
                                ui,
                                theme,
                                hs_ui::icons::ph::LINK,
                                &s.t("conn-nosql-import"),
                            )
                        })
                        .inner
                        .clicked()
                    {
                        if let Some(parsed) = parse_url(&url) {
                            let tunnel = std::mem::take(&mut f.tunnel_ssh);
                            f = parsed;
                            f.tunnel_ssh = tunnel;
                            // The profile's kind follows the URL that was pasted.
                            draft.kind = f.kind.clone();
                            changed = true;
                        }
                        url.clear();
                    }
                });
                ui.end_row();
                form::row_hint(ui, theme, &s.t("conn-nosql-url-hint"));
            }
            if is_cassandra {
                form::label(ui, &s.t("conn-nosql-contact-points"));
                changed |= form::text_field(ui, &mut f.host, "cass1, cass2:9043").changed();
                ui.end_row();
                form::row_hint(ui, theme, &s.t("conn-nosql-contact-points-hint"));
            } else {
                form::label(ui, &s.t("conn-nosql-host"));
                changed |= form::text_field(ui, &mut f.host, "127.0.0.1").changed();
                ui.end_row();
            }
            form::label(ui, &s.t("conn-nosql-port"));
            let mut port = f.port.to_string();
            let port_hint = NoSqlFields::default_port(&draft.kind).to_string();
            if form::text_field(ui, &mut port, &port_hint).changed() {
                f.port = port.trim().parse().unwrap_or(f.port);
                changed = true;
            }
            ui.end_row();
            if is_cassandra {
                form::label(ui, &s.t("conn-nosql-keyspace"));
                changed |= form::pick_field(ui, theme, &mut f.database, &lists.keyspaces, "shop")
                    .changed();
                ui.end_row();
                form::row_hint(ui, theme, &s.t("conn-nosql-keyspace-hint"));
                form::label(ui, &s.t("conn-nosql-datacenter"));
                changed |=
                    form::pick_field(ui, theme, &mut f.datacenter, &lists.datacenters, "dc1")
                        .changed();
                ui.end_row();
                form::row_hint(ui, theme, &s.t("conn-nosql-datacenter-hint"));
            } else {
                form::label(ui, &s.t("conn-nosql-database"));
                changed |= form::text_field(ui, &mut f.database, "shop").changed();
                ui.end_row();
            }
        });
        if is_cassandra {
            changed |= translation_table(ui, theme, s, &mut f);
        }
    });
    form::section(ui, theme, &s.t("conn-ssh-section-auth"), |ui| {
        form::field_grid(ui, "nosql-auth", |ui| {
            if is_qdrant {
                // Qdrant authenticates with an API key, not a login.
                form::label(ui, &s.t("conn-nosql-api-key"));
                changed |= secret_field(ui, theme, s, "nosql-key", &mut f.api_key, scratch, 1);
                ui.end_row();
            } else {
                form::label(ui, &s.t("conn-nosql-user"));
                changed |= form::text_field(ui, &mut f.user, "").changed();
                ui.end_row();
                form::label(ui, &s.t("conn-nosql-password"));
                changed |= secret_field(ui, theme, s, "nosql-pass", &mut f.password, scratch, 0);
                ui.end_row();
            }
            if is_mongo {
                form::label(ui, &s.t("conn-nosql-auth-source"));
                changed |= form::text_field(ui, &mut f.auth_source, "admin").changed();
                ui.end_row();
            }
            form::label(ui, &s.t("conn-nosql-tls"));
            changed |= ui.checkbox(&mut f.tls, "").changed();
            ui.end_row();
            if is_mongo {
                form::label(ui, &s.t("conn-nosql-direct"));
                changed |= ui
                    .checkbox(&mut f.direct, s.t("conn-nosql-direct-hint"))
                    .changed();
                ui.end_row();
            }
            if !is_cassandra {
                form::label(ui, &s.t("conn-db-tunnel"));
                let hosts: Vec<(String, String, hs_ui::icons::ConnIcon)> = s
                    .connections
                    .read()
                    .of_kind("ssh")
                    .map(|c| {
                        (
                            c.id.clone(),
                            c.name.clone(),
                            hs_ui::icons::profile_conn_icon(c),
                        )
                    })
                    .collect();
                let none = s.t("conn-db-no-tunnel");
                let none_mark = form::Mark::glyph(
                    hs_ui::icons::connection_icon("ssh", ""),
                    Some(theme.text_muted),
                );
                let current = hosts.iter().find(|(id, ..)| *id == f.tunnel_ssh);
                let current_mark = current.map_or(none_mark.clone(), |(.., icon)| {
                    form::Mark::conn(*icon, theme)
                });
                let current = current
                    .map(|(_, n, _)| n.clone())
                    .unwrap_or_else(|| none.clone());
                let grown = hs_ui::form::growing_combo(ui, egui::Id::new("nosql-tunnel"))
                    .width(form::FIELD_MIN_WIDTH);
                form::mark_combo(ui, grown, current_mark, current, |ui| {
                    if form::mark_selectable(ui, f.tunnel_ssh.is_empty(), none_mark, none.clone())
                        .clicked()
                    {
                        f.tunnel_ssh.clear();
                        changed = true;
                    }
                    for (id, name, icon) in hosts {
                        let mark = form::Mark::conn(icon, theme);
                        if form::mark_selectable(ui, f.tunnel_ssh == id, mark, name).clicked() {
                            f.tunnel_ssh = id;
                            changed = true;
                        }
                    }
                });
                ui.end_row();
            }
            form::row_hint(ui, theme, &s.t("conn-ssh-secret-hint"));
        });
    });
    // Verify TLS and CA File, the rows every TLS form shares, while TLS
    // is on.
    if is_cassandra && f.tls {
        changed |= tls_section(
            ui,
            theme,
            s,
            &mut f.tls_verify,
            &mut f.ca_file,
            "conn-elastic-verify-tls-off",
        );
    }
    ui.data_mut(|d| d.insert_temp(url_id, url));
    if changed {
        // The kind may have moved with a pasted URL.
        f.kind = draft.kind.clone();
        f.write_into(&mut draft.fields);
    }
}

/// The `kind = "dynamodb"` form: a region and keys, or a profile of the AWS
/// CLI's files, and an endpoint for DynamoDB Local.
fn dynamo_form(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    draft: &mut ConnectionProfile,
    scratch: &mut String,
) {
    use hs_core::objstore::profile::{AwsProfile, load_aws_profiles};
    let mut f = tool_nosql::profile::NoSqlFields::from_table(&draft.kind, &draft.fields);
    let mut changed = false;
    form::section(ui, theme, &s.t("conn-nosql-section-server"), |ui| {
        form::field_grid(ui, "dynamo-server", |ui| {
            form::label(ui, &s.t("conn-dynamo-aws"));
            // The files are read when the menu opens, and forgotten after.
            let id = egui::Id::new(("dynamo-aws", draft.id.clone()));
            let button = form::button(
                ui,
                theme,
                hs_ui::icons::ph::DOWNLOAD_SIMPLE,
                &s.t("conn-dynamo-aws-pick"),
            );
            let menu = egui::Popup::menu(&button).show(|ui| {
                let list: std::sync::Arc<Vec<AwsProfile>> = ui
                    .data(|d| d.get_temp(id))
                    .unwrap_or_else(|| load_aws_profiles().into());
                ui.data_mut(|d| d.insert_temp(id, list.clone()));
                ui.spacing_mut().item_spacing.y = form::MENU_ROW_GAP;
                if list.is_empty() {
                    form::hint(ui, theme, &s.t("s3-import-none"));
                }
                for p in list.iter() {
                    let label = format!("{} {}", hs_ui::icons::ph::KEY, p.name);
                    if ui.button(label).clicked() {
                        if !p.region.is_empty() {
                            f.region = p.region.clone();
                        }
                        f.uri = p.endpoint.clone();
                        f.user = p.access_key.clone();
                        f.password = p.secret_key.clone();
                        f.session_token = p.session_token.clone();
                        changed = true;
                        ui.close();
                    }
                }
            });
            if menu.is_none() {
                ui.data_mut(|d| d.remove::<std::sync::Arc<Vec<AwsProfile>>>(id));
            }
            ui.end_row();
            form::row_hint(ui, theme, &s.t("conn-dynamo-aws-hint"));
            form::label(ui, &s.t("conn-dynamo-region"));
            changed |= form::text_field(ui, &mut f.region, "us-east-1").changed();
            ui.end_row();
            form::label(ui, &s.t("conn-dynamo-endpoint"));
            changed |= form::text_field(ui, &mut f.uri, "http://127.0.0.1:8000").changed();
            ui.end_row();
            form::row_hint(ui, theme, &s.t("conn-dynamo-endpoint-hint"));
        });
    });
    form::section(ui, theme, &s.t("conn-ssh-section-auth"), |ui| {
        form::field_grid(ui, "dynamo-auth", |ui| {
            form::label(ui, &s.t("conn-dynamo-access-key"));
            changed |= form::text_field(ui, &mut f.user, "").changed();
            ui.end_row();
            form::label(ui, &s.t("conn-dynamo-secret-key"));
            changed |= secret_field(ui, theme, s, "dynamo-key", &mut f.password, scratch, 0);
            ui.end_row();
            form::label(ui, &s.t("conn-dynamo-session-token"));
            changed |= secret_field(
                ui,
                theme,
                s,
                "dynamo-token",
                &mut f.session_token,
                scratch,
                1,
            );
            ui.end_row();
            form::row_hint(ui, theme, &s.t("conn-dynamo-session-token-hint"));
        });
    });
    if changed {
        f.write_into(&mut draft.fields);
    }
}

/// The profile Test Connection tries: what is on the form, not what was
/// last saved. A kind with a form of its own keeps its fields in the
/// draft (the NoSQL kinds among them - Address Translation's Add a
/// Translation edits the draft too, FEAT-0175); the others are the TOML
/// text the raw field box holds.
pub(crate) fn test_profile(draft: &ConnectionProfile, fields_text: &str) -> ConnectionProfile {
    let mut probe = draft.clone();
    if !matches!(
        probe.kind.as_str(),
        "ssh"
            | "s3"
            | "db"
            | "elasticsearch"
            | "mongodb"
            | "couchdb"
            | "qdrant"
            | "cassandra"
            | "dynamodb"
    ) && !hs_core::connections::is_queue_kind(&probe.kind)
        && !hs_core::connections::is_automation_kind(&probe.kind)
        && !hs_core::connections::is_tracker_kind(&probe.kind)
        && !hs_core::connections::is_idm_kind(&probe.kind)
        && !hs_core::connections::is_analytics_kind(&probe.kind)
        && !hs_core::connections::is_email_kind(&probe.kind)
        && !hs_core::connections::is_etl_kind(&probe.kind)
        && let Ok(table) = toml::from_str::<toml::Table>(fields_text)
    {
        probe.fields = table;
    }
    probe
}

/// Add a Translation into a Cassandra profile's draft: a row from
/// `advertised` to its first contact point, not saved until the user saves.
pub(crate) fn add_translation_to_draft(draft: &mut ConnectionProfile, advertised: &str) {
    let mut f = tool_nosql::profile::NoSqlFields::from_table("cassandra", &draft.fields);
    tool_nosql::profile::add_translation(&mut f, advertised);
    f.write_into(&mut draft.fields);
}

/// Address Translation (FEAT-0175, nosql.md *Cassandra*): rows of the
/// address a node advertises and the one this machine reaches it at, in
/// an editable table under Server, with Add and a remove per row; a row
/// that does not parse is said under the table (and blocks Save, in
/// `save_draft`). Returns whether a row changed.
fn translation_table(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    f: &mut tool_nosql::profile::NoSqlFields,
) -> bool {
    use hs_ui::table::{EditColumn, edit_table};
    let mut changed = false;
    ui.add_space(form::ROW_GAP);
    form::subsection(ui, theme, &s.t("conn-cql-translation"));
    ui.add_space(form::ROW_GAP);
    let (h_adv, h_reach) = (
        s.t("conn-cql-translation-advertised"),
        s.t("conn-cql-translation-reachable"),
    );
    let columns = [
        EditColumn::new(&h_adv, 220.0),
        EditColumn::new(&h_reach, 220.0),
        EditColumn::new("", 0.0),
    ];
    let empty = s.t("conn-cql-translation-empty");
    let remove_tip = s.t("conn-cql-translation-remove");
    let mut remove: Option<usize> = None;
    let n = f.translations.len();
    let rows = &mut f.translations;
    edit_table(
        ui,
        theme,
        "conn-cql-translations",
        &columns,
        n,
        Some(&empty),
        |ui, i, col| {
            let w = ui.available_width() - 6.0;
            let r = &mut rows[i];
            match col {
                0 => {
                    changed |= ui
                        .add(
                            form::line_edit(&mut r.advertised)
                                .hint_text("172.19.0.9:9042")
                                .desired_width(w),
                        )
                        .changed()
                }
                1 => {
                    changed |= ui
                        .add(
                            form::line_edit(&mut r.reachable)
                                .hint_text("localhost:9042")
                                .desired_width(w),
                        )
                        .changed()
                }
                _ => {
                    if form::icon_button(ui, theme, hs_ui::icons::ph::X, 14.0, false)
                        .tip(&remove_tip)
                        .clicked()
                    {
                        remove = Some(i);
                    }
                }
            }
        },
    );
    if let Some(i) = remove {
        f.translations.remove(i);
        changed = true;
    }
    ui.add_space(form::ROW_GAP);
    if form::button(
        ui,
        theme,
        hs_ui::icons::ph::PLUS,
        &s.t("conn-cql-translation-add"),
    )
    .clicked()
    {
        f.translations
            .push(tool_nosql::profile::Translation::default());
        changed = true;
    }
    ui.add_space(form::ROW_GAP);
    form::hint(ui, theme, &s.t("conn-cql-translation-hint"));
    for line in translation_problem_lines(s, f) {
        ui.add_space(form::ROW_GAP);
        ui.colored_label(theme.error, format!("{} {line}", hs_ui::icons::WARNING));
    }
    changed
}

/// What is wrong with each Address Translation row, in words; empty when
/// every row parses (or waits for a variable).
fn translation_problem_lines(s: &Services, f: &tool_nosql::profile::NoSqlFields) -> Vec<String> {
    use tool_nosql::profile::{TranslationProblem as P, translation_problems};
    translation_problems(&f.translations, f.port)
        .into_iter()
        .map(|(i, p)| {
            let key = match p {
                P::Empty => "conn-cql-translation-row-empty",
                P::AdvertisedNotIp => "conn-cql-translation-row-ip",
                P::BadReachable => "conn-cql-translation-row-reachable",
            };
            s.i18n.t_args(key, &[("row", &(i + 1).to_string())])
        })
        .collect()
}

/// The broker kinds' form (`kind` one of `QUEUE_KINDS`): where the broker
/// is, and one credential of the kinds that broker can use - only that
/// kind's fields are shown, and the secret goes to the vault on save
/// (`.claude/rules/security.md`).
fn queue_form(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    draft: &mut ConnectionProfile,
    scratch: &mut String,
) {
    use tool_queue::profile::{
        MQTT_VERSIONS, QueueFields, SASL_MECHANISMS, auth_kinds_for, sasl_label,
    };
    let kind = draft.kind.clone();
    let mut f = QueueFields::from_table(&kind, &draft.fields);
    let mut changed = false;
    form::section(ui, theme, &s.t("conn-queue-section-broker"), |ui| {
        form::field_grid(ui, "queue-broker", |ui| {
            let (label, example) = match kind.as_str() {
                "rabbitmq" => ("conn-queue-management-url", "http://127.0.0.1:15672"),
                "kafka" => ("conn-queue-bootstrap", "broker1:9092, broker2:9092"),
                "nats" => ("conn-queue-servers", "nats://127.0.0.1:4222"),
                _ => ("conn-queue-host-port", "127.0.0.1:1883"),
            };
            form::label(ui, &s.t(label));
            changed |= form::text_field(ui, &mut f.address, example).changed();
            ui.end_row();
            match kind.as_str() {
                "rabbitmq" => {
                    form::label(ui, &s.t("conn-queue-vhost"));
                    changed |=
                        form::text_field(ui, &mut f.vhost, &s.t("conn-queue-vhost-all")).changed();
                    ui.end_row();
                }
                "redis-streams" => {
                    form::label(ui, &s.t("conn-redis-db"));
                    let mut db = f.db.to_string();
                    if form::text_field(ui, &mut db, "0").changed() {
                        f.db = db.trim().parse().unwrap_or(f.db);
                        changed = true;
                    }
                    ui.end_row();
                }
                "mqtt" => {
                    form::label(ui, &s.t("conn-queue-client-id"));
                    changed |=
                        form::text_field(ui, &mut f.client_id, &s.t("conn-queue-client-id-auto"))
                            .changed();
                    ui.end_row();
                    form::label(ui, &s.t("conn-queue-protocol"));
                    egui::ComboBox::from_id_salt("queue-mqtt-version")
                        .width(form::FIELD_MIN_WIDTH)
                        .selected_text(f.protocol.clone())
                        .show_ui(ui, |ui| {
                            for v in MQTT_VERSIONS {
                                if hs_ui::form::selectable_label(ui, f.protocol == *v, *v).clicked()
                                {
                                    f.protocol = (*v).to_string();
                                    changed = true;
                                }
                            }
                        });
                    ui.end_row();
                }
                _ => {}
            }
            // RabbitMQ's TLS is in its URL's scheme.
            if kind != "rabbitmq" {
                form::label(ui, &s.t("conn-queue-tls"));
                changed |= ui.checkbox(&mut f.tls, "").changed();
                ui.end_row();
            }
        });
    });
    form::section(ui, theme, &s.t("conn-ssh-section-auth"), |ui| {
        form::field_grid(ui, "queue-auth", |ui| {
            let auth_key = |a: &str| match a {
                "password" => "conn-queue-auth-password",
                "token" => "conn-queue-auth-token",
                "api-key" => "conn-queue-auth-api-key",
                _ => "conn-queue-auth-none",
            };
            form::label(ui, &s.t("conn-queue-credential"));
            hs_ui::form::growing_combo(ui, egui::Id::new("queue-auth-kind"))
                .width(form::FIELD_MIN_WIDTH)
                .selected_text(s.t(auth_key(&f.auth)))
                .show_ui(ui, |ui| {
                    for a in auth_kinds_for(&kind) {
                        if hs_ui::form::selectable_label(ui, f.auth == *a, s.t(auth_key(a)))
                            .clicked()
                        {
                            f.auth = (*a).to_string();
                            changed = true;
                        }
                    }
                });
            ui.end_row();
            match f.auth.as_str() {
                "password" => {
                    form::label(ui, &s.t("conn-queue-user"));
                    changed |= form::text_field(ui, &mut f.user, "").changed();
                    ui.end_row();
                    form::label(ui, &s.t("conn-queue-password"));
                    changed |=
                        secret_field(ui, theme, s, "queue-secret", &mut f.secret, scratch, 0);
                    ui.end_row();
                    if kind == "kafka" {
                        form::label(ui, &s.t("conn-queue-sasl"));
                        egui::ComboBox::from_id_salt("queue-sasl")
                            .width(form::FIELD_MIN_WIDTH)
                            .selected_text(sasl_label(&f.sasl))
                            .show_ui(ui, |ui| {
                                for m in SASL_MECHANISMS {
                                    if hs_ui::form::selectable_label(
                                        ui,
                                        f.sasl == *m,
                                        sasl_label(m),
                                    )
                                    .clicked()
                                    {
                                        f.sasl = (*m).to_string();
                                        changed = true;
                                    }
                                }
                            });
                        ui.end_row();
                    }
                }
                "token" => {
                    form::label(ui, &s.t("conn-queue-token"));
                    changed |=
                        secret_field(ui, theme, s, "queue-secret", &mut f.secret, scratch, 0);
                    ui.end_row();
                }
                "api-key" => {
                    // RabbitMQ sends the key in a header; Kafka takes a key
                    // id and its secret.
                    if kind == "kafka" {
                        form::label(ui, &s.t("conn-queue-key-id"));
                        changed |= form::text_field(ui, &mut f.user, "").changed();
                    } else {
                        form::label(ui, &s.t("conn-queue-header"));
                        changed |= form::text_field(ui, &mut f.header, "X-Api-Key").changed();
                    }
                    ui.end_row();
                    form::label(ui, &s.t("conn-queue-key"));
                    changed |=
                        secret_field(ui, theme, s, "queue-secret", &mut f.secret, scratch, 0);
                    ui.end_row();
                }
                _ => {}
            }
            let hint = match (kind.as_str(), f.auth.as_str()) {
                ("rabbitmq", "token") => "conn-queue-hint-rabbit-token",
                ("kafka", "token") => "conn-queue-hint-kafka-token",
                ("kafka", "api-key") => "conn-queue-hint-kafka-key",
                (_, "token") => "conn-queue-hint-token-password",
                _ => "conn-ssh-secret-hint",
            };
            form::row_hint(ui, theme, &s.t(hint));
        });
    });
    if changed {
        f.write_into(&mut draft.fields);
    }
}

/// The build servers' form (`kind` one of `AUTOMATION_KINDS`): where the
/// server is, the repository or project where the kind needs one, and one
/// credential of the kinds that server can use, its secret into the vault
/// on save (`.claude/rules/security.md`).
fn automation_form(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    draft: &mut ConnectionProfile,
    scratch: &mut String,
) {
    use tool_automation::profile::{AutomationFields, auth_kinds_for, default_header, wants_repo};
    let kind = draft.kind.clone();
    let mut f = AutomationFields::from_table(&kind, &draft.fields);
    let mut changed = false;
    form::section(ui, theme, &s.t("conn-automation-section-server"), |ui| {
        form::field_grid(ui, "automation-server", |ui| {
            let (label, example) = match kind.as_str() {
                "github-actions" => ("conn-automation-api-url", "https://api.github.com"),
                _ => ("conn-automation-url", "https://ci.example.com"),
            };
            form::label(ui, &s.t(label));
            changed |= form::text_field(ui, &mut f.url, example).changed();
            ui.end_row();
            if wants_repo(&kind) {
                form::label(ui, &s.t("conn-automation-repo"));
                changed |= form::text_field(ui, &mut f.repo, "owner/name").changed();
                ui.end_row();
            }
            if kind == "gitlab-ci" {
                form::label(ui, &s.t("conn-automation-project"));
                changed |= form::text_field(ui, &mut f.project, "group/name").changed();
                ui.end_row();
            }
            // Puppet: PuppetDB is the server; a Puppet Enterprise
            // orchestrator is optional and is what makes Run possible.
            if kind == "puppet" {
                form::label(ui, &s.t("conn-automation-orchestrator"));
                changed |=
                    form::text_field(ui, &mut f.project, "https://pe.example.com:8143").changed();
                ui.end_row();
            }
        });
        if kind == "puppet" {
            form::hint(ui, theme, &s.t("conn-automation-orchestrator-hint"));
        }
    });
    form::section(ui, theme, &s.t("conn-ssh-section-auth"), |ui| {
        form::field_grid(ui, "automation-auth", |ui| {
            // TeamCity's api-key is the browser's session cookie (FEAT-0120).
            let session = kind == "teamcity";
            let auth_key = |a: &str| match a {
                "password" => "conn-queue-auth-password",
                "token" => "conn-queue-auth-token",
                "api-key" if session => "conn-automation-auth-teamcity-session",
                "api-key" => "conn-queue-auth-api-key",
                _ => "conn-queue-auth-none",
            };
            let c = &mut f.credential;
            form::label(ui, &s.t("conn-queue-credential"));
            hs_ui::form::growing_combo(ui, egui::Id::new("automation-auth-kind"))
                .width(form::FIELD_MIN_WIDTH)
                .selected_text(s.t(auth_key(&c.auth)))
                .show_ui(ui, |ui| {
                    for a in auth_kinds_for(&kind) {
                        if hs_ui::form::selectable_label(ui, c.auth == *a, s.t(auth_key(a)))
                            .clicked()
                        {
                            c.auth = (*a).to_string();
                            changed = true;
                        }
                    }
                });
            ui.end_row();
            match c.auth.as_str() {
                "password" => {
                    form::label(ui, &s.t("conn-queue-user"));
                    changed |= form::text_field(ui, &mut c.user, "").changed();
                    ui.end_row();
                    form::label(ui, &s.t("conn-queue-password"));
                    changed |=
                        secret_field(ui, theme, s, "automation-secret", &mut c.secret, scratch, 0);
                    ui.end_row();
                }
                "token" => {
                    // A Jenkins API token belongs to a user.
                    if kind == "jenkins" {
                        form::label(ui, &s.t("conn-queue-user"));
                        changed |= form::text_field(ui, &mut c.user, "").changed();
                        ui.end_row();
                    }
                    form::label(ui, &s.t("conn-queue-token"));
                    changed |=
                        secret_field(ui, theme, s, "automation-secret", &mut c.secret, scratch, 0);
                    ui.end_row();
                }
                "api-key" if session => {
                    // The header is always Cookie; only the session is asked.
                    form::label(ui, &s.t("conn-automation-teamcity-session"));
                    changed |=
                        secret_field(ui, theme, s, "automation-secret", &mut c.secret, scratch, 0);
                    ui.end_row();
                }
                "api-key" => {
                    form::label(ui, &s.t("conn-queue-header"));
                    changed |= form::text_field(ui, &mut c.header, default_header(&kind)).changed();
                    ui.end_row();
                    form::label(ui, &s.t("conn-queue-key"));
                    changed |=
                        secret_field(ui, theme, s, "automation-secret", &mut c.secret, scratch, 0);
                    ui.end_row();
                }
                _ => {}
            }
            let hint = match (kind.as_str(), f.credential.auth.as_str()) {
                ("teamcity", "api-key") => "conn-automation-hint-teamcity-session",
                ("jenkins", "token") => "conn-automation-hint-jenkins-token",
                ("jenkins", "password") => "conn-automation-hint-jenkins-password",
                ("gitlab-ci", "api-key") => "conn-automation-hint-gitlab-key",
                ("teamcity", "password") => "conn-automation-hint-teamcity-password",
                ("teamcity", "token") => "conn-automation-hint-teamcity-token",
                _ => "conn-ssh-secret-hint",
            };
            form::row_hint(ui, theme, &s.t(hint));
        });
    });
    if changed {
        f.write_into(&mut draft.fields);
    }
}

/// The trackers' form (`kind` one of `TRACKER_KINDS`): where the tracker
/// is, Cloud or Data Center for Atlassian's, the repository, project or
/// space, and one credential of the kinds that tracker takes, its secret
/// into the vault on save (`.claude/rules/security.md`).
fn tracker_form(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    draft: &mut ConnectionProfile,
    scratch: &mut String,
) {
    use tool_tracker::profile::{
        TrackerFields, auth_kinds_for, default_header, is_atlassian, wants_repo,
    };
    let kind = draft.kind.clone();
    let mut f = TrackerFields::from_table(&kind, &draft.fields);
    let mut changed = false;
    form::section(ui, theme, &s.t("conn-tracker-section"), |ui| {
        form::field_grid(ui, "tracker-server", |ui| {
            let (label, example) = match kind.as_str() {
                "github-issues" => ("conn-automation-api-url", "https://api.github.com"),
                "jira" | "confluence" => ("conn-tracker-site", "https://your-site.atlassian.net"),
                _ => ("conn-automation-url", "https://tracker.example.com"),
            };
            form::label(ui, &s.t(label));
            changed |= form::text_field(ui, &mut f.url, example).changed();
            ui.end_row();
            if is_atlassian(&kind) {
                form::label(ui, &s.t("conn-tracker-deployment"));
                ui.horizontal(|ui| {
                    changed |= ui
                        .radio_value(&mut f.cloud, true, s.t("conn-tracker-cloud"))
                        .changed();
                    changed |= ui
                        .radio_value(&mut f.cloud, false, s.t("conn-tracker-data-center"))
                        .changed();
                });
                ui.end_row();
            }
            if wants_repo(&kind) {
                form::label(ui, &s.t("conn-automation-repo"));
                changed |= form::text_field(ui, &mut f.repo, "owner/name").changed();
                ui.end_row();
            }
            let project = match kind.as_str() {
                "gitlab-issues" => Some(("conn-automation-project", "group/name")),
                "jira" => Some(("conn-tracker-project-key", "OPS")),
                "redmine" => Some(("conn-tracker-project-id", "ops")),
                "confluence" => Some(("conn-tracker-space", "DOCS")),
                _ => None,
            };
            if let Some((label, example)) = project {
                form::label(ui, &s.t(label));
                changed |= form::text_field(ui, &mut f.project, example).changed();
                ui.end_row();
            }
            if kind == "redmine" {
                form::label(ui, &s.t("conn-tracker-formatting"));
                ui.horizontal(|ui| {
                    changed |= ui.radio_value(&mut f.textile, false, "Markdown").changed();
                    changed |= ui.radio_value(&mut f.textile, true, "Textile").changed();
                });
                ui.end_row();
            }
        });
    });
    form::section(ui, theme, &s.t("conn-ssh-section-auth"), |ui| {
        form::field_grid(ui, "tracker-auth", |ui| {
            let auth_key = |a: &str| match a {
                "password" => "conn-queue-auth-password",
                "token" => "conn-queue-auth-token",
                "api-key" => "conn-queue-auth-api-key",
                _ => "conn-queue-auth-none",
            };
            let c = &mut f.credential;
            form::label(ui, &s.t("conn-queue-credential"));
            hs_ui::form::growing_combo(ui, egui::Id::new("tracker-auth-kind"))
                .width(form::FIELD_MIN_WIDTH)
                .selected_text(s.t(auth_key(&c.auth)))
                .show_ui(ui, |ui| {
                    for a in auth_kinds_for(&kind) {
                        if hs_ui::form::selectable_label(ui, c.auth == *a, s.t(auth_key(a)))
                            .clicked()
                        {
                            c.auth = (*a).to_string();
                            changed = true;
                        }
                    }
                });
            ui.end_row();
            match c.auth.as_str() {
                "password" => {
                    form::label(ui, &s.t("conn-queue-user"));
                    changed |= form::text_field(ui, &mut c.user, "").changed();
                    ui.end_row();
                    form::label(ui, &s.t("conn-queue-password"));
                    changed |=
                        secret_field(ui, theme, s, "tracker-secret", &mut c.secret, scratch, 0);
                    ui.end_row();
                }
                "token" => {
                    // Atlassian Cloud pairs the token with the account's email.
                    if is_atlassian(&kind) && f.cloud {
                        form::label(ui, &s.t("conn-tracker-email"));
                        changed |= form::text_field(ui, &mut c.user, "you@example.com").changed();
                        ui.end_row();
                    }
                    form::label(ui, &s.t("conn-queue-token"));
                    changed |=
                        secret_field(ui, theme, s, "tracker-secret", &mut c.secret, scratch, 0);
                    ui.end_row();
                }
                "api-key" => {
                    form::label(ui, &s.t("conn-queue-header"));
                    changed |= form::text_field(ui, &mut c.header, default_header(&kind)).changed();
                    ui.end_row();
                    form::label(ui, &s.t("conn-queue-key"));
                    changed |=
                        secret_field(ui, theme, s, "tracker-secret", &mut c.secret, scratch, 0);
                    ui.end_row();
                }
                _ => {}
            }
            let hint = match (kind.as_str(), f.credential.auth.as_str(), f.cloud) {
                ("jira" | "confluence", "token", true) => "conn-tracker-hint-cloud-token",
                ("jira" | "confluence", "token", false) => "conn-tracker-hint-dc-token",
                ("redmine", "api-key", _) => "conn-tracker-hint-redmine-key",
                ("gitlab-issues", "api-key", _) => "conn-automation-hint-gitlab-key",
                _ => "conn-ssh-secret-hint",
            };
            form::row_hint(ui, theme, &s.t(hint));
        });
    });
    if changed {
        f.write_into(&mut draft.fields);
    }
}

/// A mail server's form (docs/tools/email.md §5): its address, the
/// credential through `hs_core::service_auth` (None by default; only the
/// chosen kind's fields), and TLS. The secret goes into the vault on save.
fn email_form(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    draft: &mut ConnectionProfile,
    scratch: &mut String,
) {
    use tool_email::profile::{AUTH_KINDS, EmailFields, default_url};
    let kind = draft.kind.clone();
    let mut f = EmailFields::from_table(&kind, &draft.fields);
    let mut changed = false;
    form::section(ui, theme, &s.t("conn-email-section"), |ui| {
        form::field_grid(ui, "email-server", |ui| {
            form::label(ui, &s.t("conn-email-url"));
            changed |= form::text_field(ui, &mut f.url, default_url(&kind)).changed();
            ui.end_row();
            form::row_hint(ui, theme, &s.t("conn-email-url-hint"));
            // Inbucket cannot list its mailboxes: the connection names the
            // ones to watch (§5). The text is kept as typed between frames,
            // so a trailing comma survives until the next name is typed.
            if kind == "inbucket" {
                let id = egui::Id::new(("email-mailboxes", draft.id.clone()));
                let mut text = ui
                    .data(|d| d.get_temp::<String>(id))
                    .unwrap_or_else(|| f.mailboxes.join(", "));
                form::label(ui, &s.t("conn-email-mailboxes"));
                if form::text_field(ui, &mut text, "ada, barbara").changed() {
                    f.mailboxes = text
                        .split(',')
                        .map(|m| m.trim().to_string())
                        .filter(|m| !m.is_empty())
                        .collect();
                    changed = true;
                }
                ui.data_mut(|d| d.insert_temp(id, text));
                ui.end_row();
                form::row_hint(ui, theme, &s.t("conn-email-mailboxes-hint"));
            }
        });
    });
    form::section(ui, theme, &s.t("conn-ssh-section-auth"), |ui| {
        form::field_grid(ui, "email-auth", |ui| {
            let auth_key = |a: &str| match a {
                "password" => "conn-queue-auth-password",
                "token" => "conn-queue-auth-token",
                "api-key" => "conn-queue-auth-api-key",
                _ => "conn-queue-auth-none",
            };
            let c = &mut f.credential;
            form::label(ui, &s.t("conn-queue-credential"));
            egui::ComboBox::from_id_salt("email-auth-kind")
                .width(form::FIELD_MIN_WIDTH)
                .selected_text(s.t(auth_key(&c.auth)))
                .show_ui(ui, |ui| {
                    for a in AUTH_KINDS {
                        if hs_ui::form::selectable_label(ui, c.auth == *a, s.t(auth_key(a)))
                            .clicked()
                        {
                            c.auth = (*a).to_string();
                            changed = true;
                        }
                    }
                });
            ui.end_row();
            match c.auth.as_str() {
                "password" => {
                    form::label(ui, &s.t("conn-queue-user"));
                    changed |= form::text_field(ui, &mut c.user, "").changed();
                    ui.end_row();
                    form::label(ui, &s.t("conn-queue-password"));
                    changed |=
                        secret_field(ui, theme, s, "email-secret", &mut c.secret, scratch, 0);
                    ui.end_row();
                }
                "token" => {
                    form::label(ui, &s.t("conn-queue-token"));
                    changed |=
                        secret_field(ui, theme, s, "email-secret", &mut c.secret, scratch, 0);
                    ui.end_row();
                }
                "api-key" => {
                    form::label(ui, &s.t("conn-queue-header"));
                    changed |= form::text_field(ui, &mut c.header, "X-Api-Key").changed();
                    ui.end_row();
                    form::label(ui, &s.t("conn-queue-key"));
                    changed |=
                        secret_field(ui, theme, s, "email-secret", &mut c.secret, scratch, 0);
                    ui.end_row();
                }
                _ => {}
            }
            let hint = match f.credential.auth.as_str() {
                "password" => "conn-email-hint-password",
                "token" => "conn-email-hint-token",
                "api-key" => "conn-email-hint-key",
                _ => "conn-email-hint-none",
            };
            form::row_hint(ui, theme, &s.t(hint));
        });
    });
    form::section(ui, theme, &s.t("conn-idm-section-tls"), |ui| {
        form::field_grid(ui, "email-tls", |ui| {
            form::label(ui, &s.t("conn-idm-verify-tls"));
            changed |= ui.checkbox(&mut f.tls_verify, "").changed();
            ui.end_row();
            if !f.tls_verify {
                form::row_hint(ui, theme, &s.t("conn-idm-verify-tls-off"));
            }
            form::label(ui, &s.t("conn-idm-ca-file"));
            form::centred_row_wrapped(ui, |ui| {
                let browse = s.t("conn-ssh-browse");
                let room = ui.available_width()
                    - form::button_width(ui, hs_ui::icons::ph::FOLDER_OPEN, &browse)
                    - form::BUTTON_GAP;
                changed |= form::text_field_width(
                    ui,
                    &mut f.ca_file,
                    "company-ca.pem",
                    room.clamp(form::FIELD_MIN_WIDTH, form::FIELD_MAX_WIDTH),
                )
                .changed();
                if let Some(p) = hs_core::file_dialog::one(
                    "settings-idm-ca",
                    form::button(ui, theme, hs_ui::icons::ph::FOLDER_OPEN, &browse).clicked(),
                    || {
                        hs_core::file_dialog::Dialog::new()
                            .add_filter("PEM", &["pem", "crt", "cer"])
                            .pick_file()
                    },
                ) {
                    f.ca_file = p.to_string_lossy().to_string();
                    changed = true;
                }
            });
            ui.end_row();
            form::row_hint(ui, theme, &s.t("conn-idm-ca-file-hint"));
        });
    });
    if changed {
        f.write_into(&mut draft.fields);
    }
}

/// A Hop Server's form (docs/tools/etl.md §4.9.1): its address, the Hop
/// environment it was started with, the user name and password it signs
/// in with, and TLS. The password goes into the vault on save.
fn hop_form(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    draft: &mut ConnectionProfile,
    scratch: &mut String,
) {
    use tool_etl::server::profile::{AUTH_KINDS, DEFAULT_URL, HopFields};
    let mut f = HopFields::from_table(&draft.fields);
    let mut changed = false;
    form::section(ui, theme, &s.t("conn-email-section"), |ui| {
        form::field_grid(ui, "hop-server", |ui| {
            form::label(ui, &s.t("conn-email-url"));
            changed |= form::text_field(ui, &mut f.url, DEFAULT_URL).changed();
            ui.end_row();
            form::row_hint(ui, theme, &s.t("conn-hop-url-hint"));
            form::label(ui, &s.t("conn-hop-environment"));
            changed |= form::text_field(ui, &mut f.hop_environment, "").changed();
            ui.end_row();
            form::row_hint(ui, theme, &s.t("conn-hop-environment-hint"));
        });
    });
    form::section(ui, theme, &s.t("conn-ssh-section-auth"), |ui| {
        form::field_grid(ui, "hop-auth", |ui| {
            let auth_key = |a: &str| match a {
                "password" => "conn-queue-auth-password",
                _ => "conn-queue-auth-none",
            };
            let c = &mut f.credential;
            form::label(ui, &s.t("conn-queue-credential"));
            egui::ComboBox::from_id_salt("hop-auth-kind")
                .width(form::FIELD_MIN_WIDTH)
                .selected_text(s.t(auth_key(&c.auth)))
                .show_ui(ui, |ui| {
                    for a in AUTH_KINDS {
                        if hs_ui::form::selectable_label(ui, c.auth == *a, s.t(auth_key(a)))
                            .clicked()
                        {
                            c.auth = (*a).to_string();
                            changed = true;
                        }
                    }
                });
            ui.end_row();
            if c.auth == "password" {
                form::label(ui, &s.t("conn-queue-user"));
                changed |= form::text_field(ui, &mut c.user, "cluster").changed();
                ui.end_row();
                form::label(ui, &s.t("conn-queue-password"));
                changed |= secret_field(ui, theme, s, "hop-secret", &mut c.secret, scratch, 0);
                ui.end_row();
            }
            let hint = if f.credential.auth == "password" {
                "conn-hop-hint-password"
            } else {
                "conn-hop-hint-none"
            };
            form::row_hint(ui, theme, &s.t(hint));
        });
    });
    form::section(ui, theme, &s.t("conn-idm-section-tls"), |ui| {
        form::field_grid(ui, "hop-tls", |ui| {
            form::label(ui, &s.t("conn-idm-verify-tls"));
            changed |= ui.checkbox(&mut f.tls_verify, "").changed();
            ui.end_row();
            if !f.tls_verify {
                form::row_hint(ui, theme, &s.t("conn-idm-verify-tls-off"));
            }
            form::label(ui, &s.t("conn-idm-ca-file"));
            form::centred_row_wrapped(ui, |ui| {
                let browse = s.t("conn-ssh-browse");
                let room = ui.available_width()
                    - form::button_width(ui, hs_ui::icons::ph::FOLDER_OPEN, &browse)
                    - form::BUTTON_GAP;
                changed |= form::text_field_width(
                    ui,
                    &mut f.ca_file,
                    "company-ca.pem",
                    room.clamp(form::FIELD_MIN_WIDTH, form::FIELD_MAX_WIDTH),
                )
                .changed();
                if let Some(p) = hs_core::file_dialog::one(
                    "settings-hop-ca",
                    form::button(ui, theme, hs_ui::icons::ph::FOLDER_OPEN, &browse).clicked(),
                    || {
                        hs_core::file_dialog::Dialog::new()
                            .add_filter("PEM", &["pem", "crt", "cer"])
                            .pick_file()
                    },
                ) {
                    f.ca_file = p.to_string_lossy().to_string();
                    changed = true;
                }
            });
            ui.end_row();
            form::row_hint(ui, theme, &s.t("conn-idm-ca-file-hint"));
        });
    });
    if changed {
        f.write_into(&mut draft.fields);
    }
}

/// A BI server's form (docs/tools/analytics.md §5.1): where it is, how to
/// sign in (a password or an API key), and TLS. The secret goes into the
/// vault on save.
fn analytics_form(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    draft: &mut ConnectionProfile,
    scratch: &mut String,
) {
    use tool_analytics::profile::{AnalyticsFields, auth_kinds};
    let mut f = AnalyticsFields::from_table(&draft.kind, &draft.fields);
    let tableau = draft.kind == "tableau";
    let sas = draft.kind == "sasviya";
    let superset = draft.kind == "superset";
    let powerbi = draft.kind == "powerbi";
    let grafana = draft.kind == "grafana";
    let mut changed = false;
    form::section(ui, theme, &s.t("conn-analytics-section"), |ui| {
        form::field_grid(ui, "analytics-server", |ui| {
            form::label(ui, &s.t("conn-analytics-url"));
            changed |= form::text_field(
                ui,
                &mut f.url,
                tool_analytics::profile::default_url(&draft.kind),
            )
            .changed();
            ui.end_row();
            form::row_hint(
                ui,
                theme,
                &s.t(if tableau {
                    "conn-analytics-url-hint-tableau"
                } else if sas {
                    "conn-analytics-url-hint-sas"
                } else if superset {
                    "conn-analytics-url-hint-superset"
                } else if powerbi {
                    "conn-analytics-url-hint-powerbi"
                } else if grafana {
                    "conn-analytics-url-hint-grafana"
                } else {
                    "conn-analytics-url-hint"
                }),
            );
            if tableau {
                form::label(ui, &s.t("conn-analytics-site"));
                changed |= form::text_field(ui, &mut f.site, "hs-demo").changed();
                ui.end_row();
                form::row_hint(ui, theme, &s.t("conn-analytics-site-hint"));
            }
        });
    });
    form::section(ui, theme, &s.t("conn-ssh-section-auth"), |ui| {
        form::field_grid(ui, "analytics-auth", |ui| {
            let auth_key = |a: &str| match (a, tableau, grafana) {
                ("api-key", true, _) => "conn-analytics-auth-token",
                ("api-key", false, _) => "conn-analytics-auth-key",
                ("token", _, true) => "conn-analytics-service-token",
                ("token", _, _) => "conn-analytics-auth-access-token",
                ("ntlm", _, _) => "conn-analytics-auth-ntlm",
                _ => "conn-analytics-auth-password",
            };
            let c = &mut f.credential;
            form::label(ui, &s.t("conn-idm-auth"));
            hs_ui::form::growing_combo(ui, egui::Id::new("analytics-auth-kind"))
                .width(form::FIELD_MIN_WIDTH)
                .selected_text(s.t(auth_key(&c.auth)))
                .show_ui(ui, |ui| {
                    for a in auth_kinds(&draft.kind) {
                        if hs_ui::form::selectable_label(ui, c.auth == *a, s.t(auth_key(a)))
                            .clicked()
                        {
                            c.auth = (*a).to_string();
                            changed = true;
                        }
                    }
                });
            ui.end_row();
            if matches!(c.auth.as_str(), "password" | "ntlm") {
                form::label(
                    ui,
                    &s.t(if powerbi || grafana {
                        "conn-analytics-username"
                    } else {
                        "conn-analytics-user"
                    }),
                );
                // NTLM wants the domain with the account, not an e-mail.
                let user_hint = if c.auth == "ntlm" {
                    "DEMO\\dev"
                } else {
                    "admin@example.com"
                };
                changed |= form::text_field(ui, &mut c.user, user_hint).changed();
                ui.end_row();
                form::label(ui, &s.t("conn-queue-password"));
            } else if grafana {
                form::label(ui, &s.t("conn-analytics-service-token"));
            } else if sas || superset {
                form::label(ui, &s.t("conn-analytics-access-token"));
            } else if tableau {
                // A Personal Access Token is a name and a secret: the
                // name rides the credential's header field.
                form::label(ui, &s.t("conn-analytics-token-name"));
                changed |= form::text_field(ui, &mut c.header, "hyperstack").changed();
                ui.end_row();
                form::label(ui, &s.t("conn-analytics-token-secret"));
            } else {
                form::label(ui, &s.t("conn-analytics-api-key"));
            }
            changed |= secret_field(ui, theme, s, "analytics-secret", &mut c.secret, scratch, 0);
            ui.end_row();
            let is_password = matches!(c.auth.as_str(), "password" | "ntlm");
            let hint = if c.auth == "ntlm" {
                "conn-analytics-hint-ntlm"
            } else {
                match (is_password, tableau, sas) {
                    (true, _, _) if grafana => "conn-analytics-hint-password-grafana",
                    (false, _, _) if grafana => "conn-analytics-hint-service-token-grafana",
                    (true, _, _) if powerbi => "conn-analytics-hint-password-powerbi",
                    (true, _, _) if superset => "conn-analytics-hint-password-superset",
                    (false, _, _) if superset => "conn-analytics-hint-access-token-superset",
                    (true, _, true) => "conn-analytics-hint-password-sas",
                    (false, _, true) => "conn-analytics-hint-access-token",
                    (true, true, _) => "conn-analytics-hint-password-tableau",
                    (true, false, _) => "conn-analytics-hint-password",
                    (false, true, _) => "conn-analytics-hint-token",
                    (false, false, _) => "conn-analytics-hint-key",
                }
            };
            form::row_hint(ui, theme, &s.t(hint));
            if superset && is_password {
                // The security provider the login names, in the header field.
                form::label(ui, &s.t("conn-analytics-provider"));
                let provider = if f.credential.header.trim().is_empty() {
                    "db".to_string()
                } else {
                    f.credential.header.trim().to_lowercase()
                };
                egui::ComboBox::from_id_salt("analytics-superset-provider")
                    .width(form::FIELD_MIN_WIDTH)
                    .selected_text(provider.clone())
                    .show_ui(ui, |ui| {
                        for p in tool_analytics::profile::SUPERSET_PROVIDERS {
                            if form::selectable_label(ui, provider == *p, *p).clicked() {
                                f.credential.header = (*p).to_string();
                                changed = true;
                            }
                        }
                    });
                ui.end_row();
                form::row_hint(ui, theme, &s.t("conn-analytics-provider-hint"));
            }
            if grafana {
                // The organisation the account reads; empty for its own.
                form::label(ui, &s.t("conn-analytics-org"));
                changed |= form::text_field(ui, &mut f.org, "").changed();
                ui.end_row();
                form::row_hint(ui, theme, &s.t("conn-analytics-org-hint"));
            }
            if sas && is_password {
                // The registered OAuth client the password grant goes through.
                form::label(ui, &s.t("conn-analytics-client-id"));
                changed |= form::text_field(ui, &mut f.client_id, "sas.cli").changed();
                ui.end_row();
                form::label(ui, &s.t("conn-analytics-client-secret"));
                changed |= secret_field(
                    ui,
                    theme,
                    s,
                    "analytics-client-secret",
                    &mut f.client_secret,
                    scratch,
                    1,
                );
                ui.end_row();
                form::row_hint(ui, theme, &s.t("conn-analytics-client-hint"));
            }
        });
    });
    form::section(ui, theme, &s.t("conn-idm-section-tls"), |ui| {
        form::field_grid(ui, "analytics-tls", |ui| {
            form::label(ui, &s.t("conn-idm-verify-tls"));
            changed |= ui.checkbox(&mut f.tls_verify, "").changed();
            ui.end_row();
            if !f.tls_verify {
                form::row_hint(ui, theme, &s.t("conn-idm-verify-tls-off"));
            }
            form::label(ui, &s.t("conn-idm-ca-file"));
            form::centred_row(ui, |ui| {
                changed |= form::text_field_width(
                    ui,
                    &mut f.ca_file,
                    "company-ca.pem",
                    form::FIELD_MIN_WIDTH,
                )
                .changed();
                if let Some(p) = hs_core::file_dialog::one(
                    "settings-ldap-ca",
                    form::button(
                        ui,
                        theme,
                        hs_ui::icons::ph::FOLDER_OPEN,
                        &s.t("conn-ssh-browse"),
                    )
                    .clicked(),
                    || {
                        hs_core::file_dialog::Dialog::new()
                            .add_filter("PEM", &["pem", "crt", "cer"])
                            .pick_file()
                    },
                ) {
                    f.ca_file = p.to_string_lossy().to_string();
                    changed = true;
                }
            });
            ui.end_row();
            form::row_hint(ui, theme, &s.t("conn-idm-ca-file-hint"));
        });
    });
    if changed {
        f.write_into(&mut draft.fields);
    }
}

/// An identity server's form (docs/tools/idm.md §5.1): where it is, how
/// the token is asked for, the realms, and TLS. Only the fields of the
/// chosen authentication are drawn; the secret goes into the vault on
/// save (`.claude/rules/security.md`). `realms` is what the last Test
/// Connection read, for the two realm pickers.
fn idm_form(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    realms: &[String],
    draft: &mut ConnectionProfile,
    scratch: &mut String,
) {
    use tool_idm::profile::{AUTH_KINDS, IdmFields};
    let kind = draft.kind.clone();
    if tool_idm::profile::is_directory(&kind) {
        ldap_form(ui, theme, s, realms, draft, scratch);
        return;
    }
    let mut f = IdmFields::from_table(&kind, &draft.fields);
    let mut changed = false;
    form::section(ui, theme, &s.t("conn-idm-section"), |ui| {
        form::field_grid(ui, "idm-server", |ui| {
            form::label(ui, &s.t("conn-idm-url"));
            changed |= form::text_field(ui, &mut f.url, "https://sso.example.com").changed();
            ui.end_row();
            form::row_hint(ui, theme, &s.t("conn-idm-url-hint"));
        });
    });
    form::section(ui, theme, &s.t("conn-ssh-section-auth"), |ui| {
        form::field_grid(ui, "idm-auth", |ui| {
            let auth_key = |a: &str| match a {
                "password" => "conn-idm-auth-password",
                "token" => "conn-idm-auth-token",
                _ => "conn-idm-auth-client",
            };
            let c = &mut f.credential;
            form::label(ui, &s.t("conn-idm-auth"));
            egui::ComboBox::from_id_salt("idm-auth-kind")
                .width(form::FIELD_MIN_WIDTH)
                .selected_text(s.t(auth_key(&c.auth)))
                .show_ui(ui, |ui| {
                    for a in AUTH_KINDS {
                        if hs_ui::form::selectable_label(ui, c.auth == *a, s.t(auth_key(a)))
                            .clicked()
                        {
                            c.auth = (*a).to_string();
                            changed = true;
                        }
                    }
                });
            ui.end_row();
            form::label(ui, &s.t("conn-idm-auth-realm"));
            changed |= form::pick_field(ui, theme, &mut f.auth_realm, realms, "master").changed();
            ui.end_row();
            let c = &mut f.credential;
            form::label(ui, &s.t("conn-idm-client-id"));
            let example = match c.auth.as_str() {
                "api-key" => "hs-admin",
                _ => tool_idm::provider::keycloak::auth::ADMIN_CLI,
            };
            changed |= form::text_field(ui, &mut f.client_id, example).changed();
            ui.end_row();
            match c.auth.as_str() {
                "password" => {
                    form::label(ui, &s.t("conn-queue-user"));
                    changed |= form::text_field(ui, &mut c.user, "admin").changed();
                    ui.end_row();
                    form::label(ui, &s.t("conn-queue-password"));
                }
                "token" => {
                    form::label(ui, &s.t("conn-idm-offline-token"));
                }
                _ => {
                    form::label(ui, &s.t("conn-idm-client-secret"));
                }
            }
            changed |= secret_field(ui, theme, s, "idm-secret", &mut c.secret, scratch, 0);
            ui.end_row();
            let hint = match c.auth.as_str() {
                "password" => "conn-idm-hint-password",
                "token" => "conn-idm-hint-token",
                _ => "conn-idm-hint-client",
            };
            form::row_hint(ui, theme, &s.t(hint));
            form::label(ui, &s.t("conn-idm-default-realm"));
            changed |= form::pick_field(
                ui,
                theme,
                &mut f.default_realm,
                realms,
                &s.t("conn-idm-default-realm-hint"),
            )
            .changed();
            ui.end_row();
            if realms.is_empty() {
                form::row_hint(ui, theme, &s.t("conn-idm-realms-hint"));
            }
        });
    });
    changed |= tls_section(
        ui,
        theme,
        s,
        &mut f.tls_verify,
        &mut f.ca_file,
        "conn-idm-verify-tls-off",
    );
    // Keycloak shows its version only to master-realm admins: an optional
    // second account reads it (CR-0099).
    form::section(ui, theme, &s.t("conn-idm-section-lookup"), |ui| {
        form::field_grid(ui, "idm-lookup", |ui| {
            form::label(ui, &s.t("conn-idm-lookup"));
            changed |= ui.checkbox(&mut f.lookup, "").changed();
            ui.end_row();
            form::row_hint(ui, theme, &s.t("conn-idm-lookup-hint"));
            if f.lookup {
                let auth_key = |a: &str| match a {
                    "password" => "conn-idm-auth-password",
                    _ => "conn-idm-auth-client",
                };
                let c = &mut f.lookup_credential;
                form::sub_label(ui, &s.t("conn-idm-auth"));
                egui::ComboBox::from_id_salt("idm-lookup-kind")
                    .width(form::FIELD_MIN_WIDTH)
                    .selected_text(s.t(auth_key(&c.auth)))
                    .show_ui(ui, |ui| {
                        for a in tool_idm::profile::LOOKUP_AUTH_KINDS {
                            if hs_ui::form::selectable_label(ui, c.auth == *a, s.t(auth_key(a)))
                                .clicked()
                            {
                                c.auth = (*a).to_string();
                                changed = true;
                            }
                        }
                    });
                ui.end_row();
                form::sub_label(ui, &s.t("conn-idm-client-id"));
                let example = match c.auth.as_str() {
                    "password" => tool_idm::provider::keycloak::auth::ADMIN_CLI,
                    _ => "hs-version",
                };
                changed |= form::text_field(ui, &mut f.lookup_client_id, example).changed();
                ui.end_row();
                let c = &mut f.lookup_credential;
                if c.auth == "password" {
                    form::sub_label(ui, &s.t("conn-queue-user"));
                    changed |= form::text_field(ui, &mut c.user, "admin").changed();
                    ui.end_row();
                    form::sub_label(ui, &s.t("conn-queue-password"));
                } else {
                    form::sub_label(ui, &s.t("conn-idm-client-secret"));
                }
                changed |=
                    secret_field(ui, theme, s, "idm-lookup-secret", &mut c.secret, scratch, 1);
                ui.end_row();
            }
        });
    });
    if changed {
        f.write_into(&mut draft.fields);
    }
}

/// An Elasticsearch or OpenSearch cluster's form (docs/tools/elk.md §3):
/// where it is, one credential of the four kinds it takes - only that
/// kind's fields shown, the secret into the vault on save
/// (`.claude/rules/security.md`) - the certificate checks, and what the
/// Logs source and the Search tab start from.
fn elastic_form(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    draft: &mut ConnectionProfile,
    scratch: &mut String,
) {
    use hs_core::elastic::{AUTH_KINDS, ElasticFields};
    let mut f = ElasticFields::from_table(&draft.fields);
    let mut changed = false;
    form::section(ui, theme, &s.t("conn-automation-section-server"), |ui| {
        form::field_grid(ui, "elastic-server", |ui| {
            form::label(ui, &s.t("conn-automation-url"));
            changed |= form::text_field(ui, &mut f.url, "https://es.example.com:9200").changed();
            ui.end_row();
            form::row_hint(ui, theme, &s.t("conn-elastic-url-hint"));
            if hs_core::elastic::has_sign_in(&f.url) {
                sign_in_warning(ui, theme, s);
            }
        });
    });
    form::section(ui, theme, &s.t("conn-ssh-section-auth"), |ui| {
        form::field_grid(ui, "elastic-auth", |ui| {
            let auth_key = |a: &str| match a {
                "password" => "conn-queue-auth-password",
                "token" => "conn-queue-auth-token",
                "api-key" => "conn-queue-auth-api-key",
                _ => "conn-queue-auth-none",
            };
            let c = &mut f.credential;
            form::label(ui, &s.t("conn-queue-credential"));
            egui::ComboBox::from_id_salt("elastic-auth-kind")
                .width(form::FIELD_MIN_WIDTH)
                .selected_text(s.t(auth_key(&c.auth)))
                .show_ui(ui, |ui| {
                    for a in AUTH_KINDS {
                        if form::selectable_label(ui, c.auth == *a, s.t(auth_key(a))).clicked() {
                            c.auth = (*a).to_string();
                            changed = true;
                        }
                    }
                });
            ui.end_row();
            // Only the chosen kind's fields. The API key has no header
            // row: it always rides Authorization.
            let secret_label = match c.auth.as_str() {
                "password" => {
                    form::label(ui, &s.t("conn-queue-user"));
                    changed |= form::text_field(ui, &mut c.user, "elastic").changed();
                    ui.end_row();
                    Some("conn-queue-password")
                }
                "token" => Some("conn-queue-token"),
                "api-key" => Some("conn-nosql-api-key"),
                _ => None,
            };
            if let Some(label) = secret_label {
                form::label(ui, &s.t(label));
                changed |= secret_field(ui, theme, s, "elastic-secret", &mut c.secret, scratch, 0);
                ui.end_row();
            }
            form::row_hint(
                ui,
                theme,
                &s.t(match c.auth.as_str() {
                    "password" => "conn-elastic-hint-password",
                    "token" => "conn-elastic-hint-token",
                    "api-key" => "conn-elastic-hint-api-key",
                    _ => "conn-elastic-hint-none",
                }),
            );
        });
    });
    changed |= tls_section(
        ui,
        theme,
        s,
        &mut f.tls_verify,
        &mut f.ca_file,
        "conn-elastic-verify-tls-off",
    );
    form::section(ui, theme, &s.t("conn-elastic-section-kibana"), |ui| {
        form::field_grid(ui, "elastic-kibana", |ui| {
            form::label(ui, &s.t("conn-elastic-kibana-url"));
            changed |=
                form::text_field(ui, &mut f.kibana_url, "https://kibana.example.com").changed();
            ui.end_row();
            form::row_hint(ui, theme, &s.t("conn-elastic-kibana-url-hint"));
            if hs_core::elastic::has_sign_in(&f.kibana_url) {
                sign_in_warning(ui, theme, s);
            }
            form::label(ui, &s.t("conn-elastic-index-pattern"));
            changed |= form::text_field(ui, &mut f.index_pattern, "logs-*").changed();
            ui.end_row();
            form::row_hint(ui, theme, &s.t("conn-elastic-index-pattern-hint"));
        });
    });
    if changed {
        f.write_into(&mut draft.fields);
    }
}

/// Why the profile will not be saved, on a row of its own under the
/// address that carries a user name or a password (`form::field_grid`).
fn sign_in_warning(ui: &mut egui::Ui, theme: &Theme, s: &Services) {
    form::label(ui, "");
    ui.add(
        egui::Label::new(
            egui::RichText::new(format!(
                "{} {}",
                hs_ui::icons::WARNING,
                s.t("conn-elastic-url-sign-in")
            ))
            .color(theme.warning),
        )
        .wrap(),
    );
    ui.end_row();
}

/// Verify TLS and CA File, the same rows on every form that has them
/// (the identity servers', the Elasticsearch one). `off_hint` is the
/// sentence shown while the certificate is not checked.
fn tls_section(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    tls_verify: &mut bool,
    ca_file: &mut String,
    off_hint: &str,
) -> bool {
    let mut changed = false;
    form::section(ui, theme, &s.t("conn-idm-section-tls"), |ui| {
        form::field_grid(ui, "idm-tls", |ui| {
            form::label(ui, &s.t("conn-idm-verify-tls"));
            changed |= ui.checkbox(tls_verify, "").changed();
            ui.end_row();
            if !*tls_verify {
                form::row_hint(ui, theme, &s.t(off_hint));
            }
            form::label(ui, &s.t("conn-idm-ca-file"));
            form::centred_row(ui, |ui| {
                changed |=
                    form::text_field_width(ui, ca_file, "company-ca.pem", form::FIELD_MIN_WIDTH)
                        .changed();
                if let Some(p) = hs_core::file_dialog::one(
                    "settings-ca-file",
                    form::button(
                        ui,
                        theme,
                        hs_ui::icons::ph::FOLDER_OPEN,
                        &s.t("conn-ssh-browse"),
                    )
                    .clicked(),
                    || {
                        hs_core::file_dialog::Dialog::new()
                            .add_filter("PEM", &["pem", "crt", "cer"])
                            .pick_file()
                    },
                ) {
                    *ca_file = p.to_string_lossy().to_string();
                    changed = true;
                }
            });
            ui.end_row();
            form::row_hint(ui, theme, &s.t("conn-idm-ca-file-hint"));
        });
    });
    changed
}

/// A directory's form (docs/tools/idm.md §4.12): where it is, how to
/// bind, and where users and groups are searched.
fn ldap_form(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    realms: &[String],
    draft: &mut ConnectionProfile,
    scratch: &mut String,
) {
    use tool_idm::profile::{IdmFields, LDAP_AUTH_KINDS};
    use tool_idm::provider::ldap::{ad, map};
    // Active Directory mode (FEAT-0118): the same form, a domain's
    // defaults and its own bind hint.
    let is_ad = draft.kind == tool_idm::profile::ACTIVE_DIRECTORY;
    let (user_filter_hint, group_filter_hint) = if is_ad {
        (ad::DEFAULT_USER_FILTER, ad::DEFAULT_GROUP_FILTER)
    } else {
        (map::DEFAULT_USER_FILTER, map::DEFAULT_GROUP_FILTER)
    };
    let mut f = IdmFields::from_table(&draft.kind, &draft.fields);
    let mut changed = false;
    let section = if is_ad {
        "conn-ad-section"
    } else {
        "conn-ldap-section"
    };
    form::section(ui, theme, &s.t(section), |ui| {
        form::field_grid(ui, "ldap-server", |ui| {
            form::label(ui, &s.t("conn-ldap-url"));
            let url_hint = if is_ad {
                "ldaps://dc01.example.com:636"
            } else {
                "ldaps://ldap.example.com:636"
            };
            changed |= form::text_field(ui, &mut f.url, url_hint).changed();
            ui.end_row();
            form::row_hint(
                ui,
                theme,
                &s.t(if is_ad {
                    "conn-ad-url-hint"
                } else {
                    "conn-ldap-url-hint"
                }),
            );
            form::label(ui, &s.t("conn-ldap-starttls"));
            changed |= ui.checkbox(&mut f.starttls, "").changed();
            ui.end_row();
            form::row_hint(ui, theme, &s.t("conn-ldap-starttls-hint"));
            form::label(ui, &s.t("conn-ldap-base"));
            changed |=
                form::pick_field(ui, theme, &mut f.default_realm, realms, "dc=example,dc=com")
                    .changed();
            ui.end_row();
            form::row_hint(ui, theme, &s.t("conn-ldap-base-hint"));
        });
    });
    form::section(ui, theme, &s.t("conn-ssh-section-auth"), |ui| {
        form::field_grid(ui, "ldap-auth", |ui| {
            let auth_key = |a: &str| match a {
                "password" if is_ad => "conn-ad-bind-password",
                "password" => "conn-ldap-bind-password",
                _ => "conn-ldap-bind-anonymous",
            };
            let c = &mut f.credential;
            form::label(ui, &s.t("conn-ldap-bind"));
            egui::ComboBox::from_id_salt("ldap-auth-kind")
                .width(form::FIELD_MIN_WIDTH)
                .selected_text(s.t(auth_key(&c.auth)))
                .show_ui(ui, |ui| {
                    for a in LDAP_AUTH_KINDS {
                        if hs_ui::form::selectable_label(ui, c.auth == *a, s.t(auth_key(a)))
                            .clicked()
                        {
                            c.auth = (*a).to_string();
                            changed = true;
                        }
                    }
                });
            ui.end_row();
            if c.auth == "password" {
                let (label, hint, about) = if is_ad {
                    (
                        "conn-ad-bind-user",
                        "administrator@example.com",
                        "conn-ad-bind-hint",
                    )
                } else {
                    (
                        "conn-ldap-bind-dn",
                        "cn=admin,dc=example,dc=com",
                        "conn-ldap-bind-hint",
                    )
                };
                form::label(ui, &s.t(label));
                changed |= form::text_field(ui, &mut c.user, hint).changed();
                ui.end_row();
                form::label(ui, &s.t("conn-queue-password"));
                changed |= secret_field(ui, theme, s, "ldap-secret", &mut c.secret, scratch, 0);
                ui.end_row();
                form::row_hint(ui, theme, &s.t(about));
            } else {
                form::row_hint(ui, theme, &s.t("conn-ldap-anonymous-hint"));
            }
        });
    });
    form::section(ui, theme, &s.t("conn-ldap-section-search"), |ui| {
        form::field_grid(ui, "ldap-search", |ui| {
            form::label(ui, &s.t("conn-ldap-users-base"));
            changed |=
                form::text_field(ui, &mut f.users_base, "ou=people,dc=example,dc=com").changed();
            ui.end_row();
            form::label(ui, &s.t("conn-ldap-groups-base"));
            changed |=
                form::text_field(ui, &mut f.groups_base, "ou=groups,dc=example,dc=com").changed();
            ui.end_row();
            form::row_hint(ui, theme, &s.t("conn-ldap-bases-hint"));
            form::label(ui, &s.t("conn-ldap-user-filter"));
            changed |= form::text_field(ui, &mut f.user_filter, user_filter_hint).changed();
            ui.end_row();
            form::label(ui, &s.t("conn-ldap-group-filter"));
            changed |= form::text_field(ui, &mut f.group_filter, group_filter_hint).changed();
            ui.end_row();
            form::row_hint(
                ui,
                theme,
                &s.t(if is_ad {
                    "conn-ad-filters-hint"
                } else {
                    "conn-ldap-filters-hint"
                }),
            );
            form::label(ui, &s.t("conn-ldap-page-size"));
            changed |= ui
                .add(hs_ui::scroll::Wheel(
                    egui::DragValue::new(&mut f.page_size).range(10..=1000),
                ))
                .changed();
            ui.end_row();
            form::row_hint(ui, theme, &s.t("conn-ldap-page-size-hint"));
        });
    });
    changed |= tls_section(
        ui,
        theme,
        s,
        &mut f.tls_verify,
        &mut f.ca_file,
        "conn-idm-verify-tls-off",
    );
    if changed {
        f.write_into(&mut draft.fields);
    }
}

/// A vault-backed secret field: shows "stored" when the value is a secret
/// reference, otherwise a password box whose text is moved into the vault on
/// save. `scratch` carries typed-but-unsaved text between frames; `slot`
/// distinguishes several fields sharing one scratch string.
fn secret_field(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    salt: &str,
    value: &mut String,
    scratch: &mut String,
    slot: usize,
) -> bool {
    use hs_core::secrets::SecretRef;
    let mut changed = false;
    if SecretRef::parse(value).is_some() {
        ui.horizontal(|ui| {
            ui.colored_label(
                theme.success,
                format!("{} {}", hs_ui::icons::LOCK, s.t("conn-ssh-secret-stored")),
            );
            if form::button(
                ui,
                theme,
                hs_ui::icons::ph::PENCIL_SIMPLE,
                &s.t("conn-ssh-change"),
            )
            .clicked()
            {
                value.clear();
                changed = true;
            }
        });
        return changed;
    }
    // Plain text until saved: keep it in the profile value and store on save.
    let _ = (salt, scratch, slot);
    let r = form::secret_field(
        ui,
        value,
        &s.t("conn-ssh-type-secret"),
        form::FIELD_MIN_WIDTH,
    );
    if r.changed() {
        changed = true;
    }
    if s.secrets.is_locked() && !value.is_empty() {
        ui.colored_label(theme.warning, s.t("settings-vault-unlock-first"));
    }
    changed
}

/// Font picker: bundled fonts first, then the fonts installed on this
/// machine (monospace only when `mono`). Returns true when the choice changed.
fn font_combo(
    ui: &mut egui::Ui,
    s: &Services,
    salt: &str,
    value: &mut String,
    mono: bool,
    default_label: &str,
) -> bool {
    use hs_ui::fonts;
    let mut changed = false;
    let current = fonts::label(value, default_label);
    hs_ui::form::match_field_height(ui);
    hs_ui::form::growing_combo(ui, egui::Id::new(salt))
        .selected_text(current)
        .width(form::FIELD_MIN_WIDTH)
        .show_ui(ui, |ui| {
            if !mono && hs_ui::form::selectable_label(ui, value.is_empty(), default_label).clicked()
            {
                value.clear();
                changed = true;
            }
            for (id, label, _) in fonts::EMBEDDED {
                if hs_ui::form::selectable_label(ui, value == id, *label).clicked() {
                    *value = (*id).to_string();
                    changed = true;
                }
            }
            ui.separator();
            match fonts::system_fonts() {
                None => {
                    ui.label(egui::RichText::new(s.t("settings-fonts-scanning")).weak());
                }
                Some(list) => {
                    let mut any = false;
                    for f in list.iter().filter(|f| !mono || f.monospace) {
                        any = true;
                        let id = format!("{}{}", fonts::SYSTEM_PREFIX, f.family);
                        if hs_ui::form::selectable_label(ui, *value == id, &f.family).clicked() {
                            *value = id;
                            changed = true;
                        }
                    }
                    if !any {
                        ui.label(egui::RichText::new(s.t("settings-fonts-none")).weak());
                    }
                }
            }
        });
    changed
}

/// Open a folder in Eden Explorer when it is installed (a new tab of the
/// running window), else in the system file manager. Finding Eden can take a
/// moment, so it runs on the runtime's blocking pool, never the UI thread.
fn open_folder(s: &Services, path: &std::path::Path) {
    let path = path.to_path_buf();
    s.runtime
        .spawn_blocking(move || match hs_core::paths::open_folder(&path) {
            Ok(opener) => tracing::info!("opened {} with {opener:?}", path.display()),
            Err(e) => tracing::warn!("could not open {}: {e}", path.display()),
        });
}

/// A sub-setting drawn outside a grid (one that only applies when its
/// parent is on), indented [`form::SUB_INDENT`] under its parent
/// (CR-0080).
fn sub_block<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new()
        .inner_margin(egui::Margin {
            left: form::SUB_INDENT as i8,
            right: 0,
            top: 0,
            bottom: 0,
        })
        .show(ui, add)
        .inner
}

#[cfg(test)]
mod tests {
    /// BUG-0096: a command is asked about once, and the frame that asks
    /// does not wait for the answer - it gets "not known yet", and a
    /// later frame gets what the search found.
    #[test]
    fn whether_a_command_is_on_path_is_asked_once_and_answered_later() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static ASKED: AtomicUsize = AtomicUsize::new(0);
        fn find(command: &str) -> bool {
            ASKED.fetch_add(1, Ordering::SeqCst);
            command == "there"
        }
        let rt =
            hs_core::runtime::AppRuntime::new(std::sync::Arc::new(hs_core::runtime::NoopWaker))
                .expect("runtime");
        let mut on_path = super::OnPath::default();
        assert_eq!(
            on_path.found("there", &rt, find),
            None,
            "asked, not waited for"
        );
        assert_eq!(on_path.found("missing", &rt, find), None);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        let (there, missing) = loop {
            let answers = (
                on_path.found("there", &rt, find),
                on_path.found("missing", &rt, find),
            );
            if let (Some(a), Some(b)) = answers {
                break (a, b);
            }
            assert!(std::time::Instant::now() < deadline, "no answer");
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        assert!(there);
        assert!(!missing);
        for _ in 0..50 {
            assert_eq!(on_path.found("there", &rt, find), Some(true));
        }
        assert_eq!(ASKED.load(Ordering::SeqCst), 2, "each command once");
    }

    /// A tool already in the list is never suggested, whatever its case
    /// and whatever is installed: with every known tool listed there is
    /// nothing left to suggest, and PATH is not even the question.
    #[test]
    fn a_listed_tool_is_not_suggested_again() {
        let have: Vec<String> = super::CLI_CANDIDATES
            .iter()
            .map(|(command, _, _)| command.to_uppercase())
            .collect();
        assert!(super::cli_suggestions(&have).is_empty());
    }

    #[test]
    fn third_party_notices_name_archify_and_mit() {
        let text = super::THIRD_PARTY_NOTICES;
        assert!(text.contains("Archify"), "Archify notice missing");
        assert!(text.contains("MIT"), "MIT licence text missing");
        assert!(text.contains("208acba8"), "pinned commit missing");
    }

    /// CR-0079: every CLI the Terminal page suggests wears its product's
    /// mark - a logo, or a glyph in a colour of its own - except Aider,
    /// which has none bundled.
    #[test]
    fn every_suggested_cli_wears_its_product() {
        for (command, _, key) in super::CLI_CANDIDATES {
            if *command == "aider" {
                continue;
            }
            let icon = hs_ui::icons::cli_conn_icon(command, super::cli_icon(key));
            assert!(
                icon.image.is_some() || icon.tint != hs_ui::icons::ConnTint::Default,
                "{command} has no mark"
            );
        }
    }
}
