//! SSH tool (docs/tools/ssh-sftp.md): one host per tab with a dual pane —
//! the remote file browser (SFTP) on the left and the shell on the right.
//! The two stay in sync: the shell's working directory (from its window
//! title) drives the browser, and navigating the browser sends `cd` to the
//! shell. Hosts come from `kind = "ssh"` connection profiles.

mod broadcast;
mod many;
mod monitor;
mod perms;
pub mod runbook;

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use hs_core::Services;
use hs_core::events::Event;
use hs_core::tool::{
    Accept, CommandDescriptor, DragItem, OpenRequest, ToastLevel, Tool, ToolCategory, ToolContext,
    ToolDescriptor, ToolFactory,
};
use hs_core::tunnels::{ForwardSpec, TunnelError, TunnelInfo, TunnelState};
use hs_ssh::config::{ConfigError, config_from_fields};
use hs_ssh::{HostKeyPrompt, KnownHosts, SftpSession, SshClient, SshFields};
use hs_term::session::{Session, TermEvent};
use hs_term::shells::ShellProfile;
use hs_term::widget::{TermTheme, TerminalView};
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::table::{ColumnSpec, DataTable, TableState};
use hs_ui::theme::Theme;
use hs_ui::tip::TipExt;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

pub static DESCRIPTOR: ToolDescriptor = ToolDescriptor {
    id: "ssh",
    title_key: "tool-ssh",
    icon: ph::COMPUTER_TOWER,
    category: ToolCategory::Network,
    accepts: &[Accept::Connection],
};

pub struct SshFactory;

impl ToolFactory for SshFactory {
    fn descriptor(&self) -> &ToolDescriptor {
        &DESCRIPTOR
    }
    fn create(&self, services: &Services, restore: Option<serde_json::Value>) -> Box<dyn Tool> {
        let state: State = restore
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        Box::new(SshTool::new(services, state))
    }
}

/// The icon buttons the SFTP toolbar draws after its path field: Refresh,
/// New Folder, New File, Upload, Paste, Show Hidden Files (BUG-0147).
const PATH_ROW_BUTTONS: usize = 6;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
struct State {
    conn_id: Option<String>,
    sync_cwd: bool,
    remote_path: Option<String>,
    show_hidden: bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            conn_id: None,
            sync_cwd: true,
            remote_path: None,
            show_hidden: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Status {
    Idle,
    Connecting,
    Connected,
    Failed(String),
    Disconnected,
}

#[derive(Debug, Clone)]
struct Entry {
    name: String,
    is_dir: bool,
    is_link: bool,
    size: u64,
    mtime: Option<i64>,
    perms: String,
    /// The numeric mode, for the permissions dialog. `perms` is the same
    /// thing written for the eye; this is the one that can be edited.
    mode: u32,
    /// Owner and group as the server named them. SFTP v3 only promises the
    /// numeric ids, so these can be empty and the dialog shows blanks
    /// rather than inventing a name.
    owner: String,
    group: String,
}

#[derive(Default)]
struct Remote {
    path: String,
    /// Shared, not copied: the file pane takes the folder's entries on
    /// every frame, and a folder of a few thousand files was copied each
    /// time (BUG-0094).
    entries: Arc<Vec<Entry>>,
    loading: bool,
    error: Option<String>,
    /// Bumped on every listing so stale results are ignored.
    generation: u64,
}

impl Shared {
    /// What the jobs said, and the files they fetched for the Editor.
    fn hand_over(&mut self, cx: &mut ToolContext) {
        for (level, text) in self.toasts.drain(..) {
            cx.toast(level, text);
        }
        for local in self.open_in_editor.drain(..) {
            cx.open(
                "editor",
                Some(OpenRequest::File {
                    uri: local.to_string_lossy().to_string(),
                    line: None,
                }),
            );
        }
    }
}

/// Everything the async side writes and the UI reads.
#[derive(Default)]
struct Shared {
    status: Option<Status>,
    shell: Option<(hs_ssh::ShellTransport, hs_ssh::ShellReader)>,
    client: Option<Arc<SshClient>>,
    sftp: Option<Arc<SftpSession>>,
    remote: Remote,
    home: Option<String>,
    hostkey: Option<HostKeyPrompt>,
    toasts: Vec<(ToastLevel, String)>,
    /// Remote files whose local temp copy must be uploaded when saved.
    edits: HashMap<PathBuf, String>,
    /// Local temp files to open in the editor once their download finished.
    open_in_editor: Vec<PathBuf>,
    /// What the OS probe found, for the UI thread to store on the profile.
    detected_os: Option<hs_ssh::os::Detected>,
    /// The monitor script's last answer, and whether one is in flight.
    monitor_raw: Option<Result<String, String>>,
    monitor_busy: bool,
}

/// What a native file dialog was asked for.
enum SshAsk {
    /// Files to upload into this remote folder.
    Upload(String),
    /// Where this remote file is downloaded to.
    Download { remote: String, name: String },
    /// Where the archive of this remote file or folder goes.
    Zipped {
        remote: String,
        name: String,
        format: hs_core::archive::Format,
    },
}

pub struct SshTool {
    /// The file dialog asked for and what it was for (BUG-0098).
    file_ask: hs_core::file_dialog::FileAsk<SshAsk>,
    /// Dropped files that wait for the upload question, with the remote
    /// folder (FEAT-0222).
    drop_ask: hs_ui::drops::DropAsk<String>,
    /// The host's OS id, for the tab's icon. `tab_icon` is asked every
    /// frame and is handed no `Services`, so it cannot look the profile
    /// up; this is taken when the tab opens and when a probe lands.
    os_id: String,
    /// The full OS name the probe reported ("Ubuntu 24.04.1 LTS"), for
    /// the header band. Kept on the tool because `header()` is asked
    /// every frame and handed no services.
    os_label: String,
    /// `user@host:port`, likewise. Named apart from `session`, which is
    /// the live connection.
    session_label: String,
    state: State,
    status: Status,
    shared: Arc<Mutex<Shared>>,
    runtime: hs_core::runtime::AppRuntime,
    known_hosts: Arc<KnownHosts>,
    session: Option<Session>,
    view: TerminalView,
    table: TableState,
    path_edit: String,
    path_edit_synced: bool,
    rename: Option<(String, String)>,
    new_folder: Option<String>,
    new_file: Option<String>,
    perms: Option<PermsEdit>,
    /// Right-clicked entry (index into the listing) and the pointer, so the
    /// menu opens where the click was.
    entry_menu: Option<(usize, egui::Pos2)>,
    confirm_delete: Option<String>,
    /// Uploads held back because they would replace files already on a
    /// protected host: the local files and the folder they go into.
    confirm_overwrite: Option<(Vec<PathBuf>, String)>,
    startup_sent: bool,
    /// Whether the shell had the keyboard last frame, so an Enter can be
    /// told apart from one typed into the path field or a dialog.
    term_focused: bool,
    /// A folder a `cd` on the prompt row is about to land in, listed by
    /// the file pane once the key has gone to the shell.
    follow_cd: Option<String>,
    conn_name: String,
    /// The profile's environment, for the banner, the frame and the
    /// protected-host guards (docs/tools/ssh-sftp.md §5).
    env_id: Option<String>,
    /// Allow Writes: the protected environment it was given for, by name
    /// (CR-0105). Another environment, or a new name, locks again.
    writes_unlocked_for: Option<String>,
    /// The unlock's question, while it is open (CR-0111).
    allow_ask: hs_core::environments::AllowWritesAsk,
    /// The "New Tunnel" form in the sidebar, while open.
    tunnel_form: Option<TunnelForm>,
    /// The last connect failed only because the vault was locked: retry as
    /// soon as it is unlocked (a tab restored at start-up hits this).
    waiting_for_vault: bool,
    assistant: hs_ui::ai_assistant::AssistantPanel,
    /// This tab in the broadcast registry (docs/tools/ssh-sftp.md §6).
    serial: u64,
    /// Typed input also goes to every other shell of this host.
    broadcast: bool,
    /// The Tunnels pane and the monitor strip above the shell (§8, §9).
    tunnels_open: bool,
    /// Frames left in which to put the caret in the shell: set by an open
    /// request or a click on the host's own row, so the click lands in
    /// the shell (CR-0048). Two, not one: egui gives the clicked row the
    /// focus at the end of the click's frame, after the shell asked.
    focus_term: u8,
    /// `focus_term` was set because the tab came to the front, not by a
    /// click that means "the shell": then a field elsewhere that has the
    /// keyboard (the strip's rename field) keeps it.
    focus_soft: bool,
    /// The frame this tab was last drawn on: a gap means it has just
    /// been brought to the front, and the shell takes the keyboard.
    last_ui_frame: Option<u64>,
    monitor_open: bool,
    monitor_prev: Option<monitor::Sample>,
    monitor_cur: Option<monitor::Sample>,
    monitor_cpu: Option<f32>,
    monitor_at: Option<std::time::Instant>,
    monitor_error: Option<String>,
    /// Sort of the Monitor's top-processes table (CR-0071).
    monitor_table: TableState,
    /// Saved forwards are started on the Idle → Connected edge only.
    was_connected: bool,
    /// One command on many hosts (FEAT-0249).
    many: many::Many,
    /// A kept forward's Delete waiting for its confirmation (CR-0067).
    confirm_forward: Option<usize>,
}

/// `ssh -L` as a form: local port (empty = any free one) → remote host:port
/// through an SSH profile.
#[derive(Default)]
struct TunnelForm {
    ssh_id: String,
    /// Optional; what the list calls the forward (FEAT-0098).
    name: String,
    remote_host: String,
    remote_port: String,
    local_port: String,
    error: Option<String>,
    /// Keep it on the host's profile and start it on connect.
    keep: bool,
}

impl SshTool {
    /// The home tab: what this activity has open, with the last picture of
    /// each pane. Owner's requirement, 2026-10-17.
    fn dashboard(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        let s = cx.services;
        let theme = hs_ui::theme::Theme::from_settings(&s.settings.read().appearance);
        let tabs = s.open_tabs.of("ssh");
        // Every saved host, with the session it would open - the same
        // `user@host:port` the header band shows once connected, so the
        // two never read as different machines.
        let hosts: Vec<hs_ui::dashboard::Entry> = s
            .connections
            .read()
            .of_kind("ssh")
            .map(|c| {
                let f = SshFields::from_table(&c.fields);
                hs_ui::dashboard::Entry {
                    id: c.id.clone(),
                    name: c.name.clone(),
                    detail: format!("{}@{}:{}", f.user, f.host, f.port),
                    icon: hs_ui::icons::profile_conn_icon(c).glyph.to_string(),
                    image: hs_ui::icons::profile_conn_icon(c).uri(),
                    tint: hs_ui::icons::profile_conn_icon(c).fixed_colour(&theme),
                }
            })
            .collect();
        let labels = hs_ui::dashboard::DashboardLabels {
            open_heading: &s.t("dash-open"),
            nothing_open: &s.t("dash-nothing-open"),
            no_preview: &s.t("dash-no-preview"),
        };
        let page = hs_ui::dashboard::Page {
            icon: DESCRIPTOR.icon,
            title: &s.t("tool-ssh"),
            subtitle: &s.t("ssh-dashboard-sub"),
            saved: &s.t("dash-saved-hosts"),
            empty: &s.t("dash-no-connections"),
            start_here: Some(&s.t("dash-start-here")),
            salt: "ssh-dashboard",
            tabs: &tabs,
            labels: &labels,
            extra: None,
            entry_menu: None,
        };
        let material = s.settings.read().appearance.material_icons("ssh");
        let pick = hs_ui::dashboard::saved_dashboard(
            ui,
            &theme,
            &page,
            &[
                hs_ui::dashboard::Stat {
                    icon: hs_ui::icons::ph::PLUGS_CONNECTED,
                    value: &hosts.len().to_string(),
                    label: &s.t("dash-connections"),
                    picture: hs_ui::dashboard::picture(material, "console"),
                },
                hs_ui::dashboard::Stat {
                    icon: hs_ui::icons::ph::COLUMNS,
                    value: &tabs.len().to_string(),
                    label: &s.t("dash-open-tabs"),
                    picture: hs_ui::dashboard::picture(material, "tabs"),
                },
            ],
            &[
                format!("{} {}", ph::PLUS, s.t("ssh-add-host")),
                format!("{} {}", ph::TREE_STRUCTURE, s.t("ssh-many")),
            ],
            &hosts,
        );
        match pick {
            Some(hs_ui::dashboard::Pick::Action(1)) => self.many.open = true,
            Some(hs_ui::dashboard::Pick::Action(_)) => {
                cx.actions.push(hs_core::tool::Action::RunCommand {
                    id: "settings:connection:new:ssh".into(),
                });
            }
            Some(hs_ui::dashboard::Pick::Open(id)) => {
                cx.open("ssh", Some(OpenRequest::Connection { id }));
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

    fn new(services: &Services, state: State) -> Self {
        let st = services.settings.read();
        let mut view = TerminalView::new(
            egui::Id::new(("hs-ssh-term", hs_core::new_id())),
            st.terminal.font_size,
        );
        view.copy_on_select = st.terminal.copy_on_select;
        view.right_click_copy_paste = st.terminal.right_click_copy_paste;
        drop(st);
        let known_hosts = Arc::new(KnownHosts::load(&services.paths.known_hosts_file()));
        let mut t = Self {
            file_ask: Default::default(),
            drop_ask: Default::default(),
            os_id: String::new(),
            os_label: String::new(),
            session_label: String::new(),
            state,
            status: Status::Idle,
            shared: Arc::new(Mutex::new(Shared::default())),
            runtime: services.runtime.clone(),
            known_hosts,
            session: None,
            view,
            table: TableState::default(),
            path_edit: String::new(),
            path_edit_synced: true,
            rename: None,
            new_folder: None,
            new_file: None,
            perms: None,
            entry_menu: None,
            confirm_delete: None,
            confirm_overwrite: None,
            writes_unlocked_for: None,
            allow_ask: Default::default(),
            startup_sent: false,
            term_focused: false,
            follow_cd: None,
            conn_name: String::new(),
            env_id: None,
            tunnel_form: None,
            waiting_for_vault: false,
            assistant: hs_ui::ai_assistant::AssistantPanel::default(),
            serial: broadcast::next_serial(),
            broadcast: false,
            tunnels_open: false,
            focus_term: 0,
            focus_soft: false,
            last_ui_frame: None,
            monitor_open: false,
            monitor_prev: None,
            monitor_cur: None,
            monitor_cpu: None,
            monitor_at: None,
            monitor_error: None,
            monitor_table: TableState::default(),
            was_connected: false,
            many: Default::default(),
            confirm_forward: None,
        };
        // What the profile already learned, so a restored tab wears the
        // host's logo before any probe runs.
        if let Some((_, _, f)) = t.fields(services) {
            t.os_id = f.os_id;
            t.os_label = f.os_label;
            t.session_label = format!("{}@{}:{}", f.user, f.host, f.port);
        }
        if t.state.conn_id.is_some() {
            t.connect(services);
        }
        t
    }

    fn fields(&self, services: &Services) -> Option<(String, Option<String>, SshFields)> {
        let id = self.state.conn_id.as_ref()?;
        let conns = services.connections.read();
        let c = conns.by_id(id)?;
        Some((
            c.name.clone(),
            c.environment.clone(),
            SshFields::from_table(&c.fields),
        ))
    }

    /// The host belongs to a protected environment (its own, else the
    /// active one), so destructive SFTP actions ask first.
    fn is_protected(&self, services: &Services) -> bool {
        let env_id = self
            .env_id
            .clone()
            .or_else(|| services.environments.read().active.clone());
        env_id
            .and_then(|id| services.environments.read().by_id(&id).map(|e| e.protected))
            .unwrap_or(false)
    }

    /// The protected environment that refuses the file pane's writes now,
    /// or `None`: the host's own (else the active) one, read where a write
    /// is offered or sent, until Allow Writes for it (ssh-sftp.md §5,
    /// CR-0105).
    fn write_lock(&self, services: &Services) -> Option<String> {
        services
            .environments
            .read()
            .write_lock(self.env_id.as_deref(), self.writes_unlocked_for.as_deref())
            .map(str::to_string)
    }

    /// Whether the connection is marked read-only. Its profile says so, and
    /// no Allow Writes is offered for it (BUG-0204).
    fn read_only(&self, services: &Services) -> bool {
        self.state.conn_id.as_deref().is_some_and(|id| {
            let conns = services.connections.read();
            conns.by_id(id).is_some_and(|c| c.read_only)
        })
    }

    /// What this tab's writes are recorded with (docs/06, the audit log).
    fn audit(&self, services: &Services) -> hs_core::audit::Scope {
        services.audit_scope("ssh", self.state.conn_id.as_deref().unwrap_or_default())
    }

    /// Why this host refuses writes now, said as a toast too; `None` when
    /// it takes them.
    fn say_locked(&self, services: &Services) -> Option<String> {
        let why = if self.read_only(services) {
            services.t("ssh-refused-read-only")
        } else {
            let env = self.write_lock(services)?;
            services
                .i18n
                .t_args("ssh-refused-protected", &[("env", &env)])
        };
        self.shared
            .lock()
            .toasts
            .push((ToastLevel::Error, why.clone()));
        Some(why)
    }

    /// Refuse the write `verb` to `target` on a protected host, with the
    /// reason as a toast; `true` when it was refused.
    fn refuse_write(&self, services: &Services, verb: &str, target: &str) -> bool {
        let Some(why) = self.say_locked(services) else {
            return false;
        };
        self.audit(services).refused(verb, target, "", &why);
        true
    }

    /// The toolbar's unlock and the palette's command ask first
    /// (CR-0111), for the environment that locks the tab now; asking
    /// allows nothing.
    fn ask_allow_writes(&mut self, services: &Services) {
        if self.read_only(services) {
            self.say_locked(services);
            return;
        }
        let lock = self.write_lock(services);
        self.allow_ask.ask(lock.as_deref());
    }

    /// Allow Writes on that question: the one place the tab is unlocked,
    /// and only for the environment the question named while it still
    /// locks the tab.
    fn allow_writes_confirmed(&mut self, services: &Services) {
        let lock = self.write_lock(services);
        if let Some(env) = self.allow_ask.confirm(lock.as_deref()) {
            self.writes_unlocked_for = Some(env);
        }
    }

    /// The unlock's question (CR-0111). Drawn with the toolbar, where its
    /// button is, so it is there in every state the button is.
    fn allow_writes_question(&mut self, ctx: &egui::Context, s: &Services) {
        let Some(env) = self.allow_ask.asked().map(str::to_string) else {
            return;
        };
        let theme = hs_ui::theme::Theme::from_settings(&s.settings.read().appearance);
        match hs_ui::dialog::confirm(
            ctx,
            &theme,
            "ssh-allow-writes",
            &s.t("ssh-allow-writes-title"),
            &s.i18n.t_args("ssh-allow-writes-body", &[("env", &env)]),
            &format!("{} {}", ph::LOCK_OPEN, s.t("ssh-protected")),
            &s.t("cancel"),
            true,
        ) {
            hs_ui::dialog::DialogResult::Ok => self.allow_writes_confirmed(s),
            hs_ui::dialog::DialogResult::Cancel => self.allow_ask.cancel(),
            hs_ui::dialog::DialogResult::Open => {}
        }
    }

    /// Allow Writes was given for one environment: take it back when the
    /// host's environment is another one, or is renamed, or is no longer
    /// protected. And a write dialog opened before the pane was locked
    /// is closed rather than left to be refused at its last button.
    fn follow_environment(&mut self, services: &Services) {
        // A question that named another environment, or one that no
        // longer locks the tab, is dropped (CR-0111).
        if self.allow_ask.asked().is_some() {
            let lock = self.write_lock(services);
            self.allow_ask.follow(lock.as_deref());
        }
        if let Some(given) = self.writes_unlocked_for.as_deref() {
            let envs = services.environments.read();
            let now = envs
                .effective(self.env_id.as_deref())
                .filter(|e| e.protected);
            if now.map(|e| e.name.as_str()) != Some(given) {
                drop(envs);
                self.writes_unlocked_for = None;
            }
        }
        let asking = self.rename.is_some()
            || self.new_folder.is_some()
            || self.new_file.is_some()
            || self.perms.is_some()
            || self.confirm_delete.is_some()
            || self.confirm_overwrite.is_some();
        if asking && self.say_locked(services).is_some() {
            self.rename = None;
            self.new_folder = None;
            self.new_file = None;
            self.perms = None;
            self.confirm_delete = None;
            self.confirm_overwrite = None;
        }
    }

    /// Upload local files into `dir`, asking first when the host is
    /// protected and a name is already there (an upload overwrites).
    fn upload_files(&mut self, s: &Services, dir: String, files: Vec<PathBuf>) {
        // Asked again: the environment may have changed under the dialog.
        if self.refuse_write(s, "upload", &dir) {
            return;
        }
        if self.is_protected(s) {
            let listed: Vec<String> = self
                .shared
                .lock()
                .remote
                .entries
                .iter()
                .map(|e| e.name.clone())
                .collect();
            let clash = files.iter().any(|f| {
                f.file_name()
                    .map(|n| listed.iter().any(|e| *e == n.to_string_lossy()))
                    .unwrap_or(false)
            });
            if clash {
                self.confirm_overwrite = Some((files, dir));
                return;
            }
        }
        for local in files {
            let name = local
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let remote = Self::join(&dir, &name);
            let done = self.after_job(s, s.i18n.t_args("ssh-uploaded", &[("name", &name)]));
            let (title, to) = (format!("Upload {name}"), remote.clone());
            self.with_sftp_write(s, title, "upload", to, move |sftp, h| async move {
                let r = upload_file(&sftp, &local, &remote, &h).await;
                done(r.clone());
                r
            });
        }
    }

    fn connect(&mut self, services: &Services) {
        let Some((name, env_id, f)) = self.fields(services) else {
            self.status = Status::Failed(services.t("ssh-no-profile"));
            return;
        };
        self.conn_name = name;
        self.env_id = env_id;
        self.session = None;
        self.startup_sent = false;
        let cfg = match config_from_fields(&f, services.secrets.as_ref()) {
            Ok(c) => c,
            Err(e) => {
                self.waiting_for_vault = e == ConfigError::VaultLocked;
                self.status = Status::Failed(match e {
                    ConfigError::VaultLocked => services.t("ssh-vault-locked"),
                    ConfigError::NoPassword => services.t("ssh-no-password"),
                    ConfigError::Secret(e) => e,
                });
                return;
            }
        };
        self.status = Status::Connecting;
        {
            let mut sh = self.shared.lock();
            *sh = Shared::default();
            sh.status = Some(Status::Connecting);
        }
        let shared = self.shared.clone();
        let known_hosts = self.known_hosts.clone();
        let waker = services.runtime.waker();
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || waker.request_repaint());
        let prompt_shared = shared.clone();
        let prompt_wake = wake.clone();
        let prompt: hs_ssh::PromptSink = Arc::new(move |p: HostKeyPrompt| {
            prompt_shared.lock().hostkey = Some(p);
            prompt_wake();
        });
        let remote_dir = f.remote_dir.clone();
        let start_dir = self.state.remote_path.clone();
        services.runtime.spawn(async move {
            let result = async {
                let client = Arc::new(SshClient::connect(cfg, known_hosts, Some(prompt)).await?);
                let shell = client.open_shell(120, 30).await?;
                let sftp = Arc::new(client.open_sftp().await?);
                let home = sftp.canonicalize(".").await.ok();
                Ok::<_, hs_ssh::SshError>((client, shell, sftp, home))
            }
            .await;
            match result {
                Ok((client, shell, sftp, home)) => {
                    let first = start_dir
                        .filter(|p| !p.is_empty())
                        .or_else(|| (!remote_dir.is_empty()).then(|| remote_dir.clone()))
                        .or_else(|| home.clone())
                        .unwrap_or_else(|| ".".into());
                    let client_for_probe = client.clone();
                    {
                        let mut sh = shared.lock();
                        sh.client = Some(client);
                        sh.shell = Some(shell);
                        sh.sftp = Some(sftp.clone());
                        sh.home = home;
                        sh.status = Some(Status::Connected);
                    }
                    wake();
                    // One read-only probe, so the host's row and its tab
                    // can wear the right logo (owner's requirement,
                    // 2026-10-26). Its failure is not the connection's:
                    // a host that refuses `exec` is still perfectly
                    // usable, so nothing is reported if this comes back
                    // empty.
                    if let Some(found) = probe_os(&client_for_probe).await {
                        shared.lock().detected_os = Some(found);
                        wake();
                    }
                    list_dir(shared.clone(), sftp, first, wake.clone()).await;
                }
                Err(e) => {
                    shared.lock().status = Some(Status::Failed(e.to_string()));
                    wake();
                }
            }
        });
    }

    fn disconnect(&mut self) {
        broadcast::unregister(self.serial);
        if let Some(s) = &self.session {
            s.kill();
        }
        self.session = None;
        let client = self.shared.lock().client.take();
        self.shared.lock().sftp = None;
        self.status = Status::Disconnected;
        if let Some(c) = client {
            self.runtime.spawn(async move {
                c.disconnect().await;
            });
        }
    }

    fn navigate(&mut self, services: &Services, path: String, from_shell: bool) {
        let (sftp, current) = {
            let sh = self.shared.lock();
            (sh.sftp.clone(), sh.remote.path.clone())
        };
        let Some(sftp) = sftp else { return };
        let path = self.expand_tilde(&path);
        if path == current && !self.shared.lock().remote.entries.is_empty() {
            return;
        }
        if !from_shell
            && self.state.sync_cwd
            && let Some(s) = &self.session
        {
            s.write(format!(" cd {}\n", hs_ssh::shell_quote(&path)).as_bytes());
        }
        let shared = self.shared.clone();
        let waker = services.runtime.waker();
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || waker.request_repaint());
        services.runtime.spawn(async move {
            list_dir(shared, sftp, path, wake).await;
        });
    }

    /// Show an SFTP action in the shell pane, so the two halves of the tab
    /// tell the same story: do it in the file pane, read the command for it
    /// in the shell. It goes in as a **comment**, not a command — the action
    /// has already happened over SFTP and running it a second time would be
    /// wrong (deleting what was just deleted, say). `cd` is the exception and
    /// is sent for real by `navigate`, because the shell's own working
    /// directory really does have to move.
    fn echo_sftp(&self, command: String) {
        if !self.state.sync_cwd {
            return;
        }
        if let Some(sess) = &self.session {
            sess.write(format!(" # {command}\n").as_bytes());
        }
    }

    fn expand_tilde(&self, path: &str) -> String {
        if (path == "~" || path.starts_with("~/"))
            && let Some(home) = self.shared.lock().home.clone()
        {
            return format!("{}{}", home.trim_end_matches('/'), &path[1..]);
        }
        path.to_string()
    }

    fn refresh(&mut self, services: &Services) {
        let path = self.shared.lock().remote.path.clone();
        self.shared.lock().remote.entries = Arc::default();
        if !path.is_empty() {
            self.navigate(services, path, true);
        }
    }

    fn join(dir: &str, name: &str) -> String {
        if dir.ends_with('/') {
            format!("{dir}{name}")
        } else {
            format!("{dir}/{name}")
        }
    }

    fn parent(path: &str) -> String {
        let trimmed = path.trim_end_matches('/');
        match trimmed.rfind('/') {
            Some(0) | None => "/".into(),
            Some(i) => trimmed[..i].to_string(),
        }
    }

    fn with_sftp<F, Fut>(&self, services: &Services, title: String, f: F)
    where
        F: FnOnce(Arc<SftpSession>, hs_core::jobs::JobHandle) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = Result<(), String>> + Send + 'static,
    {
        let Some(sftp) = self.shared.lock().sftp.clone() else {
            return;
        };
        services.jobs.spawn(title, "ssh", move |h| f(sftp, h));
    }

    /// An SFTP job that writes to the host: refused on a protected one
    /// until Allow Writes (CR-0105). Every write goes through here; the
    /// plain job is for reads (`only_reads_use_the_unguarded_sftp_job`).
    fn with_sftp_write<F, Fut>(
        &self,
        services: &Services,
        title: String,
        verb: &'static str,
        target: String,
        f: F,
    ) where
        F: FnOnce(Arc<SftpSession>, hs_core::jobs::JobHandle) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = Result<(), String>> + Send + 'static,
    {
        if self.refuse_write(services, verb, &target) {
            return;
        }
        let audit = self.audit(services);
        Self::with_sftp(self, services, title, move |sftp, h| async move {
            audit.through(verb, &target, "", f(sftp, h).await)
        });
    }

    /// After a job touched the listing, reload it and surface a toast.
    fn after_job(
        &self,
        services: &Services,
        ok_message: String,
    ) -> impl Fn(Result<(), String>) + Send + 'static {
        let shared = self.shared.clone();
        let sftp = self.shared.lock().sftp.clone();
        let waker = services.runtime.waker();
        let runtime = services.runtime.clone();
        move |r: Result<(), String>| {
            let wake: Arc<dyn Fn() + Send + Sync> = {
                let w = waker.clone();
                Arc::new(move || w.request_repaint())
            };
            match r {
                Ok(()) => shared
                    .lock()
                    .toasts
                    .push((ToastLevel::Success, ok_message.clone())),
                Err(e) => shared.lock().toasts.push((ToastLevel::Error, e)),
            }
            if let Some(sftp) = sftp.clone() {
                let path = shared.lock().remote.path.clone();
                let shared = shared.clone();
                runtime.spawn(async move {
                    list_dir(shared, sftp, path, wake).await;
                });
            } else {
                wake();
            }
        }
    }

    fn open_in_editor(&mut self, cx: &mut ToolContext, remote: String) {
        let s = cx.services;
        let conn = self.state.conn_id.clone().unwrap_or_default();
        let local = s
            .paths
            .tmp()
            .join("sftp")
            .join(hs_core::storage::slug(&conn));
        let local = match hs_core::storage::local_under(&local, &remote) {
            Ok(path) => path,
            Err(name) => {
                cx.toast(ToastLevel::Error, refused_name(s).replace("{name}", &name));
                return;
            }
        };
        self.shared
            .lock()
            .edits
            .insert(local.clone(), remote.clone());
        let shared = self.shared.clone();
        let waker = s.runtime.waker();
        let ok_msg = s.i18n.t_args("ssh-downloaded", &[("name", &remote)]);
        let limit = human_size(EDIT_MAX);
        let too_large = (s.i18n).t_args(
            "ssh-edit-too-large",
            &[("name", &remote), ("limit", &limit)],
        );
        let local2 = local.clone();
        self.with_sftp(s, format!("Download {remote}"), move |sftp, h| async move {
            let r = async {
                let bytes = download_bytes(&sftp, &remote, &too_large, &h).await?;
                if let Some(p) = local2.parent() {
                    std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
                }
                std::fs::write(&local2, bytes).map_err(|e| e.to_string())
            }
            .await;
            match &r {
                Ok(()) => {
                    // The editor is opened by ui() once the file is on disk.
                    shared.lock().open_in_editor.push(local2.clone());
                    shared
                        .lock()
                        .toasts
                        .push((ToastLevel::Success, ok_msg.clone()));
                }
                Err(e) => shared.lock().toasts.push((ToastLevel::Error, e.clone())),
            }
            waker.request_repaint();
            r
        });
    }

    fn upload_saved(&mut self, services: &Services, local: PathBuf, remote: String) {
        let done = self.after_job(
            services,
            services.i18n.t_args("ssh-uploaded", &[("name", &remote)]),
        );
        self.with_sftp_write(
            services,
            format!("Upload {remote}"),
            "upload",
            remote.clone(),
            move |sftp, _h| async move {
                let r = async {
                    let bytes = std::fs::read(&local).map_err(|e| e.to_string())?;
                    sftp.write(&remote, &bytes).await.map_err(|e| e.to_string())
                }
                .await;
                done(r.clone());
                r
            },
        );
    }

    fn selected_entry(&self) -> Option<Entry> {
        let sh = self.shared.lock();
        self.table
            .selected
            .and_then(|i| sh.remote.entries.get(i).cloned())
    }

    // ---- UI -----------------------------------------------------------------

    /// Whether a dialog or form of this tab is open, whose field must
    /// keep the keyboard rather than hand it to the shell.
    fn has_open_prompt(&self) -> bool {
        self.rename.is_some()
            || self.new_folder.is_some()
            || self.new_file.is_some()
            || self.perms.is_some()
            || self.confirm_delete.is_some()
            || self.confirm_overwrite.is_some()
            || self.confirm_forward.is_some()
            || self.drop_ask.is_asking()
            || self.tunnel_form.is_some()
            || self.shared.lock().hostkey.is_some()
    }

    fn hostkey_dialog(&mut self, ui: &mut egui::Ui, theme: &Theme, s: &Services) {
        let prompt = self.shared.lock().hostkey.take();
        let Some(p) = prompt else { return };
        let mut decision: Option<bool> = None;
        egui::Modal::new(self.view.id.with("hostkey")).show(ui.ctx(), |ui| {
            ui.set_width(520.0);
            let title = if p.changed.is_some() {
                s.t("ssh-hostkey-changed-title")
            } else {
                s.t("ssh-hostkey-title")
            };
            ui.heading(title);
            ui.add_space(6.0);
            let body = if p.changed.is_some() {
                s.i18n.t_args(
                    "ssh-hostkey-changed-body",
                    &[("host", &p.host), ("fingerprint", &p.fingerprint)],
                )
            } else {
                s.i18n.t_args(
                    "ssh-hostkey-body",
                    &[("host", &p.host), ("fingerprint", &p.fingerprint)],
                )
            };
            ui.add(egui::Label::new(body).wrap());
            ui.add_space(4.0);
            ui.monospace(format!("{} {}", p.algorithm, p.fingerprint));
            ui.add_space(12.0);
            hs_ui::dialog::button_row(ui, |ui| {
                let trust_label = if p.changed.is_some() {
                    format!("{} {}", ph::SHIELD_WARNING, s.t("ssh-hostkey-retrust"))
                } else {
                    format!("{} {}", ph::SHIELD_CHECK, s.t("ssh-hostkey-trust"))
                };
                let btn =
                    egui::Button::new(egui::RichText::new(trust_label).color(egui::Color32::WHITE))
                        .fill(if p.changed.is_some() {
                            theme.error
                        } else {
                            theme.accent
                        });
                if ui.add(btn).clicked() {
                    decision = Some(true);
                }
                if form::button(ui, theme, ph::X, &s.t("cancel")).clicked() {
                    decision = Some(false);
                }
            });
        });
        match decision {
            Some(trust) => p.answer(trust, &self.known_hosts),
            None => self.shared.lock().hostkey = Some(p),
        }
    }

    fn prompts(&mut self, ui: &mut egui::Ui, theme: &Theme, cx: &mut ToolContext) {
        let s = cx.services;
        // A write dialog asked for in this frame, on a locked pane.
        self.follow_environment(s);
        // Rename.
        if let Some((old, mut name)) = self.rename.take() {
            let mut done = false;
            let mut cancel = false;
            let m = egui::Modal::new(self.view.id.with("rename")).show(ui.ctx(), |ui| {
                ui.set_width(380.0);
                ui.heading(s.t("ssh-rename"));
                ui.add_space(6.0);
                let r = form::text_field(ui, &mut name, "");
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    done = true;
                }
                ui.add_space(10.0);
                hs_ui::dialog::button_row(ui, |ui| {
                    if form::primary_button(ui, theme, &format!("{} {}", ph::CHECK, s.t("ok")))
                        .clicked()
                    {
                        done = true;
                    }
                    if form::button(ui, theme, ph::X, &s.t("cancel")).clicked() {
                        cancel = true;
                    }
                });
            });
            if m.should_close() {
                cancel = true;
            }
            if done && !name.trim().is_empty() {
                let dir = Self::parent(&old);
                let new = Self::join(&dir, name.trim());
                self.echo_sftp(format!(
                    "mv {} {}",
                    hs_ssh::shell_quote(&old),
                    hs_ssh::shell_quote(&new)
                ));
                let done = self.after_job(s, s.t("ssh-renamed"));
                let (title, what) = (format!("Rename {old}"), format!("{old} to {new}"));
                self.with_sftp_write(s, title, "rename", what, move |sftp, _h| async move {
                    let r = sftp.rename(&old, &new).await.map_err(|e| e.to_string());
                    done(r.clone());
                    r
                });
            } else if !done && !cancel {
                self.rename = Some((old, name));
            }
        }
        // New folder.
        if let Some(mut name) = self.new_folder.take() {
            let mut done = false;
            let mut cancel = false;
            let m = egui::Modal::new(self.view.id.with("mkdir")).show(ui.ctx(), |ui| {
                ui.set_width(380.0);
                ui.heading(s.t("ssh-new-folder"));
                ui.add_space(6.0);
                let r = form::text_field(ui, &mut name, &s.t("editor-name-prompt"));
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    done = true;
                }
                ui.add_space(10.0);
                hs_ui::dialog::button_row(ui, |ui| {
                    if form::primary_button(ui, theme, &format!("{} {}", ph::CHECK, s.t("ok")))
                        .clicked()
                    {
                        done = true;
                    }
                    if form::button(ui, theme, ph::X, &s.t("cancel")).clicked() {
                        cancel = true;
                    }
                });
            });
            if m.should_close() {
                cancel = true;
            }
            if done && !name.trim().is_empty() {
                let dir = self.shared.lock().remote.path.clone();
                let path = Self::join(&dir, name.trim());
                self.echo_sftp(format!("mkdir {}", hs_ssh::shell_quote(&path)));
                let done = self.after_job(s, s.t("ssh-folder-created"));
                let (title, what) = (format!("Create {path}"), path.clone());
                self.with_sftp_write(
                    s,
                    title,
                    "create folder",
                    what,
                    move |sftp, _h| async move {
                        let r = sftp.create_dir(&path).await.map_err(|e| e.to_string());
                        done(r.clone());
                        r
                    },
                );
            } else if !done && !cancel {
                self.new_folder = Some(name);
            }
        }
        // New file: an empty file, named with its extension by the user.
        if let Some(mut name) = self.new_file.take() {
            let mut done = false;
            let mut cancel = false;
            let m = egui::Modal::new(self.view.id.with("touch")).show(ui.ctx(), |ui| {
                ui.set_width(380.0);
                ui.heading(s.t("ssh-new-file"));
                ui.add_space(6.0);
                let r = form::text_field(ui, &mut name, &s.t("ssh-new-file-hint"));
                r.request_focus();
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    done = true;
                }
                ui.add_space(10.0);
                hs_ui::dialog::button_row(ui, |ui| {
                    if form::primary_button(ui, theme, &format!("{} {}", ph::CHECK, s.t("ok")))
                        .clicked()
                    {
                        done = true;
                    }
                    if form::button(ui, theme, ph::X, &s.t("cancel")).clicked() {
                        cancel = true;
                    }
                });
            });
            if m.should_close() {
                cancel = true;
            }
            if done && !name.trim().is_empty() {
                let dir = self.shared.lock().remote.path.clone();
                let path = Self::join(&dir, name.trim());
                self.echo_sftp(format!("touch {}", hs_ssh::shell_quote(&path)));
                let done = self.after_job(
                    s,
                    s.i18n.t_args("ssh-file-created", &[("name", name.trim())]),
                );
                let (title, what) = (format!("Create {path}"), path.clone());
                self.with_sftp_write(s, title, "create file", what, move |sftp, _h| async move {
                    // Refuse to flatten something that is already there.
                    // create(), not write(): write() opens with WRITE alone
                    // and the server answers "no such file" for a name that
                    // is not there yet, which is the whole point here.
                    let r = match sftp.try_exists(path.clone()).await {
                        Ok(true) => {
                            Err("a file or folder of that name is already here".to_string())
                        }
                        Ok(false) | Err(_) => match sftp.create(path.clone()).await {
                            Ok(file) => file.close().await.map_err(|e| e.to_string()),
                            Err(e) => Err(e.to_string()),
                        },
                    };
                    done(r.clone());
                    r
                });
            } else if !done && !cancel {
                self.new_file = Some(name);
            }
        }
        // Overwrite confirmation on a protected host.
        if let Some((files, dir)) = self.confirm_overwrite.clone() {
            let host = self.conn_name.clone();
            let names = files
                .iter()
                .filter_map(|f| f.file_name().map(|n| n.to_string_lossy().to_string()))
                .collect::<Vec<_>>()
                .join(", ");
            match hs_ui::dialog::confirm(
                ui.ctx(),
                theme,
                "ssh-overwrite",
                &s.t("ssh-overwrite"),
                &s.i18n.t_args(
                    "ssh-overwrite-confirm",
                    &[("names", &names), ("host", &host)],
                ),
                &s.t("ssh-overwrite"),
                &s.t("cancel"),
                true,
            ) {
                hs_ui::dialog::DialogResult::Ok => {
                    self.confirm_overwrite = None;
                    // Past the guard now: upload without asking again.
                    for local in files {
                        let name = local
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_default();
                        let remote = Self::join(&dir, &name);
                        let done =
                            self.after_job(s, s.i18n.t_args("ssh-uploaded", &[("name", &name)]));
                        self.with_sftp_write(
                            s,
                            format!("Upload {name}"),
                            "upload",
                            remote.clone(),
                            move |sftp, h| async move {
                                let r = upload_file(&sftp, &local, &remote, &h).await;
                                done(r.clone());
                                r
                            },
                        );
                    }
                }
                hs_ui::dialog::DialogResult::Cancel => self.confirm_overwrite = None,
                hs_ui::dialog::DialogResult::Open => {}
            }
        }
        // Delete confirmation.
        if let Some(path) = self.confirm_delete.clone() {
            let name = path.rsplit('/').next().unwrap_or(&path).to_string();
            let host = self.conn_name.clone();
            match hs_ui::dialog::confirm(
                ui.ctx(),
                theme,
                "ssh-delete",
                &s.t("ssh-delete"),
                &s.i18n
                    .t_args("ssh-delete-confirm", &[("name", &name), ("host", &host)]),
                &s.t("ssh-delete"),
                &s.t("cancel"),
                true,
            ) {
                hs_ui::dialog::DialogResult::Ok => {
                    self.confirm_delete = None;
                    let is_dir = self
                        .shared
                        .lock()
                        .remote
                        .entries
                        .iter()
                        .any(|e| e.name == name && e.is_dir);
                    self.echo_sftp(format!(
                        "rm {}{}",
                        if is_dir { "-r " } else { "" },
                        hs_ssh::shell_quote(&path)
                    ));
                    let done = self.after_job(s, s.t("ssh-deleted"));
                    let (title, what) = (format!("Delete {path}"), path.clone());
                    self.with_sftp_write(s, title, "delete", what, move |sftp, _h| async move {
                        let r = if is_dir {
                            remove_dir_recursive(&sftp, &path).await
                        } else {
                            sftp.remove_file(&path).await.map_err(|e| e.to_string())
                        };
                        done(r.clone());
                        r
                    });
                }
                hs_ui::dialog::DialogResult::Cancel => self.confirm_delete = None,
                hs_ui::dialog::DialogResult::Open => {}
            }
        }
    }

    fn file_pane(&mut self, ui: &mut egui::Ui, theme: &Theme, cx: &mut ToolContext) {
        let s = cx.services;
        let (path, entries, loading, error) = {
            let sh = self.shared.lock();
            (
                sh.remote.path.clone(),
                sh.remote.entries.clone(),
                sh.remote.loading,
                sh.remote.error.clone(),
            )
        };
        if self.path_edit_synced {
            self.path_edit = path.clone();
        }
        // Toolbar row.
        form::header_bar(ui, theme, |ui| {
            if form::icon_button(ui, theme, ph::ARROW_UP, 16.0, false)
                .tip(s.t("ssh-up"))
                .clicked()
            {
                let p = Self::parent(&path);
                self.navigate(s, p, false);
            }
            if form::icon_button(ui, theme, ph::HOUSE, 16.0, false)
                .tip(s.t("ssh-home"))
                .clicked()
            {
                self.navigate(s, "~".into(), false);
            }
            // The buttons after the field keep their room, Show Hidden
            // Files the last of them (BUG-0147).
            let room = form::icon_buttons_width(ui, PATH_ROW_BUTTONS, 16.0);
            let r = ui.add(
                form::line_edit(&mut self.path_edit).desired_width(ui.available_width() - room),
            );
            if r.changed() {
                self.path_edit_synced = false;
            }
            if r.lost_focus() {
                if ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    let p = self.path_edit.trim().to_string();
                    self.navigate(s, p, false);
                }
                self.path_edit_synced = true;
            }
            if form::icon_button(ui, theme, ph::ARROW_CLOCKWISE, 16.0, false)
                .tip(s.t("ssh-refresh"))
                .clicked()
            {
                self.refresh(s);
            }
            if form::icon_button(ui, theme, ph::FOLDER_PLUS, 16.0, false)
                .tip(s.t("ssh-new-folder"))
                .clicked()
            {
                self.new_folder = Some(String::new());
            }
            if form::icon_button(ui, theme, ph::FILE_PLUS, 16.0, false)
                .tip(s.t("ssh-new-file"))
                .clicked()
            {
                self.new_file = Some(String::new());
            }
            if form::icon_button(ui, theme, ph::UPLOAD_SIMPLE, 16.0, false)
                .tip(s.t("ssh-upload"))
                .clicked()
                && !self.refuse_write(s, "upload", &path)
            {
                self.file_ask.ask(SshAsk::Upload(path.clone()), || {
                    hs_core::file_dialog::Dialog::new().pick_files()
                });
            }
            // Paste whatever the file manager put on the clipboard into the
            // folder on screen.
            let has_files = hs_core::clipboard_files::has_files();
            if form::icon_button(ui, theme, ph::CLIPBOARD_TEXT, 16.0, false)
                .tip(s.t(if has_files {
                    "ssh-paste"
                } else {
                    "ssh-paste-empty"
                }))
                .clicked()
            {
                self.paste_from_clipboard(s);
            }
            if form::icon_button(ui, theme, ph::EYE_SLASH, 16.0, self.state.show_hidden)
                .tip(s.t("ssh-show-hidden"))
                .clicked()
            {
                self.state.show_hidden = !self.state.show_hidden;
            }
        });
        if let Some(e) = error {
            ui.colored_label(theme.error, e);
        }
        if loading {
            // Air between the toolbar and the status line (owner,
            // 2026-11-07).
            ui.add_space(form::ROW_GAP);
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(egui::RichText::new(s.t("ssh-loading")).weak());
            });
        }
        // Rows.
        let shown: Vec<(usize, &Entry)> = entries
            .iter()
            .enumerate()
            .filter(|(_, e)| self.state.show_hidden || !e.name.starts_with('.'))
            .collect();
        let rows: Vec<Vec<String>> = shown
            .iter()
            .map(|(_, e)| {
                // The name carries no glyph of its own: the table draws the
                // file-type icon beside it (row_icons below). A link keeps
                // its arrow, which no icon theme shows.
                let name = if e.is_link {
                    format!("{} {}", e.name, ph::ARROW_BEND_UP_RIGHT)
                } else {
                    e.name.clone()
                };
                vec![
                    name,
                    if e.is_dir {
                        String::new()
                    } else {
                        human_size(e.size)
                    },
                    e.mtime
                        .and_then(|t| chrono::DateTime::from_timestamp(t, 0))
                        .map(|d| d.format("%Y-%m-%d %H:%M").to_string())
                        .unwrap_or_default(),
                    e.perms.clone(),
                ]
            })
            .collect();
        // The same Material icon set the editor's project tree uses, so a
        // remote listing reads like a local one - unless this activity has
        // them turned off, when the table draws no icon column at all and
        // the names stand alone (FEAT-0084).
        let material = s.settings.read().appearance.material_icons("ssh");
        let icons: Vec<egui::ImageSource<'static>> = if material {
            shown
                .iter()
                .map(|(_, e): &(usize, &Entry)| {
                    if e.is_dir {
                        hs_ui::fileicons::for_folder(&e.name)
                    } else {
                        hs_ui::fileicons::for_file(&e.name)
                    }
                })
                .collect()
        } else {
            Vec::new()
        };
        let columns = [
            ColumnSpec::new(s.t("ssh-col-name"), 240.0),
            ColumnSpec::new(s.t("ssh-col-size"), 80.0).numeric(),
            ColumnSpec::new(s.t("ssh-col-modified"), 130.0),
            ColumnSpec::new(s.t("ssh-col-perms"), 90.0),
        ];
        let copy_label = s.t("table-copy-row");
        let empty_label = s.t("ssh-folder-empty");
        let table = DataTable {
            theme,
            columns: &columns,
            rows: &rows,
            row_height: hs_ui::table::row_height(),
            show_filter: false,
            copy_row_label: &copy_label,
            // The pane has a menu of its own, below.
            built_in_menu: false,
            row_icons: material.then_some(icons.as_slice()),
            empty_hint: Some(&empty_label),
        };
        self.table.draggable = true;
        let resp = table.show(ui, &mut self.table);
        // Map table row (shown index) back to the entry index.
        let to_entry = |i: usize| shown.get(i).map(|(idx, _)| *idx);
        if let Some(i) = resp.clicked {
            self.table.selected = to_entry(i);
        }
        if let Some(e) = resp
            .dragged
            .and_then(|i| shown.get(i))
            .map(|(_, e)| e)
            .filter(|e| !e.is_dir)
        {
            let id = Self::join(&path, &e.name);
            hs_ui::drops::start(ui.ctx(), &e.name, DragItem::Remote { id });
        }
        if let Some(i) = resp.double_clicked
            && let Some(e) = to_entry(i).and_then(|idx| entries.get(idx).cloned())
        {
            let target = Self::join(&path, &e.name);
            if e.is_dir {
                self.navigate(s, target, false);
            } else {
                self.open_in_editor(cx, target);
            }
        }
        if let Some(i) = resp.secondary {
            self.table.selected = to_entry(i);
            if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                self.entry_menu = to_entry(i).map(|e| (e, pos));
            }
        }
        // Double-clicking the empty space below the listing goes up a level,
        // the way a file manager does.
        let below = ui.available_rect_before_wrap();
        if below.height() > 2.0 {
            let r = ui.interact(below, ui.id().with("sftp-empty"), egui::Sense::click());
            if r.double_clicked() {
                let p = Self::parent(&path);
                self.navigate(s, p, false);
            }
            if r.secondary_clicked() {
                self.table.selected = None;
                self.entry_menu = None;
            }
        }
    }
}

impl SshTool {
    /// View and change a remote entry's permissions, owner and group.
    ///
    /// The mode goes over SFTP, which is the one part every server allows
    /// without a shell. Owner and group do not: SFTP wants numeric ids and
    /// the change usually needs root, so those are sent as a `chown` in the
    /// shell, where the user sees the command and its error if it fails.
    fn perms_dialog(&mut self, ui: &mut egui::Ui, theme: &Theme, s: &Services) {
        let Some(mut e) = self.perms.take() else {
            return;
        };
        let mut apply = false;
        let mut cancel = false;
        let m = egui::Modal::new(self.view.id.with("perms")).show(ui.ctx(), |ui| {
            ui.set_width(430.0);
            ui.heading(s.t("ssh-perms-title"));
            ui.add_space(2.0);
            ui.label(egui::RichText::new(&e.name).color(theme.text_muted).small());
            ui.add_space(10.0);
            form::field_grid(ui, "ssh-perms-grid", |ui| {
                form::label(ui, &s.t("ssh-perms-owner"));
                form::text_field(ui, &mut e.owner, &s.t("ssh-perms-owner"));
                ui.end_row();
                form::label(ui, &s.t("ssh-perms-group"));
                form::text_field(ui, &mut e.group, &s.t("ssh-perms-group"));
                ui.end_row();
                form::label(ui, &s.t("ssh-perms-mode"));
                // Typing a number ticks the boxes; anything that is not a
                // mode leaves them alone rather than guessing.
                if form::text_field(ui, &mut e.typed, "644").changed()
                    && let Some(m) = perms::parse_octal(&e.typed)
                {
                    e.mode = m;
                }
                ui.end_row();
            });
            ui.add_space(8.0);
            egui::Grid::new("ssh-perms-bits")
                .num_columns(4)
                .spacing([18.0, 6.0])
                .show(ui, |ui| {
                    ui.label("");
                    for key in ["ssh-perms-read", "ssh-perms-write", "ssh-perms-execute"] {
                        ui.label(
                            egui::RichText::new(s.t(key))
                                .small()
                                .color(theme.text_muted),
                        );
                    }
                    ui.end_row();
                    for (who, key) in perms::Who::ALL.into_iter().zip([
                        "ssh-perms-user",
                        "ssh-perms-group-row",
                        "ssh-perms-other",
                    ]) {
                        ui.label(s.t(key));
                        for bit in perms::Bit::ALL {
                            let mut on = perms::has(e.mode, who, bit);
                            if ui.checkbox(&mut on, "").changed() {
                                e.mode = perms::with(e.mode, who, bit, on);
                                e.typed = perms::to_octal(e.mode);
                            }
                        }
                        ui.end_row();
                    }
                });
            ui.add_space(6.0);
            ui.label(
                egui::RichText::new(format!(
                    "{}  {}",
                    perms::to_octal(e.mode),
                    perms::to_symbolic(e.mode)
                ))
                .monospace()
                .color(theme.text_muted),
            );
            ui.add_space(12.0);
            hs_ui::dialog::button_row(ui, |ui| {
                if form::primary_button(ui, theme, &format!("{} {}", ph::FLOPPY_DISK, s.t("save")))
                    .clicked()
                {
                    apply = true;
                }
                if form::button(ui, theme, ph::X, &s.t("cancel")).clicked() {
                    cancel = true;
                }
            });
        });
        if m.should_close() {
            cancel = true;
        }
        if cancel {
            return;
        }
        if !apply {
            self.perms = Some(e);
            return;
        }
        let (was_mode, was_owner, was_group) = e.was.clone();
        if e.mode != was_mode {
            let path = e.path.clone();
            let mode = e.mode;
            self.echo_sftp(format!(
                "chmod {} {}",
                perms::to_octal(mode),
                hs_ssh::shell_quote(&path)
            ));
            let done = self.after_job(
                s,
                s.i18n.t_args(
                    "ssh-perms-changed",
                    &[("name", &e.name), ("mode", &perms::to_octal(mode))],
                ),
            );
            self.with_sftp_write(
                s,
                format!("chmod {} {path}", perms::to_octal(mode)),
                "chmod",
                format!("{path} to {}", perms::to_octal(mode)),
                move |sftp, _h| async move {
                    let attrs = hs_ssh::FileAttributes {
                        permissions: Some(mode),
                        ..Default::default()
                    };
                    let r = sftp
                        .set_metadata(path, attrs)
                        .await
                        .map_err(|e| e.to_string());
                    done(r.clone());
                    r
                },
            );
        }
        // Owner and group go through the shell, so the command and anything
        // it says are in front of the user.
        if (e.owner != was_owner || e.group != was_group)
            && let Some(sess) = &self.session
        {
            let who = if e.group.trim().is_empty() {
                e.owner.trim().to_string()
            } else {
                format!("{}:{}", e.owner.trim(), e.group.trim())
            };
            if !who.is_empty() && who != ":" {
                sess.write(format!(" chown {} {}\n", who, hs_ssh::shell_quote(&e.path)).as_bytes());
            }
        }
        let _ = e.is_dir;
    }

    /// The right-click menu for a file or folder. Everything the pane can
    /// do to one entry lives here; the pane itself has no action bar.
    fn entry_menu(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        let Some((idx, pos)) = self.entry_menu else {
            return;
        };
        let s = cx.services;
        let theme = Theme::from_settings(&s.settings.read().appearance);
        let (dir, entry) = {
            let sh = self.shared.lock();
            (sh.remote.path.clone(), sh.remote.entries.get(idx).cloned())
        };
        let Some(e) = entry else {
            self.entry_menu = None;
            return;
        };
        let target = Self::join(&dir, &e.name);
        let mut close = false;
        let area = egui::Area::new(self.view.id.with("sftp-menu"))
            .order(egui::Order::Foreground)
            .fixed_pos(pos)
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_min_width(190.0);
                    if !e.is_dir
                        && ui
                            .button(format!("{} {}", ph::FILE_TEXT, s.t("ssh-open-in-editor")))
                            .clicked()
                    {
                        self.open_in_editor(cx, target.clone());
                        close = true;
                    }
                    if ui
                        .button(format!("{} {}", ph::PENCIL, s.t("ssh-rename")))
                        .clicked()
                    {
                        self.rename = Some((target.clone(), e.name.clone()));
                        close = true;
                    }
                    ui.separator();
                    if !e.is_dir
                        && ui
                            .button(format!("{} {}", ph::DOWNLOAD_SIMPLE, s.t("ssh-download")))
                            .clicked()
                    {
                        let ask = SshAsk::Download {
                            remote: target.clone(),
                            name: e.name.clone(),
                        };
                        self.file_ask.ask(ask, || {
                            hs_core::file_dialog::Dialog::new()
                                .set_file_name(&e.name)
                                .save_file()
                        });
                        close = true;
                    }
                    // A folder, or a file someone wants compressed.
                    ui.menu_button(
                        format!("{} {}", ph::FILE_ZIP, s.t("ssh-download-zipped")),
                        |ui| {
                            for format in hs_core::archive::Format::ALL {
                                if ui
                                    .button(format!(
                                        "{} {}",
                                        ph::FILE_ZIP,
                                        format.extension().to_uppercase()
                                    ))
                                    .clicked()
                                {
                                    self.download_zipped(target.clone(), e.name.clone(), format);
                                    ui.close();
                                    close = true;
                                }
                            }
                        },
                    );
                    ui.separator();
                    if ui
                        .button(format!("{} {}", ph::COPY, s.t("ssh-copy-file")))
                        .tip(s.t("ssh-copy-file-tip"))
                        .clicked()
                    {
                        self.copy_to_clipboard(s, target.clone(), e.name.clone());
                        close = true;
                    }
                    if ui
                        .button(format!(
                            "{} {}",
                            ph::CLIPBOARD_TEXT,
                            s.t("editor-copy-path")
                        ))
                        .clicked()
                    {
                        ui.ctx().copy_text(target.clone());
                        close = true;
                    }
                    ui.separator();
                    if ui
                        .button(
                            egui::RichText::new(format!("{} {}", ph::TRASH, s.t("ssh-delete")))
                                .color(theme.error),
                        )
                        .clicked()
                    {
                        self.confirm_delete = Some(target.clone());
                        close = true;
                    }
                    ui.separator();
                    if ui
                        .button(format!("{} {}", ph::LOCK_KEY, s.t("ssh-perms")))
                        .clicked()
                    {
                        self.perms = Some(PermsEdit {
                            path: target.clone(),
                            name: e.name.clone(),
                            is_dir: e.is_dir,
                            mode: perms::permission_bits(e.mode),
                            typed: perms::to_octal(e.mode),
                            owner: e.owner.clone(),
                            group: e.group.clone(),
                            was: (
                                perms::permission_bits(e.mode),
                                e.owner.clone(),
                                e.group.clone(),
                            ),
                        });
                        close = true;
                    }
                    if e.is_dir {
                        ui.separator();
                        if ui
                            .button(format!(
                                "{} {}",
                                ph::TERMINAL_WINDOW,
                                s.t("editor-open-terminal-here")
                            ))
                            .clicked()
                        {
                            if let Some(sess) = &self.session {
                                sess.write(
                                    format!(" cd {}\n", hs_ssh::shell_quote(&target)).as_bytes(),
                                );
                            }
                            close = true;
                        }
                    }
                });
            });
        // A click anywhere else puts the menu away. The menu's own rect is
        // tested here rather than trusting clicked_elsewhere, which reports
        // true for clicks on the area's own buttons.
        let clicked_out = ui.input(|i| i.pointer.any_click())
            && ui
                .input(|i| i.pointer.interact_pos())
                .is_some_and(|p| !area.response.rect.contains(p));
        if close || clicked_out || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.entry_menu = None;
        }
    }

    /// Fetch a remote file or folder and pack it into one archive the user
    /// picks a place for. The fetch is a job like any other transfer; the
    /// packing happens on a worker so a large tree does not stall the UI.
    fn download_zipped(&mut self, remote: String, name: String, format: hs_core::archive::Format) {
        let file_name = format.file_name(&name);
        let ask = SshAsk::Zipped {
            remote,
            name,
            format,
        };
        self.file_ask.ask(ask, || {
            hs_core::file_dialog::Dialog::new()
                .set_file_name(file_name)
                .save_file()
        });
    }

    /// What a native file dialog answered, with what it was asked for
    /// (BUG-0098): taken at the start of a frame.
    fn take_file_answer(&mut self, s: &Services) {
        let Some((ask, paths)) = self.file_ask.take_many() else {
            return;
        };
        match ask {
            SshAsk::Upload(dir) => self.upload_files(s, dir, paths),
            SshAsk::Download { remote, name } => {
                let Some(local) = paths.into_iter().next() else {
                    return;
                };
                let done = self.after_job(s, s.i18n.t_args("ssh-downloaded", &[("name", &name)]));
                self.with_sftp(s, format!("Download {name}"), move |sftp, h| async move {
                    let r = download_file(&sftp, &remote, &local, &h).await;
                    done(r.clone());
                    r
                });
            }
            SshAsk::Zipped {
                remote,
                name,
                format,
            } => {
                if let Some(target) = paths.into_iter().next() {
                    self.download_zipped_to(s, remote, name, format, target);
                }
            }
        }
    }

    fn download_zipped_to(
        &mut self,
        s: &Services,
        remote: String,
        name: String,
        format: hs_core::archive::Format,
        target: PathBuf,
    ) {
        let staging = s
            .paths
            .tmp()
            .join(format!("sftp-zip-{}", hs_core::new_id()));
        if let Err(e) = std::fs::create_dir_all(&staging) {
            self.shared.lock().remote.error = Some(e.to_string());
            return;
        }
        let done = self.after_job(s, s.i18n.t_args("ssh-zipped", &[("name", &name)]));
        let fetched = staging.join(&name);
        let refused = refused_name(s);
        self.with_sftp(s, format!("Download {name}"), move |sftp, h| async move {
            let r = download_tree(&sftp, &remote, &staging, &refused, &h)
                .await
                .and_then(|_| {
                    // A folder packs as itself; a single file packs as the
                    // folder it was fetched into, under its own name.
                    let dir = if fetched.is_dir() { &fetched } else { &staging };
                    hs_core::archive::pack(dir, &target, format).map(|n| n as u64)
                });
            let _ = std::fs::remove_dir_all(&staging);
            done(r.clone().map(|_| ()));
            r.map(|_| ())
        });
    }

    /// Copy the entry the table has selected, if any.
    fn copy_selected(&mut self, s: &Services) {
        let Some(e) = self.selected_entry() else {
            return;
        };
        let path = self.shared.lock().remote.path.clone();
        let target = Self::join(&path, &e.name);
        self.copy_to_clipboard(s, target, e.name.clone());
    }

    /// Copy a remote file or folder to the system clipboard: it is fetched
    /// into a folder of its own under the data directory first, because the
    /// clipboard can only carry paths that exist.
    fn copy_to_clipboard(&mut self, s: &Services, remote: String, name: String) {
        // Under the data folder's scratch space, which is cleared on start
        // (ADR-017): nothing is written outside the portable folder.
        let dir = s
            .paths
            .tmp()
            .join(format!("sftp-copy-{}", hs_core::new_id()));
        if let Err(e) = std::fs::create_dir_all(&dir) {
            self.shared.lock().remote.error = Some(e.to_string());
            return;
        }
        let done = self.after_job(s, s.i18n.t_args("ssh-copied", &[("name", &name)]));
        let target = dir.join(&name);
        let refused = refused_name(s);
        self.with_sftp(s, format!("Copy {name}"), move |sftp, h| async move {
            let r = download_tree(&sftp, &remote, &dir, &refused, &h)
                .await
                .and_then(|_| hs_core::clipboard_files::write(&[target]));
            done(r.clone());
            r
        });
    }

    /// The remote folder on screen, and its host and path as one name;
    /// `None` while there is none to upload into.
    fn drop_place(&self) -> Option<(String, String)> {
        if self.status != Status::Connected {
            return None;
        }
        let sh = self.shared.lock();
        if sh.sftp.is_none() || sh.remote.path.is_empty() {
            return None;
        }
        let dir = sh.remote.path.clone();
        let place = format!("{}:{dir}", self.conn_name);
        Some((dir, place))
    }

    /// Upload whatever the clipboard holds into the folder on screen.
    fn paste_from_clipboard(&mut self, s: &Services) {
        let paths = hs_core::clipboard_files::read();
        if paths.is_empty() {
            self.shared.lock().remote.error = Some(s.t("ssh-paste-empty"));
            return;
        }
        let remote = self.shared.lock().remote.path.clone();
        self.upload_items(s, remote, paths);
    }

    /// Upload files and whole folders into `remote`, as one job.
    fn upload_items(&mut self, s: &Services, remote: String, paths: Vec<PathBuf>) {
        let count = paths.len();
        let done = self.after_job(s, s.i18n.t_args("ssh-pasted", &[("n", &count.to_string())]));
        self.with_sftp_write(
            s,
            format!("Upload {count} items"),
            "upload",
            remote.clone(),
            move |sftp, h| async move {
                let mut r = Ok(());
                for p in &paths {
                    if let Err(e) = upload_tree(&sftp, p, &remote, &h).await {
                        r = Err(e);
                        break;
                    }
                }
                done(r.clone());
                r
            },
        );
    }

    fn new_tunnel_form(&mut self, services: &Services) {
        let ssh_id = self
            .state
            .conn_id
            .clone()
            .or_else(|| {
                services
                    .connections
                    .read()
                    .of_kind("ssh")
                    .next()
                    .map(|c| c.id.clone())
            })
            .unwrap_or_default();
        self.tunnel_form = Some(TunnelForm {
            ssh_id,
            remote_host: "localhost".into(),
            ..Default::default()
        });
    }

    /// Port forwards (docs/tools/ssh-sftp.md §8): the list from the
    /// `Tunnels` service, each with its traffic and a stop button, and the
    /// "New Tunnel" form.
    fn tunnels_section(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext, theme: &Theme) {
        let s = cx.services;
        form::header_bar(ui, theme, |ui| {
            ui.label(egui::RichText::new(s.t("ssh-tunnels")).strong().size(15.0));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if form::icon_button(ui, theme, ph::PLUS, 16.0, false)
                    .tip(s.t("ssh-tunnel-new"))
                    .clicked()
                {
                    self.new_tunnel_form(s);
                }
            });
        });
        let tunnels = s.tunnels.list();
        if !tunnels.is_empty() {
            // Byte counters move without other UI events.
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs(1));
        }
        // **Grouped by host.** A host usually carries several forwards -
        // a database, an admin page, a metrics port - and a flat list
        // repeated "via web-01" on each row without ever saying that the
        // three belonged together (owner's requirement, 2026-10-26).
        let mut by_host: Vec<(String, Vec<&TunnelInfo>)> = Vec::new();
        for t in &tunnels {
            match by_host.iter_mut().find(|(via, _)| *via == t.via) {
                Some((_, rows)) => rows.push(t),
                None => by_host.push((t.via.clone(), vec![t])),
            }
        }
        for (via, rows) in &by_host {
            // The header wears the host's own coloured mark (CR-0071).
            let mark = rows
                .first()
                .and_then(|t| {
                    s.connections
                        .read()
                        .by_id(&t.spec.ssh_id)
                        .map(hs_ui::icons::profile_conn_icon)
                })
                .unwrap_or_else(|| hs_ui::icons::ConnIcon::glyph(ph::COMPUTER_TOWER));
            ui.add_space(4.0);
            form::centred_row(ui, |ui| {
                host_mark(ui, theme, &mark);
                ui.label(
                    egui::RichText::new(via.as_str())
                        .small()
                        .strong()
                        .color(theme.text_muted),
                );
                hs_ui::toolbar::hard_right(ui, |ui| {
                    ui.label(
                        egui::RichText::new(rows.len().to_string())
                            .small()
                            .color(theme.text_muted),
                    );
                });
            });
            for t in rows {
                self.tunnel_row(ui, cx, theme, t);
                ui.add_space(2.0);
            }
        }
        if tunnels.is_empty() && self.tunnel_form.is_none() {
            ui.label(egui::RichText::new(s.t("ssh-tunnels-none")).weak());
        }
        if let Some(form_state) = &mut self.tunnel_form {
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
            let mut start = false;
            let mut cancel = false;
            let mut keep_open = false;
            // One card, a heading, and the fields in the order they are
            // thought about: which host, which port on it, where it
            // surfaces here.
            egui::Frame::new()
                .fill(theme.panel_bg)
                .stroke(egui::Stroke::new(1.0, theme.border))
                .inner_margin(egui::Margin::same(10))
                .corner_radius(egui::CornerRadius::same(6))
                .show(ui, |ui| {
                    ui.label(
                        egui::RichText::new(s.t("ssh-tunnel-new-title"))
                            .strong()
                            .size(13.0),
                    );
                    ui.add_space(6.0);
                    // A name first, so two forwards through one host read
                    // apart in the list (FEAT-0098). Optional: the ports
                    // stand in for one left blank.
                    ui.label(egui::RichText::new(s.t("ssh-tunnel-name")).weak());
                    ui.add(
                        hs_ui::form::line_edit(&mut form_state.name)
                            .hint_text(s.t("ssh-tunnel-name-hint"))
                            .desired_width(f32::INFINITY),
                    );
                    ui.label(egui::RichText::new(s.t("ssh-tunnel-via")).weak());
                    let current = hosts.iter().find(|(id, ..)| *id == form_state.ssh_id);
                    // No host picked yet: the computer the host groups use.
                    let unpicked = hs_ui::icons::ConnIcon::glyph(ph::COMPUTER_TOWER);
                    let current_mark =
                        hs_ui::form::Mark::conn(current.map_or(unpicked, |h| h.2), theme);
                    let current = current.map(|(_, n, _)| n.clone()).unwrap_or_default();
                    hs_ui::form::match_field_height(ui);
                    // Widths below stay inside the sidebar: anything wider
                    // grows the panel a little every frame.
                    let grown = hs_ui::form::growing_combo(ui, egui::Id::new("ssh-tunnel-host"))
                        .width((ui.available_width() - 24.0).max(60.0));
                    hs_ui::form::mark_combo(ui, grown, current_mark, current, |ui| {
                        for (id, name, icon) in &hosts {
                            hs_ui::form::mark_selectable_value(
                                ui,
                                &mut form_state.ssh_id,
                                id.clone(),
                                hs_ui::form::Mark::conn(*icon, theme),
                                name,
                            );
                        }
                    });
                    ui.label(egui::RichText::new(s.t("ssh-tunnel-remote-host")).weak());
                    ui.add(
                        hs_ui::form::line_edit(&mut form_state.remote_host)
                            .hint_text("localhost")
                            .desired_width(f32::INFINITY),
                    );
                    ui.label(egui::RichText::new(s.t("ssh-tunnel-remote-port")).weak());
                    ui.add(
                        hs_ui::form::line_edit(&mut form_state.remote_port)
                            .hint_text("5432")
                            .desired_width(f32::INFINITY),
                    );
                    ui.label(egui::RichText::new(s.t("ssh-tunnel-local")).weak());
                    ui.add(
                        hs_ui::form::line_edit(&mut form_state.local_port)
                            .hint_text(s.t("ssh-tunnel-local-hint"))
                            .desired_width(f32::INFINITY),
                    );
                    form::hint(ui, theme, &s.t("ssh-tunnel-local-blank-hint"));
                    ui.checkbox(&mut form_state.keep, s.t("ssh-tunnel-keep"))
                        .tip(s.t("ssh-tunnel-keep-tip"));
                    if let Some(e) = &form_state.error {
                        ui.add_space(4.0);
                        ui.colored_label(theme.error, e);
                    }
                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = form::BUTTON_GAP;
                        let start_label = format!("{} {}", ph::PLAY, s.t("ssh-tunnel-start"));
                        if form::primary_button(ui, theme, &start_label).clicked() {
                            start = true;
                        }
                        // Adding a second forward through the same host is
                        // the common case, so the card stays open with the
                        // host kept and only the ports to fill in.
                        if form::button(ui, theme, ph::PLUS, &s.t("ssh-tunnel-add-another"))
                            .tip(s.t("ssh-tunnel-add-another-tip"))
                            .clicked()
                        {
                            start = true;
                            keep_open = true;
                        }
                        if form::button(ui, theme, ph::X, &s.t("close")).clicked() {
                            cancel = true;
                        }
                    });
                });
            if start {
                match parse_tunnel_form(form_state) {
                    Ok(spec) => {
                        if form_state.keep {
                            let kept = hs_ssh::profile::SavedForward {
                                remote_host: spec.remote_host.clone(),
                                remote_port: spec.remote_port,
                                local_port: spec.local_port,
                                auto: true,
                                name: spec.name.clone(),
                            };
                            Self::edit_saved_forwards(s, &spec.ssh_id, |v| {
                                if !v.contains(&kept) {
                                    v.push(kept);
                                }
                            });
                        }
                        s.tunnels.open(spec);
                        if keep_open {
                            // The host stays; the name and ports are what differ.
                            form_state.name.clear();
                            form_state.remote_port.clear();
                            form_state.local_port.clear();
                            form_state.error = None;
                        } else {
                            self.tunnel_form = None;
                        }
                    }
                    Err(key) => form_state.error = Some(s.t(key)),
                }
            } else if cancel {
                self.tunnel_form = None;
            }
        }
    }

    fn tunnel_row(&self, ui: &mut egui::Ui, cx: &mut ToolContext, theme: &Theme, t: &TunnelInfo) {
        let s = cx.services;
        let local = match &t.state {
            TunnelState::Listening { local_port } => local_port.to_string(),
            _ if t.spec.local_port != 0 => t.spec.local_port.to_string(),
            _ => "…".into(),
        };
        let title = tunnel_title(
            &t.spec.name,
            &local,
            &t.spec.remote_host,
            t.spec.remote_port,
        );
        let detail = match &t.state {
            TunnelState::Starting => s.t("ssh-tunnel-starting"),
            TunnelState::Failed(e) => tunnel_error_text(s, e),
            TunnelState::Listening { .. } => s.i18n.t_args(
                "ssh-tunnel-traffic",
                &[
                    ("via", &t.via),
                    ("open", &t.open.to_string()),
                    ("up", &human_size(t.bytes_up)),
                    ("down", &human_size(t.bytes_down)),
                ],
            ),
        };
        // The tunnel's own coloured picture, here and in the shell's
        // Tunnels view alike; a failed one shows the warning in the error
        // colour instead (CR-0071).
        let icon = match &t.state {
            TunnelState::Failed(_) => hs_ui::icons::ConnIcon {
                glyph: ph::WARNING,
                image: None,
                tint: hs_ui::icons::ConnTint::Brand(theme.error),
            },
            TunnelState::Starting | TunnelState::Listening { .. } => tunnel_icon(),
        };
        // The row takes exactly the sidebar width (list_row paints its text);
        // the stop button is overlaid on its right end, never beside it, or
        // the side panel would grow a little every frame.
        let r = form::conn_list_row(ui, theme, false, icon, &title, Some(&detail));
        let stop_rect = egui::Rect::from_center_size(
            egui::pos2(r.rect.right() - 16.0, r.rect.center().y),
            egui::vec2(24.0, 24.0),
        );
        let stop = ui.interact(stop_rect, r.id.with("stop"), egui::Sense::click());
        stop.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, s.t("ssh-tunnel-stop"))
        });
        if r.hovered() || stop.hovered() {
            if stop.hovered() {
                ui.painter().rect_filled(
                    stop_rect,
                    egui::CornerRadius::same(4),
                    theme.surface_hover,
                );
            }
            ui.painter().text(
                stop_rect.center(),
                egui::Align2::CENTER_CENTER,
                ph::X,
                egui::FontId::proportional(14.0),
                theme.text,
            );
        }
        if stop.tip(s.t("ssh-tunnel-stop")).clicked() {
            s.tunnels.stop(t.id);
            return;
        }
        let r = if let TunnelState::Failed(_) = &t.state {
            r.tip(detail.clone())
        } else {
            r
        };
        if let TunnelState::Listening { local_port } = &t.state
            && r.tip(s.t("ssh-tunnel-copy")).clicked()
        {
            ui.ctx().copy_text(format!("127.0.0.1:{local_port}"));
            cx.toast(ToastLevel::Info, s.t("ssh-tunnel-copied"));
        }
    }
}

/// A tunnel's picture, the same wherever a tunnel is drawn: two plugs
/// joined, in a teal of its own (CR-0071). No Material picture shows a
/// tunnel, so it is the glyph in colour.
/// Whether a tab drawn on frame `now` has just come to the front: it was
/// never drawn, or the frame before this one did not draw it. `ui` runs
/// only for a visible tab, and a second pass of the same frame is not a
/// new arrival.
fn became_active(last: Option<u64>, now: u64) -> bool {
    last.is_none_or(|l| now > l.saturating_add(1))
}

fn tunnel_icon() -> hs_ui::icons::ConnIcon {
    hs_ui::icons::branded(ph::PLUGS_CONNECTED, [0x26, 0xa6, 0x9a])
}

/// A host's coloured mark (its OS logo, or its glyph in its colour) drawn
/// inline before a group header's name (CR-0071).
fn host_mark(ui: &mut egui::Ui, theme: &Theme, icon: &hs_ui::icons::ConnIcon) {
    match icon.image {
        Some(uri) => {
            ui.add(egui::Image::new(uri).fit_to_exact_size(egui::Vec2::splat(14.0)));
        }
        None => {
            ui.label(
                egui::RichText::new(icon.glyph).color(icon.glyph_colour(theme, theme.text_muted)),
            );
        }
    }
}

/// What a forward is called in the list: its name, when it was given one,
/// then the ports (FEAT-0098); the ports alone otherwise.
fn tunnel_title(name: &str, local: &str, remote_host: &str, remote_port: u16) -> String {
    let ports = format!(":{local} {} {remote_host}:{remote_port}", ph::ARROW_RIGHT);
    if name.trim().is_empty() {
        ports
    } else {
        format!("{} · {ports}", name.trim())
    }
}

/// Ask the host what it is, and read the answer.
///
/// Bounded: a host that never answers must not leave a task waiting for
/// ever, and the output is tiny, so a few seconds and a few kilobytes
/// are plenty. `None` means "nothing useful came back", which is not an
/// error worth showing anyone.
async fn probe_os(client: &SshClient) -> Option<hs_ssh::os::Detected> {
    use hs_ssh::exec::ExecChunk;
    let mut stream = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        client.exec(hs_ssh::os::PROBE),
    )
    .await
    .ok()?
    .ok()?;
    let mut out = Vec::new();
    let read = async {
        while let Some(chunk) = stream.next().await {
            match chunk {
                ExecChunk::Stdout(b) => out.extend_from_slice(&b),
                ExecChunk::Exit(_) => break,
                ExecChunk::Stderr(_) => {}
            }
            if out.len() > 8192 {
                break;
            }
        }
    };
    let _ = tokio::time::timeout(std::time::Duration::from_secs(10), read).await;
    let text = String::from_utf8_lossy(&out);
    let found = hs_ssh::os::parse(&text);
    (found.os != hs_ssh::os::HostOs::Unknown).then_some(found)
}

/// Run one command over the exec channel and return its stdout, bounded
/// in time and size (the monitor's reading).
async fn exec_text(client: &SshClient, command: &str, secs: u64) -> Result<String, String> {
    use hs_ssh::exec::ExecChunk;
    let mut stream =
        tokio::time::timeout(std::time::Duration::from_secs(secs), client.exec(command))
            .await
            .map_err(|_| "timed out".to_string())?
            .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    let read = async {
        while let Some(chunk) = stream.next().await {
            match chunk {
                ExecChunk::Stdout(b) => out.extend_from_slice(&b),
                ExecChunk::Exit(_) => break,
                ExecChunk::Stderr(_) => {}
            }
            if out.len() > 64 * 1024 {
                break;
            }
        }
    };
    let _ = tokio::time::timeout(std::time::Duration::from_secs(secs), read).await;
    Ok(String::from_utf8_lossy(&out).into_owned())
}

fn parse_tunnel_form(f: &TunnelForm) -> Result<ForwardSpec, &'static str> {
    if f.ssh_id.is_empty() {
        return Err("ssh-tunnel-need-host");
    }
    let remote_port: u16 = f
        .remote_port
        .trim()
        .parse()
        .ok()
        .filter(|p| *p > 0)
        .ok_or("ssh-tunnel-bad-port")?;
    let local_port: u16 = if f.local_port.trim().is_empty() {
        0
    } else {
        f.local_port
            .trim()
            .parse()
            .map_err(|_| "ssh-tunnel-bad-port")?
    };
    let host = f.remote_host.trim();
    Ok(ForwardSpec {
        ssh_id: f.ssh_id.clone(),
        remote_host: if host.is_empty() {
            "localhost".into()
        } else {
            host.into()
        },
        remote_port,
        local_port,
        name: f.name.trim().to_string(),
    })
}

fn tunnel_error_text(s: &Services, e: &TunnelError) -> String {
    match e {
        TunnelError::NoProfile => s.t("ssh-no-profile"),
        TunnelError::VaultLocked => s.t("ssh-vault-locked"),
        TunnelError::NoPassword => s.t("ssh-no-password"),
        TunnelError::UnknownHostKey => s.t("ssh-tunnel-untrusted"),
        TunnelError::Other(e) => e.clone(),
    }
}

impl SshTool {
    // ---- depth programme, phase E: tunnels pane, broadcast, monitor ----

    /// Forwards kept on this host's profile with `auto`, started once a
    /// tab connects (docs/tools/ssh-sftp.md §8). One already listening
    /// for the same target is left alone.
    fn start_saved_forwards(&self, s: &Services) {
        let Some((_, _, f)) = self.fields(s) else {
            return;
        };
        let Some(id) = self.state.conn_id.clone() else {
            return;
        };
        let live = s.tunnels.list();
        for fw in f.forwards.iter().filter(|f| f.auto) {
            let dup = live.iter().any(|t| {
                t.spec.ssh_id == id
                    && t.spec.remote_host == fw.remote_host
                    && t.spec.remote_port == fw.remote_port
                    && !matches!(t.state, TunnelState::Failed(_))
            });
            if !dup {
                s.tunnels.open(ForwardSpec {
                    ssh_id: id.clone(),
                    remote_host: fw.remote_host.clone(),
                    remote_port: fw.remote_port,
                    local_port: fw.local_port,
                    name: fw.name.clone(),
                });
            }
        }
    }

    /// Add a forward to a host's profile (from the New Tunnel form's
    /// "keep" tick) or take one off it.
    fn edit_saved_forwards(
        s: &Services,
        ssh_id: &str,
        change: impl FnOnce(&mut Vec<hs_ssh::profile::SavedForward>),
    ) {
        let mut conns = s.connections.write();
        let Some(mut p) = conns.by_id(ssh_id).cloned() else {
            return;
        };
        let mut f = SshFields::from_table(&p.fields);
        change(&mut f.forwards);
        f.write_into(&mut p.fields);
        let _ = conns.upsert(p);
    }

    /// The Tunnels pane above the shell: the live list and form the
    /// sidebar has, plus the forwards kept on this host's profile.
    fn tunnels_panel(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext, theme: &Theme) {
        let s = cx.services;
        let fields = self.fields(s);
        let conn_id = self.state.conn_id.clone();
        // The surface colour with a rounded border, so the card reads as
        // a card against the terminal behind it (CR-0034).
        egui::Frame::new()
            .fill(theme.surface)
            .stroke(egui::Stroke::new(1.0, theme.border))
            .corner_radius(egui::CornerRadius::same(6))
            .inner_margin(egui::Margin::same(10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                // Up to 60 % of the terminal column, so the whole section -
                // live tunnels and Kept Forwards - is seen at a normal
                // window size; past that it scrolls, with a visible bar,
                // instead of a row half cut at the edge (owner, CR-0070).
                let max_h = (ui.available_height() * 0.6).clamp(120.0, 520.0);
                egui::ScrollArea::vertical()
                    .id_salt(("ssh-tunnels-pane", self.serial))
                    .max_height(max_h)
                    .auto_shrink([false, true])
                    .scroll_bar_visibility(
                        egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded,
                    )
                    .show(ui, |ui| {
                        self.tunnels_section(ui, cx, theme);
                        // A gap above the heading and before its first
                        // row, so the section reads apart (CR-0071).
                        ui.add_space(form::ROW_GAP);
                        ui.label(
                            egui::RichText::new(s.t("ssh-saved-forwards"))
                                .strong()
                                .size(13.0),
                        );
                        form::hint(ui, theme, &s.t("ssh-saved-forwards-hint"));
                        ui.add_space(form::ROW_GAP);
                        let (Some((_, _, f)), Some(id)) = (fields, conn_id) else {
                            return;
                        };
                        if f.forwards.is_empty() {
                            ui.label(egui::RichText::new(s.t("ssh-saved-forwards-none")).weak());
                        }
                        let mut remove: Option<usize> = None;
                        let mut toggle_auto: Option<usize> = None;
                        for (i, fw) in f.forwards.iter().enumerate() {
                            // The actions in a fixed column at the right
                            // edge, the same on every row; the name takes
                            // what is left and truncates; all on one
                            // middle line (CR-0071).
                            form::centred_row(ui, |ui| {
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if form::icon_button(
                                            ui,
                                            theme,
                                            hs_ui::icons::TRASH,
                                            14.0,
                                            false,
                                        )
                                        .tip(s.t("ssh-saved-forward-remove"))
                                        .clicked()
                                        {
                                            remove = Some(i);
                                        }
                                        if ui
                                            .small_button(format!(
                                                "{} {}",
                                                ph::PLAY,
                                                s.t("ssh-saved-forward-start")
                                            ))
                                            .clicked()
                                        {
                                            s.tunnels.open(ForwardSpec {
                                                ssh_id: id.clone(),
                                                remote_host: fw.remote_host.clone(),
                                                remote_port: fw.remote_port,
                                                local_port: fw.local_port,
                                                name: fw.name.clone(),
                                            });
                                        }
                                        let mut auto = fw.auto;
                                        if ui
                                            .checkbox(&mut auto, s.t("ssh-saved-forward-auto"))
                                            .tip(s.t("ssh-saved-forward-auto-tip"))
                                            .changed()
                                        {
                                            toggle_auto = Some(i);
                                        }
                                        let local = if fw.local_port == 0 {
                                            "any".to_string()
                                        } else {
                                            fw.local_port.to_string()
                                        };
                                        ui.with_layout(
                                            egui::Layout::left_to_right(egui::Align::Center),
                                            |ui| {
                                                host_mark(ui, theme, &tunnel_icon());
                                                ui.add(
                                                    egui::Label::new(
                                                        egui::RichText::new(tunnel_title(
                                                            &fw.name,
                                                            &local,
                                                            &fw.remote_host,
                                                            fw.remote_port,
                                                        ))
                                                        .strong(),
                                                    )
                                                    .truncate()
                                                    .selectable(false)
                                                    .sense(egui::Sense::click()),
                                                )
                                                .context_menu(|ui| {
                                                    if ui
                                                        .button(format!(
                                                            "{} {}",
                                                            hs_ui::icons::TRASH,
                                                            s.t("delete")
                                                        ))
                                                        .clicked()
                                                    {
                                                        remove = Some(i);
                                                        ui.close();
                                                    }
                                                });
                                            },
                                        );
                                    },
                                );
                            });
                        }
                        if let Some(i) = toggle_auto {
                            Self::edit_saved_forwards(s, &id, |v| {
                                if let Some(fw) = v.get_mut(i) {
                                    fw.auto = !fw.auto;
                                }
                            });
                        }
                        if remove.is_some() {
                            self.confirm_forward = remove;
                        }
                    });
            });
        ui.add_space(4.0);
        // Delete, from the trash button or the right-click menu, behind a
        // confirmation (CR-0067).
        if let (Some(i), Some(id)) = (self.confirm_forward, self.state.conn_id.clone()) {
            match hs_ui::dialog::confirm(
                ui.ctx(),
                theme,
                "ssh-delete-forward",
                &s.t("ssh-saved-forward-delete"),
                &s.t("ssh-saved-forward-delete-body"),
                &s.t("delete"),
                &s.t("cancel"),
                true,
            ) {
                hs_ui::dialog::DialogResult::Ok => {
                    self.confirm_forward = None;
                    Self::edit_saved_forwards(s, &id, |v| {
                        if i < v.len() {
                            v.remove(i);
                        }
                    });
                }
                hs_ui::dialog::DialogResult::Cancel => self.confirm_forward = None,
                hs_ui::dialog::DialogResult::Open => {}
            }
        }
    }

    /// The server monitor strip (docs/tools/ssh-sftp.md §9): figures
    /// from one script over the exec channel every five seconds.
    fn monitor_strip(&mut self, ui: &mut egui::Ui, s: &Services, theme: &Theme) {
        // Pull a finished reading.
        let raw = self.shared.lock().monitor_raw.take();
        if let Some(r) = raw {
            match r.as_deref().map(monitor::parse) {
                Ok(Some(sample)) => {
                    self.monitor_cpu = self
                        .monitor_cur
                        .as_ref()
                        .and_then(|prev| monitor::cpu_percent(prev, &sample));
                    self.monitor_prev = self.monitor_cur.take();
                    self.monitor_cur = Some(sample);
                    self.monitor_error = None;
                }
                Ok(None) => self.monitor_error = Some(s.t("ssh-monitor-unsupported")),
                Err(e) => self.monitor_error = Some(e.to_string()),
            }
        }
        // Ask again when due.
        let due = self
            .monitor_at
            .is_none_or(|t| t.elapsed() >= monitor::EVERY);
        if due && self.status == Status::Connected {
            let busy = self.shared.lock().monitor_busy;
            let client = self.shared.lock().client.clone();
            if !busy && let Some(client) = client {
                self.monitor_at = Some(std::time::Instant::now());
                self.shared.lock().monitor_busy = true;
                let shared = self.shared.clone();
                let waker = s.runtime.waker();
                s.runtime.spawn(async move {
                    let r = exec_text(&client, monitor::SCRIPT, 8).await;
                    let mut sh = shared.lock();
                    sh.monitor_raw = Some(r);
                    sh.monitor_busy = false;
                    drop(sh);
                    waker.request_repaint();
                });
            }
        }
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs(1));
        egui::Frame::new()
            .fill(theme.surface)
            .stroke(egui::Stroke::new(1.0, theme.border))
            .corner_radius(egui::CornerRadius::same(6))
            .inner_margin(egui::Margin::same(10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let Some(m) = &self.monitor_cur else {
                    match &self.monitor_error {
                        Some(e) => {
                            ui.colored_label(theme.warning, e);
                        }
                        None => {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(s.t("ssh-monitor-waiting"));
                            });
                        }
                    }
                    return;
                };
                let strong = |t: String| egui::RichText::new(t).strong().monospace();
                // Each reading wears an icon and its label in one colour
                // of its own, so the figures scan by shape and hue rather
                // than by reading every word (CR-0034).
                let named =
                    |ui: &mut egui::Ui, icon: &str, label: String, colour: egui::Color32| {
                        ui.label(egui::RichText::new(icon).color(colour));
                        ui.label(egui::RichText::new(label).small().color(colour));
                    };
                let used = m.mem_total_kb.saturating_sub(m.mem_avail_kb);
                let pct = if m.disk_total_kb > 0 {
                    100.0 * m.disk_used_kb as f64 / m.disk_total_kb as f64
                } else {
                    0.0
                };
                let figures: [(&str, String, egui::Color32, String); 5] = [
                    (
                        ph::CPU,
                        s.t("ssh-monitor-cpu"),
                        theme.accent,
                        match self.monitor_cpu {
                            Some(c) => format!("{c:.0}%"),
                            None => "…".into(),
                        },
                    ),
                    (
                        ph::GAUGE,
                        s.t("ssh-monitor-load"),
                        theme.warning,
                        format!("{:.2}  {:.2}  {:.2}", m.load[0], m.load[1], m.load[2]),
                    ),
                    (
                        ph::MEMORY,
                        s.t("ssh-monitor-mem"),
                        theme.secondary,
                        format!(
                            "{} / {}",
                            monitor::human_kb(used),
                            monitor::human_kb(m.mem_total_kb)
                        ),
                    ),
                    (
                        ph::HARD_DRIVES,
                        s.t("ssh-monitor-disk"),
                        theme.success,
                        format!("{pct:.0}% of {}", monitor::human_kb(m.disk_total_kb)),
                    ),
                    (
                        ph::CLOCK,
                        s.t("ssh-monitor-up"),
                        theme.text,
                        monitor::human_uptime(m.uptime_secs),
                    ),
                ];
                // A grid of labelled figures, label and value each in its
                // own aligned column, never one long line (CR-0071).
                egui::Grid::new(("ssh-monitor-figures", self.serial))
                    .num_columns(2)
                    .spacing(egui::vec2(16.0, 4.0))
                    .show(ui, |ui| {
                        for (icon, label, colour, value) in figures {
                            ui.horizontal(|ui| named(ui, icon, label, colour));
                            ui.label(strong(value));
                            ui.end_row();
                        }
                    });
                ui.add_space(form::ROW_GAP);
                ui.horizontal(|ui| {
                    named(
                        ui,
                        ph::LIST_NUMBERS,
                        s.t("ssh-monitor-top"),
                        theme.text_muted,
                    );
                });
                // The top processes as a table, sortable by either figure
                // (CR-0071).
                let columns = [
                    ColumnSpec::new(s.t("ssh-monitor-process"), 220.0),
                    ColumnSpec::new(s.t("ssh-monitor-cpu-pct"), 70.0).numeric(),
                    ColumnSpec::new(s.t("ssh-monitor-mem-pct"), 70.0).numeric(),
                ];
                let rows: Vec<Vec<String>> = m
                    .procs
                    .iter()
                    .map(|(c, mem, name)| {
                        vec![name.clone(), format!("{c:.1}"), format!("{mem:.1}")]
                    })
                    .collect();
                let empty = s.t("ssh-monitor-procs-none");
                let copy = s.t("table-copy-row");
                DataTable {
                    theme,
                    columns: &columns,
                    rows: &rows,
                    row_height: hs_ui::table::row_height(),
                    show_filter: false,
                    copy_row_label: &copy,
                    built_in_menu: true,
                    row_icons: None,
                    empty_hint: Some(&empty),
                }
                .show(ui, &mut self.monitor_table);
            });
        ui.add_space(4.0);
    }
}

impl Tool for SshTool {
    fn wants_home_tab(&self) -> bool {
        true
    }

    fn home_is_dashboard(&self) -> bool {
        true
    }
    /// Which host this session is on.
    fn subtitle(&self) -> Option<String> {
        Some(self.conn_name.clone()).filter(|s| !s.is_empty())
    }

    /// The profile's environment: the shell paints the banner and, for a
    /// protected one, the red frame around the tab.
    fn descriptor(&self) -> &ToolDescriptor {
        &DESCRIPTOR
    }

    fn title(&self) -> Cow<'_, str> {
        if self.conn_name.is_empty() {
            Cow::Borrowed("SSH")
        } else {
            Cow::Owned(self.conn_name.clone())
        }
    }

    /// The host's own OS logo once it is known, so a strip of SSH tabs
    /// says which machine each one is (owner's requirement, 2026-10-26).
    fn tab_icon(&self) -> Option<&'static str> {
        if self.os_id.is_empty() {
            return None;
        }
        Some(hs_ui::icons::os_icon(&self.os_id))
    }

    /// The OS's logo on the tab, once it is known (CR-0036).
    fn tab_icon_uri(&self) -> Option<String> {
        self.tab_icon()?;
        hs_ui::icons::os_conn_icon(&self.os_id).uri()
    }

    /// The OS's colour for the tab's glyph, where it has no logo.
    fn tab_icon_colour(&self) -> Option<egui::Color32> {
        self.tab_icon()?;
        hs_ui::icons::os_conn_icon(&self.os_id).brand()
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        let s = cx.services;
        self.follow_environment(s);
        let theme = Theme::from_settings(&s.settings.read().appearance);
        let (dot, label) = match &self.status {
            Status::Idle => (theme.text_muted, s.t("ssh-idle")),
            Status::Connecting => (theme.warning, s.t("ssh-connecting")),
            Status::Connected => (theme.success, s.t("ssh-connected")),
            Status::Failed(_) => (theme.error, s.t("ssh-failed")),
            Status::Disconnected => (theme.text_muted, s.t("ssh-disconnected")),
        };
        // The host's name is in the header band above, so the toolbar
        // opens with the light that says what the connection is doing
        // (owner's requirement, 2026-10-26).
        hs_ui::toolbar::status(ui, &theme, dot, "●", &label);
        match self.status {
            Status::Connected | Status::Connecting => {
                if hs_ui::toolbar::btn(ui, &theme, ph::PLUGS, &s.t("ssh-disconnect")).clicked() {
                    self.disconnect();
                }
            }
            _ => {
                if self.state.conn_id.is_some()
                    && hs_ui::toolbar::btn(ui, &theme, ph::PLUGS_CONNECTED, &s.t("ssh-connect"))
                        .clicked()
                {
                    self.connect(s);
                }
            }
        }
        if hs_ui::toolbar::btn(ui, &theme, ph::ERASER, &s.t("terminal-clear")).clicked()
            && let Some(sess) = &self.session
        {
            sess.write(b"\x1b[3J\x1b[2J\x1b[H");
        }
        hs_ui::form::toggle_value(
            ui,
            &mut self.state.sync_cwd,
            format!("{} {}", ph::FOLDER_OPEN, s.t("ssh-sync-cwd")),
        )
        .tip(s.t("ssh-sync-cwd-hint"));
        // Tunnels and Monitor sit with the session's actions, just before
        // Broadcast - they are views of this session, not panes of the
        // work area (owner, 2026-11-06, reversing their move to the left).
        hs_ui::toolbar::toggle(
            ui,
            &theme,
            &mut self.tunnels_open,
            ph::ARROWS_LEFT_RIGHT,
            &s.t("ssh-tunnels"),
        )
        .tip(s.t("ssh-tunnels-pane-tip"));
        hs_ui::toolbar::toggle(
            ui,
            &theme,
            &mut self.monitor_open,
            ph::GAUGE,
            &s.t("ssh-monitor"),
        )
        .tip(s.t("ssh-monitor-tip"));
        // Broadcast reads red while it is on: every keystroke here lands
        // on every other shell of this host, which is worth seeing.
        let peers = self
            .state
            .conn_id
            .as_deref()
            .map_or(0, |id| broadcast::peers(self.serial, id));
        let label = if self.broadcast {
            egui::RichText::new(format!(
                "{} {} ({peers})",
                ph::BROADCAST,
                s.t("ssh-broadcast")
            ))
            .color(theme.error)
            .strong()
        } else {
            egui::RichText::new(format!("{} {}", ph::BROADCAST, s.t("ssh-broadcast")))
        };
        hs_ui::form::toggle_value(ui, &mut self.broadcast, label).tip(s.t("ssh-broadcast-tip"));
        if self.read_only(s) {
            ui.separator();
            hs_ui::toolbar::label(ui, format!("{} {}", ph::LOCK, s.t("ssh-read-only")))
                .tip(s.t("ssh-read-only-tip"));
        } else if let Some(env) = self.write_lock(s) {
            ui.separator();
            if ui
                .button(format!("{} {}", ph::LOCK, s.t("ssh-protected")))
                .tip(s.i18n.t_args("ssh-unlock-hint", &[("env", &env)]))
                .clicked()
            {
                self.ask_allow_writes(s);
            }
        }
        self.allow_writes_question(ui.ctx(), s);
        let asked = self
            .drop_ask
            .show(ui.ctx(), &theme, &s.i18n, "ssh-drop-upload");
        if let Some((dir, paths)) = asked {
            self.upload_items(s, dir, paths);
        }
        hs_ui::toolbar::hard_right(ui, |ui| {
            // The assistant is the same control in every tool, so it
            // sits in the same place: hard right of the toolbar, away
            // from the buttons that act on what is selected.
            if hs_ui::toolbar::btn(ui, &theme, ph::SPARKLE, &s.t("ai-assistant"))
                .tip(s.t("ai-shared-button-tip"))
                .clicked()
            {
                self.assistant.toggle("SSH");
            }
        });
    }

    fn sidebar(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) -> bool {
        let s = cx.services;
        let theme = Theme::from_settings(&s.settings.read().appearance);
        if form::sidebar_head(
            ui,
            &theme,
            &s.t("ssh-hosts"),
            &[hs_ui::form::SideAction {
                icon: ph::PLUS,
                label: &s.t("ssh-add-host"),
                tip: &s.t("ssh-new-host"),
            }],
        )
        .is_some()
        {
            cx.actions.push(hs_core::tool::Action::RunCommand {
                id: "settings:connection:new:ssh".into(),
            });
        }
        // The fourth piece is the host's own OS logo, once a connect has
        // found out what it is; until then the generic host glyph.
        let hosts: Vec<(String, String, String, bool, hs_ui::icons::ConnIcon)> = s
            .connections
            .read()
            .of_kind("ssh")
            .map(|c| {
                let f = SshFields::from_table(&c.fields);
                // One table for every list that shows a profile, so this
                // sidebar and Settings -> Connections cannot disagree
                // about what a host looks like.
                let icon = hs_ui::icons::profile_conn_icon(c);
                (c.id.clone(), c.name.clone(), f.label(), c.pinned, icon)
            })
            .collect();
        if hosts.is_empty() {
            form::note(ui, &theme, ph::LIGHTBULB, &s.t("ssh-no-hosts"));
            return true;
        }
        // The hosts and the tunnels are two sections of the column, each
        // scrolling on its own.
        //
        // They used to share one scroll area, with the tunnels - and the
        // New Tunnel form - *inside* it. Opening that form put focus in
        // its first field, egui scrolled the focused widget into view,
        // and the host list went above the fold: the saved hosts read as
        // having vanished (owner's report, 2026-10-26). Two areas mean
        // the list keeps its own space whatever the form does.
        let col_h = ui.available_height();
        let hosts_height = (col_h * 0.55).max(140.0);
        // The order is the user's own; a row can be dragged to a new place.
        egui::ScrollArea::vertical()
            .id_salt("ssh-hosts-list")
            .auto_shrink([false, false])
            .max_height(hosts_height)
            .show(ui, |ui| {
                let mut reorder = hs_ui::reorder::Reorder::new("ssh-hosts");
                let mut open: Option<(String, bool)> = None;
                let mut pin: Option<(String, bool)> = None;
                // Edit This Connection takes the user to the profile's own
                // form in Settings, selected and ready: one place manages a
                // connection, and the sidebar is where they are looking.
                let mut edit: Option<String> = None;
                let mut remove: Option<String> = None;
                for (i, (id, name, label, is_pinned, icon)) in hosts.iter().enumerate() {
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
                        if row.response.tip(s.t("ssh-open-host")).clicked() {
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
                    if let Err(e) = s.connections.write().reorder(&["ssh"], from, to) {
                        cx.toast(hs_core::tool::ToastLevel::Error, e.to_string());
                    }
                    ui.ctx().request_repaint();
                }
                // The shell decides which tab this lands in; a host may hold up
                // to three sessions, so clicking one again opens another until it
                // has them.
                if let Some((id, selected)) = open {
                    if selected {
                        // This tab's own host: the click means "back to
                        // the shell", so the caret goes there (CR-0048).
                        self.focus_term = 2;
                        self.focus_soft = false;
                    } else {
                        cx.open("ssh", Some(OpenRequest::Connection { id }));
                    }
                }
            });
        ui.add_space(8.0);
        ui.separator();
        egui::ScrollArea::vertical()
            .id_salt("ssh-tunnels-section")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                self.tunnels_section(ui, cx, &theme);
                ui.add_space(10.0);
                form::note(ui, &theme, ph::LIGHTBULB, &s.t("ssh-hint"));
            });
        true
    }

    fn ui(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        self.follow_environment(cx.services);
        self.take_file_answer(cx.services);
        if self.many.open {
            let s = cx.services;
            let theme = Theme::from_settings(&s.settings.read().appearance);
            self.many.ui(ui, s, &theme);
            return;
        }
        if cx.is_home {
            self.dashboard(ui, cx);
            return;
        }
        // The assistant takes its column first; the file pane and the shell
        // then split what is left, instead of the shell being half covered.
        let (mut content, assistant_rect) =
            hs_ui::ai_assistant::split_for_assistant(ui, self.assistant.open);
        let outer = ui;
        let ui = &mut content;
        let s = cx.services;
        let theme = Theme::from_settings(&s.settings.read().appearance);
        // A tab brought to the front - clicked in the strip, or by any
        // other route - hands the keyboard to its shell, so typing works
        // without a click in it. Only on that frame, and never over a
        // dialog or form the user opened in this tab.
        let frame = ui.ctx().cumulative_frame_nr();
        if became_active(self.last_ui_frame, frame) && !self.has_open_prompt() {
            self.focus_term = 2;
            self.focus_soft = true;
            ui.ctx().request_repaint();
        }
        self.last_ui_frame = Some(frame);
        if self.waiting_for_vault && !s.secrets.is_locked() {
            self.waiting_for_vault = false;
            self.connect(s);
        }
        // Pull async results.
        {
            let mut sh = self.shared.lock();
            if let Some(st) = sh.status.take() {
                self.status = st;
            }
            // What the host turned out to be. Written back to the profile
            // so every later session - and the sidebar, before any
            // session - knows it without probing again.
            if let Some(found) = sh.detected_os.take() {
                self.os_id = found.os.id().to_string();
                if let Some(id) = self.state.conn_id.clone() {
                    let mut conns = s.connections.write();
                    if let Some(p) = conns.by_id(&id).cloned() {
                        let mut f = SshFields::from_table(&p.fields);
                        self.os_label = found.label.clone();
                        if f.os_id != found.os.id() || f.os_label != found.label {
                            f.os_id = found.os.id().to_string();
                            f.os_label = found.label.clone();
                            let mut p = p;
                            f.write_into(&mut p.fields);
                            let _ = conns.upsert(p);
                        }
                    }
                }
            }
            sh.hand_over(cx);
            if let Some((transport, reader)) = sh.shell.take() {
                let waker = s.runtime.waker();
                let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || waker.request_repaint());
                let scrollback = s.settings.read().terminal.scrollback;
                let profile = ShellProfile::new(
                    &format!("ssh:{}", self.state.conn_id.clone().unwrap_or_default()),
                    &self.conn_name,
                    "",
                    "ssh",
                    &[],
                );
                match Session::with_transport(
                    profile,
                    Box::new(transport),
                    reader,
                    120,
                    30,
                    scrollback,
                    wake,
                ) {
                    Ok(sess) => {
                        let jobs = s.jobs.clone();
                        let (tab, title) = (cx.tab_id, self.conn_name.clone());
                        sess.on_bell(Box::new(move || {
                            jobs.report(hs_core::jobs::Finished {
                                kind: hs_core::jobs::FinishedKind::Bell,
                                tool: "ssh".into(),
                                title: title.clone(),
                                tab: Some(tab),
                            });
                        }));
                        if let Some(id) = &self.state.conn_id {
                            broadcast::register(self.serial, id, sess.writer());
                        }
                        self.session = Some(sess);
                    }
                    Err(e) => self.status = Status::Failed(e),
                }
            }
            if !sh.remote.path.is_empty()
                && self.state.remote_path.as_deref() != Some(&sh.remote.path)
            {
                self.state.remote_path = Some(sh.remote.path.clone());
            }
        }
        // Saved forwards start once per connection (§8).
        if self.status == Status::Connected {
            if !self.was_connected {
                self.was_connected = true;
                self.start_saved_forwards(s);
            }
        } else {
            self.was_connected = false;
        }
        // Startup command once the shell is up.
        if !self.startup_sent
            && let Some(sess) = &self.session
            && let Some((_, _, f)) = self.fields(s)
        {
            self.startup_sent = true;
            if !f.startup_command.trim().is_empty() {
                sess.write(format!("{}\n", f.startup_command.trim()).as_bytes());
            }
        }
        // Shell events: titles drive the file pane.
        let mut cwd_from_shell: Option<String> = None;
        if let Some(sess) = &mut self.session {
            for ev in sess.drain_events() {
                match ev {
                    TermEvent::Title(t) => {
                        if let Some(p) = hs_ssh::cwd_from_title(&t) {
                            cwd_from_shell = Some(p);
                        }
                    }
                    TermEvent::ClipboardStore(text) => ui.ctx().copy_text(text),
                    TermEvent::Exit => {
                        if self.status == Status::Connected {
                            self.status = Status::Disconnected;
                        }
                    }
                    TermEvent::Bell => {}
                }
            }
        }
        if self.state.sync_cwd
            && let Some(p) = cwd_from_shell
        {
            self.navigate(s, p, true);
        }
        if let Some(target) = self.follow_cd.take() {
            self.navigate(s, target, true);
        }
        self.hostkey_dialog(ui, &theme, s);
        self.prompts(ui, &theme, cx);
        self.entry_menu(ui, cx);
        self.perms_dialog(ui, &theme, s);

        // Layout: a straight 50/50 split of the tool's width — file pane on the
        // left, shell on the right. Both panes are carved into fixed
        // sub-rectangles of exactly half the available width and clipped to
        // them, so neither pane's content can push the divider or feed back into
        // the split (an overfull file table clips instead of growing). The
        // split is recomputed from the available rect every frame, so it tracks
        // the workspace width.
        let term_theme = TermTheme::for_theme(&theme);
        let sftp_ready = self.shared.lock().sftp.is_some();
        let full = ui.available_rect_before_wrap();
        let gap = 7.0;
        let file_w = ((full.width() - gap) * 0.5).floor().max(240.0);
        let file_rect = egui::Rect::from_min_size(full.min, egui::vec2(file_w, full.height()));
        let sep_x = (full.min.x + file_w + gap * 0.5).round();
        let term_rect =
            egui::Rect::from_min_max(egui::pos2(full.min.x + file_w + gap, full.min.y), full.max);

        let mut file_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(file_rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        file_ui.set_clip_rect(file_rect.intersect(ui.clip_rect()));
        if sftp_ready {
            self.file_pane(&mut file_ui, &theme, cx);
        } else {
            file_ui.add_space(12.0);
            form::note(&mut file_ui, &theme, ph::INFO, &s.t("ssh-no-sftp-yet"));
        }

        ui.painter()
            .vline(sep_x, full.y_range(), egui::Stroke::new(1.0, theme.border));

        let mut term_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(term_rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        term_ui.set_clip_rect(term_rect.intersect(ui.clip_rect()));
        {
            let ui = &mut term_ui;
            if self.tunnels_open {
                self.tunnels_panel(ui, cx, &theme);
            }
            if self.monitor_open {
                self.monitor_strip(ui, s, &theme);
            }
            let broadcast = self.broadcast;
            let serial = self.serial;
            let conn_id = self.state.conn_id.clone().unwrap_or_default();
            match (&mut self.session, &self.status) {
                (Some(sess), _) => {
                    // A `cd` the user is about to send: read the prompt
                    // row *before* the key reaches the shell, because
                    // the shell clears it on Enter. Titles still drive
                    // the pane where the remote prompt sets one; this
                    // covers the prompts that never do.
                    let enter = self.term_focused
                        && ui.input(|i| i.key_pressed(egui::Key::Enter) && !i.modifiers.any());
                    if enter && self.state.sync_cwd {
                        let current = self.shared.lock().remote.path.clone();
                        if let Some(target) = hs_ssh::cd_target(&sess.cursor_line_text(), &current)
                        {
                            self.follow_cd = Some(target);
                        }
                    }
                    if self.focus_term > 0 {
                        // Not over a field elsewhere that has the
                        // keyboard (the strip's rename field).
                        if !(self.focus_soft
                            && hs_ui::form::focus_is_elsewhere(ui.ctx(), self.view.id))
                        {
                            ui.memory_mut(|m| m.request_focus(self.view.id));
                        }
                        self.focus_term -= 1;
                    }
                    let r = self.view.show(ui, sess, &term_theme);
                    self.term_focused = r.focused;
                    if broadcast && !r.input.is_empty() {
                        broadcast::send(serial, &conn_id, &r.input);
                    }
                }
                (None, Status::Connecting) => {
                    ui.add_space(24.0);
                    ui.vertical_centered(|ui| {
                        ui.spinner();
                        ui.label(
                            s.i18n
                                .t_args("ssh-connecting-to", &[("host", &self.conn_name)]),
                        );
                    });
                }
                (None, Status::Failed(e)) => {
                    let e = e.clone();
                    ui.add_space(24.0);
                    ui.vertical_centered(|ui| {
                        ui.colored_label(theme.error, e);
                        ui.add_space(8.0);
                        if form::primary_button(
                            ui,
                            &theme,
                            &format!("{} {}", ph::PLUGS_CONNECTED, s.t("ssh-connect")),
                        )
                        .clicked()
                        {
                            self.connect(s);
                        }
                    });
                }
                (None, _) => {
                    ui.add_space(24.0);
                    ui.vertical_centered(|ui| {
                        if self.state.conn_id.is_none() {
                            ui.label(egui::RichText::new(s.t("ssh-pick-host")).weak());
                        } else if form::primary_button(
                            ui,
                            &theme,
                            &format!("{} {}", ph::PLUGS_CONNECTED, s.t("ssh-connect")),
                        )
                        .clicked()
                        {
                            self.connect(s);
                        }
                    });
                }
            }
        }
        ui.allocate_rect(full, egui::Sense::hover());
        if self.assistant.open {
            let remote_path = self.shared.lock().remote.path.clone();
            let visible = self
                .session
                .as_ref()
                .map(|session| session.visible_text(80))
                .unwrap_or_default();
            let error = match &self.status {
                Status::Failed(e) => e.clone(),
                _ => "(none)".into(),
            };
            let ctx_text = format!(
                "Host: {}\nStatus: {:?}\nRemote directory: {}\nLast SSH error: {}\n\nRecent visible remote shell output:\n{}",
                self.conn_name, self.status, remote_path, error, visible
            );
            self.assistant.set_context("SSH session", ctx_text);
            if self.assistant.quick_actions.is_empty() {
                self.assistant.quick_actions =
                    hs_ui::ai_assistant::QuickAction::for_activity(s, "ssh");
            }
            let Some(panel) = assistant_rect else {
                // Too narrow to split three ways: the toggle stays on and
                // the column returns when there is room for it.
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
                    self.assistant.can_insert = self.session.is_some();
                    self.assistant.can_run = self.session.is_some();
                    let out = self.assistant.ui(ui, s, &theme, "SSH");
                    if let Some(block) = out.use_block
                        && let Some(session) = &self.session
                    {
                        // Typed into the remote shell; Insert and Run adds
                        // the Return (ADR-019).
                        session.write(block.trim_end().as_bytes());
                        if out.run {
                            session.write(b"\r");
                        }
                    }
                });
        }
        if self.status == Status::Connecting || self.shared.lock().remote.loading {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(200));
        }
    }

    fn speakable(&self) -> Vec<hs_core::tool::Speakable> {
        let mut out = Vec::new();
        if let Some(session) = &self.session {
            let screen = session.visible_text(200);
            if !screen.trim().is_empty() {
                out.push(hs_core::tool::Speakable::new("SSH screen", screen));
            }
        }
        if let Some(a) = self.assistant.last_answer() {
            out.push(hs_core::tool::Speakable::new("Assistant's last answer", a));
        }
        out
    }

    fn printable(&self) -> Option<hs_core::tool::Printable> {
        let session = self.session.as_ref()?;
        let screen = session.visible_text(10_000);
        Some(hs_core::tool::Printable {
            title: self.title().to_string(),
            subtitle: "SSH".into(),
            html: hs_core::html::pre(&screen),
        })
    }

    fn commands(&self) -> Vec<CommandDescriptor> {
        let c = |id: &str, title: &str| CommandDescriptor {
            id: id.into(),
            title: title.into(),
            shortcut_action: None,
        };
        vec![
            c("ssh.broadcast", "SSH: Toggle Broadcast Input"),
            c("ssh.monitor", "SSH: Toggle Server Monitor"),
            c("ssh.tunnels", "SSH: Toggle Tunnels Pane"),
            c("ssh.ai", "AI: Toggle Assistant"),
            c("ssh.connect", "SSH: Connect"),
            c("ssh.disconnect", "SSH: Disconnect"),
            c("ssh.refresh", "SSH: Refresh Files"),
            c("ssh.sync", "SSH: Toggle Folder Sync With Shell"),
            c("ssh.tunnel.new", "SSH: New Tunnel"),
            c("ssh.clipboard.copy", "SSH: Copy to Clipboard"),
            c("ssh.clipboard.paste", "SSH: Paste From Clipboard"),
            c("ssh.allow_writes", "SSH: Allow Writes"),
            CommandDescriptor {
                shortcut_action: Some("ssh.many".into()),
                ..c("ssh.many", "SSH: Run on Many Hosts")
            },
        ]
    }

    fn run_command(&mut self, id: &str, cx: &mut ToolContext) -> bool {
        self.follow_environment(cx.services);
        match id {
            "ssh.allow_writes" => self.ask_allow_writes(cx.services),
            "ssh.many" => self.many.open = !self.many.open,
            "ssh.broadcast" => self.broadcast = !self.broadcast,
            "ssh.monitor" => self.monitor_open = !self.monitor_open,
            "ssh.tunnels" => self.tunnels_open = !self.tunnels_open,
            "ssh.ai" => self.assistant.toggle("SSH"),
            "ssh.connect" => self.connect(cx.services),
            "ssh.disconnect" => self.disconnect(),
            "ssh.refresh" => self.refresh(cx.services),
            "ssh.sync" => self.state.sync_cwd = !self.state.sync_cwd,
            "ssh.tunnel.new" => self.new_tunnel_form(cx.services),
            "ssh.clipboard.copy" => self.copy_selected(cx.services),
            "ssh.clipboard.paste" => self.paste_from_clipboard(cx.services),
            _ => return false,
        }
        true
    }

    fn save_state(&self) -> serde_json::Value {
        serde_json::to_value(&self.state).unwrap_or_default()
    }

    /// Three shells on one host is ordinary SSH practice — a build in one,
    /// a tail in another, a prompt in the third — so this is the one
    /// connection-bound tool that may be duplicated, up to that many.
    /// Owner's requirement, 2026-10-17.
    fn tabs_per_connection(&self) -> usize {
        3
    }

    /// The host, what it turned out to be running, and the session.
    fn header(&self) -> Option<hs_core::tool::ToolHeader> {
        if self.conn_name.is_empty() {
            return None;
        }
        // The probe reports one string ("Ubuntu 24.04.1 LTS"); the name
        // is everything before the first number, the version the rest,
        // so the band can show them as two facts without the profile
        // having to store them twice.
        let (os_name, os_version) = split_os_label(&self.os_label);
        Some(
            hs_ui::icons::os_conn_icon(&self.os_id)
                .header(self.conn_name.clone())
                .fact("OS Name", os_name)
                .fact("OS Version", os_version)
                .fact("Session", self.session_label.clone()),
        )
    }

    fn current_connection(&self) -> Option<&str> {
        self.state.conn_id.as_deref()
    }

    fn current_uri(&self) -> Option<String> {
        self.state.conn_id.as_ref().map(|id| format!("ssh://{id}"))
    }

    fn drop_hint(&self, item: &DragItem, services: &Services) -> Option<String> {
        if !matches!(item, DragItem::Files(_)) {
            return None;
        }
        self.drop_place().map(|(_, place)| {
            services
                .i18n
                .t_args("drop-upload-hint", &[("place", &place)])
        })
    }

    fn take_drop(&mut self, item: DragItem, cx: &mut ToolContext) {
        let DragItem::Files(paths) = item else {
            return;
        };
        if let Some((dir, place)) = self.drop_place()
            && !self.refuse_write(cx.services, "upload", &dir)
        {
            self.drop_ask.ask(dir, place, paths);
        }
    }

    fn drag_open(&mut self, id: &str, cx: &mut ToolContext) {
        self.open_in_editor(cx, id.to_string());
    }

    fn background(&mut self, cx: &mut ToolContext) {
        self.shared.lock().hand_over(cx);
    }

    fn open(&mut self, item: OpenRequest, cx: &mut ToolContext) -> bool {
        match item {
            OpenRequest::Connection { id } => {
                if self.state.conn_id.as_deref() == Some(&id) {
                    if !matches!(self.status, Status::Connected | Status::Connecting) {
                        self.connect(cx.services);
                    }
                    self.focus_term = 2;
                    self.focus_soft = false;
                } else if self.state.conn_id.is_none() {
                    self.state.conn_id = Some(id);
                    self.connect(cx.services);
                    self.focus_term = 2;
                    self.focus_soft = false;
                } else {
                    cx.open("ssh", Some(OpenRequest::Connection { id }));
                }
                true
            }
            OpenRequest::Terminal {
                host: Some(host),
                cwd,
                ..
            } if self.state.conn_id.as_deref() == Some(&host) => {
                // "open terminal here" on a remote host: same tab if it is ours.
                if let (Some(d), Some(sess)) = (cwd, &self.session) {
                    sess.write(format!(" cd {}\n", hs_ssh::shell_quote(&d)).as_bytes());
                }
                true
            }
            _ => false,
        }
    }

    fn on_event(&mut self, ev: &Event, cx: &mut ToolContext) {
        match ev {
            // A renamed profile renames its tab. The name is the only
            // thing taken: a rename must not disturb a live session.
            Event::ConnectionsChanged => {
                if let Some(id) = self.state.conn_id.clone()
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
            Event::FileSaved { uri } => {
                let local = PathBuf::from(uri.strip_prefix("file://").unwrap_or(uri));
                let remote = self.shared.lock().edits.get(&local).cloned();
                if let Some(remote) = remote {
                    self.upload_saved(cx.services, local, remote);
                }
            }
            Event::SettingsChanged => {
                let st = cx.services.settings.read();
                self.view.font_size = st.terminal.font_size;
                self.view.copy_on_select = st.terminal.copy_on_select;
                self.view.right_click_copy_paste = st.terminal.right_click_copy_paste;
            }
            _ => {}
        }
    }

    fn on_close(&mut self) -> hs_core::tool::CloseDecision {
        self.disconnect();
        hs_core::tool::CloseDecision::Close
    }
}

// ---- async helpers ----------------------------------------------------------

async fn list_dir(
    shared: Arc<Mutex<Shared>>,
    sftp: Arc<SftpSession>,
    path: String,
    wake: Arc<dyn Fn() + Send + Sync>,
) {
    let generation = {
        let mut sh = shared.lock();
        sh.remote.loading = true;
        sh.remote.error = None;
        sh.remote.generation += 1;
        sh.remote.generation
    };
    wake();
    let result = async {
        let canonical = sftp.canonicalize(&path).await.map_err(|e| e.to_string())?;
        let rd = sftp.read_dir(&canonical).await.map_err(|e| e.to_string())?;
        let mut entries: Vec<Entry> = rd
            .map(|d| {
                let md = d.metadata();
                let name = d.file_name();
                Entry {
                    is_dir: md.is_dir(),
                    is_link: md.is_symlink(),
                    size: md.size.unwrap_or(0),
                    mtime: md.mtime.map(|t| t as i64),
                    perms: md
                        .permissions
                        .map(|p| format_perms(p & 0o7777, md.is_dir()))
                        .unwrap_or_default(),
                    mode: md.permissions.unwrap_or(0),
                    owner: md
                        .user
                        .clone()
                        .or_else(|| md.uid.map(|u| u.to_string()))
                        .unwrap_or_default(),
                    group: md
                        .group
                        .clone()
                        .or_else(|| md.gid.map(|g| g.to_string()))
                        .unwrap_or_default(),
                    name,
                }
            })
            .filter(|e| e.name != "." && e.name != "..")
            .collect();
        entries.sort_by(|a, b| {
            b.is_dir
                .cmp(&a.is_dir)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        Ok::<_, String>((canonical, entries))
    }
    .await;
    let mut sh = shared.lock();
    if sh.remote.generation != generation {
        return;
    }
    sh.remote.loading = false;
    match result {
        Ok((canonical, entries)) => {
            sh.remote.path = canonical;
            sh.remote.entries = Arc::new(entries);
        }
        Err(e) => sh.remote.error = Some(e),
    }
    drop(sh);
    wake();
}

async fn remove_dir_recursive(sftp: &SftpSession, path: &str) -> Result<(), String> {
    let rd = sftp.read_dir(path).await.map_err(|e| e.to_string())?;
    for d in rd {
        let name = d.file_name();
        if name == "." || name == ".." {
            continue;
        }
        let child = format!("{}/{}", path.trim_end_matches('/'), name);
        if d.metadata().is_dir() {
            Box::pin(remove_dir_recursive(sftp, &child)).await?;
        } else {
            sftp.remove_file(&child).await.map_err(|e| e.to_string())?;
        }
    }
    sftp.remove_dir(path).await.map_err(|e| e.to_string())
}

/// The permissions dialog's working copy. `mode` is the nine bits being
/// edited; `typed` is what is in the number field, which may not be a
/// number yet while it is being typed.
#[derive(Debug, Clone)]
struct PermsEdit {
    path: String,
    name: String,
    is_dir: bool,
    mode: u32,
    typed: String,
    owner: String,
    group: String,
    /// What they were when the dialog opened, so only real changes are sent.
    was: (u32, String, String),
}

/// Upload a file or a whole folder, keeping the folder's shape. Returns how
/// many files were written.
async fn upload_tree(
    sftp: &SftpSession,
    local: &std::path::Path,
    remote_dir: &str,
    h: &hs_core::jobs::JobHandle,
) -> Result<u64, String> {
    let name = local
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .ok_or_else(|| format!("{} has no name", local.display()))?;
    let target = join_remote(remote_dir, &name);
    if local.is_file() {
        upload_file(sftp, local, &target, h).await?;
        return Ok(1);
    }
    if !local.is_dir() {
        return Err(format!(
            "{} is neither a file nor a folder",
            local.display()
        ));
    }
    // An existing folder is fine; anything else is the error it says.
    if let Err(e) = sftp.create_dir(&target).await {
        let text = e.to_string();
        if !text.contains("exist") {
            return Err(text);
        }
    }
    let mut count = 0u64;
    let mut entries = tokio::fs::read_dir(local)
        .await
        .map_err(|e| e.to_string())?;
    while let Some(entry) = entries.next_entry().await.map_err(|e| e.to_string())? {
        if h.is_cancelled() {
            return Err("cancelled".into());
        }
        count += Box::pin(upload_tree(sftp, &entry.path(), &target, h)).await?;
    }
    Ok(count)
}

/// Download a file or a whole folder into `local_dir`. Returns how many files
/// were written.
async fn download_tree(
    sftp: &SftpSession,
    remote: &str,
    local_dir: &std::path::Path,
    refused: &str,
    h: &hs_core::jobs::JobHandle,
) -> Result<u64, String> {
    let name = remote.rsplit('/').next().unwrap_or(remote);
    // The host names these files, and nobody has seen the inner names.
    let target = hs_core::storage::local_under(local_dir, name)
        .map_err(|bad| refused.replace("{name}", &bad))?;
    let is_dir = sftp
        .metadata(remote)
        .await
        .map(|m| m.is_dir())
        .unwrap_or(false);
    if !is_dir {
        download_file(sftp, remote, &target, h).await?;
        return Ok(1);
    }
    tokio::fs::create_dir_all(&target)
        .await
        .map_err(|e| e.to_string())?;
    let entries = sftp.read_dir(remote).await.map_err(|e| e.to_string())?;
    let mut count = 0u64;
    for entry in entries {
        if h.is_cancelled() {
            return Err("cancelled".into());
        }
        let child = join_remote(remote, &entry.file_name());
        count += Box::pin(download_tree(sftp, &child, &target, refused, h)).await?;
    }
    Ok(count)
}

/// Why a file of the host is not saved, with `{name}` for its name.
fn refused_name(s: &Services) -> String {
    s.i18n.t_args("remote-name-refused", &[("name", "{name}")])
}

/// Join a remote folder and a name, without doubling the separator.
fn join_remote(dir: &str, name: &str) -> String {
    if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

async fn upload_file(
    sftp: &SftpSession,
    local: &std::path::Path,
    remote: &str,
    h: &hs_core::jobs::JobHandle,
) -> Result<(), String> {
    use tokio::io::AsyncWriteExt;
    let bytes = tokio::fs::read(local).await.map_err(|e| e.to_string())?;
    let total = bytes.len() as u64;
    let mut file = sftp.create(remote).await.map_err(|e| e.to_string())?;
    let mut done = 0u64;
    for chunk in bytes.chunks(256 * 1024) {
        if h.is_cancelled() {
            return Err("cancelled".into());
        }
        file.write_all(chunk).await.map_err(|e| e.to_string())?;
        done += chunk.len() as u64;
        h.set_progress(hs_core::jobs::Progress::Bytes {
            done,
            total: Some(total),
        });
    }
    file.shutdown().await.map_err(|e| e.to_string())?;
    Ok(())
}

/// The largest remote file that opens for editing: it is held in memory
/// on its way to the editor (BUG-0234).
pub const EDIT_MAX: u64 = 50 * 1024 * 1024;

async fn download_bytes(
    sftp: &SftpSession,
    remote: &str,
    too_large: &str,
    h: &hs_core::jobs::JobHandle,
) -> Result<Vec<u8>, String> {
    let total = sftp.metadata(remote).await.ok().and_then(|m| m.size);
    let mut file = sftp.open(remote).await.map_err(|e| e.to_string())?;
    read_capped(&mut file, total, EDIT_MAX, too_large, h).await
}

/// Read all `from` sends, refusing with `too_large` past `max` bytes: by
/// the size the host gives, before anything is read, and by what arrives,
/// since that size is only the host's word (BUG-0209, BUG-0234).
async fn read_capped(
    from: &mut (impl tokio::io::AsyncRead + Unpin),
    total: Option<u64>,
    max: u64,
    too_large: &str,
    h: &hs_core::jobs::JobHandle,
) -> Result<Vec<u8>, String> {
    use tokio::io::AsyncReadExt;
    if total.is_some_and(|t| t > max) {
        return Err(too_large.to_owned());
    }
    let mut out = Vec::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        if h.is_cancelled() {
            return Err("cancelled".into());
        }
        let n = from.read(&mut buf).await.map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        if out.len() as u64 + n as u64 > max {
            return Err(too_large.to_owned());
        }
        out.extend_from_slice(&buf[..n]);
        h.set_progress(hs_core::jobs::Progress::Bytes {
            done: out.len() as u64,
            total,
        });
    }
    Ok(out)
}

async fn download_file(
    sftp: &SftpSession,
    remote: &str,
    local: &std::path::Path,
    h: &hs_core::jobs::JobHandle,
) -> Result<(), String> {
    let total = sftp.metadata(remote).await.ok().and_then(|m| m.size);
    let mut file = sftp.open(remote).await.map_err(|e| e.to_string())?;
    if let Some(p) = local.parent() {
        tokio::fs::create_dir_all(p)
            .await
            .map_err(|e| e.to_string())?;
    }
    // Written as it arrives, beside the name it gets once it is whole: a
    // download that stops leaves what was there before (BUG-0209).
    let mut part = local.as_os_str().to_owned();
    part.push(format!(".{}.part", hs_core::new_id()));
    let part = PathBuf::from(part);
    let r = match receive(&mut file, &part, total, h).await {
        Ok(()) => tokio::fs::rename(&part, local)
            .await
            .map_err(|e| e.to_string()),
        Err(e) => Err(e),
    };
    if r.is_err() {
        let _ = tokio::fs::remove_file(&part).await;
    }
    r
}

/// Write what `from` sends into the new file `to`, holding one chunk of it.
async fn receive(
    from: &mut (impl tokio::io::AsyncRead + Unpin),
    to: &std::path::Path,
    total: Option<u64>,
    h: &hs_core::jobs::JobHandle,
) -> Result<(), String> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut out = tokio::fs::File::create(to)
        .await
        .map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; 256 * 1024];
    let mut done = 0u64;
    loop {
        if h.is_cancelled() {
            return Err("cancelled".into());
        }
        let n = from.read(&mut buf).await.map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n]).await.map_err(|e| e.to_string())?;
        done += n as u64;
        h.set_progress(hs_core::jobs::Progress::Bytes { done, total });
    }
    out.flush().await.map_err(|e| e.to_string())
}

fn format_perms(mode: u32, is_dir: bool) -> String {
    let mut s = String::with_capacity(10);
    s.push(if is_dir { 'd' } else { '-' });
    for shift in [6u32, 3, 0] {
        let bits = (mode >> shift) & 0o7;
        s.push(if bits & 4 != 0 { 'r' } else { '-' });
        s.push(if bits & 2 != 0 { 'w' } else { '-' });
        s.push(if bits & 1 != 0 { 'x' } else { '-' });
    }
    s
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

/// Split what the OS probe reported into a name and a version.
///
/// The probe gives one line - "Ubuntu 24.04.1 LTS", "Debian GNU/Linux
/// 12 (bookworm)", "macOS 15.1" - and the band shows two facts. The
/// version starts at the first word that begins with a digit; a label
/// with no number at all is all name and no version, which is the
/// honest reading of "Alpine Linux".
fn split_os_label(label: &str) -> (String, String) {
    let label = label.trim();
    match label
        .split_whitespace()
        .position(|w| w.chars().next().is_some_and(|c| c.is_ascii_digit()))
    {
        Some(i) => {
            let words: Vec<&str> = label.split_whitespace().collect();
            (words[..i].join(" "), words[i..].join(" "))
        }
        None => (label.to_string(), String::new()),
    }
}

/// `~/x` → the user's home on this machine (for key paths).
impl Drop for SshTool {
    fn drop(&mut self) {
        broadcast::unregister(self.serial);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// BUG-0204: a connection marked read-only is asked about before the
    /// environment is, in the one place that refuses writes, and has no
    /// Allow Writes to ask for.
    #[test]
    fn a_read_only_connection_refuses_writes_and_offers_no_unlock() {
        let code = include_str!("lib.rs").replace("\r\n", "\n");
        let body = |name: &str| {
            code.split(name)
                .nth(1)
                .and_then(|rest| rest.split("\n    }\n").next())
                .unwrap_or_default()
                .to_string()
        };
        let own = "self.read_only(services)";
        let guard = body(concat!("fn ", "say_locked("));
        let (profile, env) = (guard.find(own), guard.find("self.write_lock(services)"));
        assert!(profile.is_some() && profile < env, "{guard}");
        assert!(body(concat!("fn ", "ask_allow_writes(")).contains(own));
    }

    /// BUG-0209: what a host says of a size is only shown; the file is
    /// what arrived, written as it came.
    #[test]
    fn a_download_is_read_to_its_real_end() {
        let rt =
            hs_core::runtime::AppRuntime::new(std::sync::Arc::new(hs_core::runtime::NoopWaker))
                .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let to = dir.path().join("a.bin");
        let sent: Vec<u8> = (0..700_000u32).map(|i| i as u8).collect();
        let (tx, rx) = std::sync::mpsc::channel();
        let (from, path) = (sent.clone(), to.clone());
        // Kept to the end: the runtime goes with the last of it.
        let jobs = hs_core::jobs::Jobs::new(rt);
        jobs.spawn("t", "ssh", move |h| async move {
            let claimed = Some(100_000_000_000_000);
            let r = receive(&mut from.as_slice(), &path, claimed, &h).await;
            let _ = tx.send(r.clone());
            r
        });
        rx.recv_timeout(std::time::Duration::from_secs(30))
            .unwrap()
            .unwrap();
        assert!(std::fs::read(&to).unwrap() == sent);
    }

    /// BUG-0234: a file opened for editing is held in memory, so one past
    /// the limit is refused: by the size the host gives before a byte is
    /// read, and by what arrives when the host gave a small size or none.
    #[test]
    fn a_file_over_the_limit_is_not_read_for_editing() {
        let rt =
            hs_core::runtime::AppRuntime::new(std::sync::Arc::new(hs_core::runtime::NoopWaker))
                .unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        // Kept to the end: the runtime goes with the last of it.
        let jobs = hs_core::jobs::Jobs::new(rt);
        jobs.spawn("t", "ssh", move |h| async move {
            let sent = vec![7u8; 700_000];
            let small = read_capped(&mut &sent[..90_000], Some(90_000), 100_000, "big", &h).await;
            let claimed = read_capped(&mut &sent[..10], Some(1 << 40), 100_000, "big", &h).await;
            let lied = read_capped(&mut sent.as_slice(), Some(10), 100_000, "big", &h).await;
            let unsaid = read_capped(&mut sent.as_slice(), None, 100_000, "big", &h).await;
            let _ = tx.send((small, claimed, lied, unsaid));
            Ok(())
        });
        let (small, claimed, lied, unsaid) =
            rx.recv_timeout(std::time::Duration::from_secs(30)).unwrap();
        assert_eq!(small.unwrap().len(), 90_000, "a file under the limit opens");
        assert_eq!(claimed.unwrap_err(), "big", "refused by the size given");
        assert_eq!(lied.unwrap_err(), "big", "refused by what arrives");
        assert_eq!(unsaid.unwrap_err(), "big", "and with no size given");
    }

    /// CR-0111: the toolbar's unlock and the palette's command ask
    /// first. The one place that unlocks is the question's answer, for
    /// the environment the question named.
    #[test]
    fn the_unlock_asks_before_it_allows_writes() {
        let code = include_str!("lib.rs");
        let code = code.split("#[cfg(test)]").next().unwrap_or(code);
        let unlock = "writes_unlocked_for = Some(";
        assert_eq!(code.matches(unlock).count(), 1, "one place unlocks");
        let answer = code
            .split("fn allow_writes_confirmed(")
            .nth(1)
            .and_then(|rest| rest.split("\n    }\n").next())
            .unwrap_or_default();
        assert!(answer.contains(unlock), "and it is the answer");
        assert!(
            code.contains("\"ssh.allow_writes\" => self.ask_allow_writes("),
            "the palette's command asks"
        );
    }

    /// CR-0105: every SFTP job that writes goes through
    /// `with_sftp_write`, which refuses on a protected host until Allow
    /// Writes. The plain job is for reads: a call to it whose title is
    /// not a download or a copy is a write that slipped past the guard.
    #[test]
    fn only_reads_use_the_unguarded_sftp_job() {
        let src = include_str!("lib.rs");
        let call = concat!("self.with_", "sftp(");
        let mut reads = 0;
        for (i, _) in src.match_indices(call) {
            let head: String = src[i..].chars().take(120).collect();
            assert!(
                head.contains("format!(\"Download ") || head.contains("format!(\"Copy "),
                "an SFTP job that is not a read uses the unguarded call: {head}"
            );
            reads += 1;
        }
        assert!(reads >= 4, "the reads were not found: {reads}");
    }

    /// The path field leaves room for every icon button drawn after it on
    /// the SFTP toolbar; a button added there without counting it ran the
    /// last ones - Show Hidden Files among them - off the pane (BUG-0147).
    #[test]
    fn the_path_field_leaves_room_for_every_button_after_it() {
        let src = include_str!("lib.rs");
        let start = src
            .find(concat!("form::line_edit(&mut ", "self.path_edit)"))
            .expect("the path field");
        let end = start
            + src[start..]
                .find(concat!("if let Some(e) = ", "error {"))
                .expect("the end of the toolbar");
        let drawn = src[start..end]
            .matches(concat!("form::icon_", "button(ui"))
            .count();
        assert_eq!(drawn, PATH_ROW_BUTTONS, "buttons after the path field");
    }

    /// The shell takes focus on the frame its tab comes to the front,
    /// not on every frame while it stays there.
    #[test]
    fn focus_is_taken_only_when_the_tab_comes_to_the_front() {
        assert!(became_active(None, 0));
        assert!(!became_active(Some(10), 10), "second pass of one frame");
        assert!(!became_active(Some(10), 11), "still in front");
        assert!(became_active(Some(10), 12), "another tab was in front");
    }

    /// The probe reports one string; the band shows a name and a
    /// version, and a label with no number is all name.
    #[test]
    fn an_os_label_splits_into_a_name_and_a_version() {
        for (label, name, version) in [
            ("Ubuntu 24.04.1 LTS", "Ubuntu", "24.04.1 LTS"),
            (
                "Debian GNU/Linux 12 (bookworm)",
                "Debian GNU/Linux",
                "12 (bookworm)",
            ),
            ("macOS 15.1", "macOS", "15.1"),
            (
                "Red Hat Enterprise Linux 9.4",
                "Red Hat Enterprise Linux",
                "9.4",
            ),
            ("Alpine Linux", "Alpine Linux", ""),
            ("", "", ""),
        ] {
            assert_eq!(
                split_os_label(label),
                (name.to_string(), version.to_string())
            );
        }
    }

    #[test]
    fn tunnel_form_validation() {
        let mut f = TunnelForm {
            ssh_id: "x".into(),
            name: " Postgres ".into(),
            remote_host: " db ".into(),
            remote_port: "5432".into(),
            ..Default::default()
        };
        let spec = parse_tunnel_form(&f).unwrap();
        assert_eq!(
            (spec.remote_host.as_str(), spec.remote_port, spec.local_port),
            ("db", 5432, 0)
        );
        // The name travels on the spec, trimmed, and leads the list's
        // title; a forward without one is known by its ports (FEAT-0098).
        assert_eq!(spec.name, "Postgres");
        assert_eq!(
            tunnel_title(&spec.name, "15432", &spec.remote_host, spec.remote_port),
            format!("Postgres · :15432 {} db:5432", ph::ARROW_RIGHT)
        );
        assert_eq!(
            tunnel_title("", "15432", "db", 5432),
            format!(":15432 {} db:5432", ph::ARROW_RIGHT)
        );
        f.local_port = "15432".into();
        assert_eq!(parse_tunnel_form(&f).unwrap().local_port, 15432);
        f.remote_port = "0".into();
        assert_eq!(parse_tunnel_form(&f), Err("ssh-tunnel-bad-port"));
        f.remote_port = "70000".into();
        assert_eq!(parse_tunnel_form(&f), Err("ssh-tunnel-bad-port"));
        f.remote_port = "22".into();
        f.ssh_id.clear();
        assert_eq!(parse_tunnel_form(&f), Err("ssh-tunnel-need-host"));
    }

    #[test]
    fn paths_perms_and_sizes() {
        assert_eq!(SshTool::parent("/var/www/html"), "/var/www");
        assert_eq!(SshTool::parent("/var"), "/");
        assert_eq!(SshTool::parent("/"), "/");
        assert_eq!(SshTool::join("/var/www", "a"), "/var/www/a");
        assert_eq!(SshTool::join("/", "a"), "/a");
        assert_eq!(format_perms(0o755, true), "drwxr-xr-x");
        assert_eq!(format_perms(0o644, false), "-rw-r--r--");
        assert_eq!(human_size(2048), "2.0 KB");
    }

    #[test]
    fn a_remote_path_joins_without_doubling_the_separator() {
        assert_eq!(join_remote("/home/dev", "notes"), "/home/dev/notes");
        assert_eq!(join_remote("/", "notes"), "/notes");
        assert_eq!(join_remote("/home/dev/", "notes"), "/home/dev/notes");
    }
}
