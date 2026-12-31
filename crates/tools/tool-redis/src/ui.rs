//! The tab: sidebar key tree, and Keys / Console / Info in the main area
//! (docs/tools/redis.md §3). Everything the UI needs arrives through
//! [`crate::runner::Shared`]; nothing here talks to the server directly.

use std::sync::Arc;
use std::sync::atomic::Ordering;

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

use crate::client::{ConnectConfig, KeyType, PAGE, STRING_PREVIEW, ValuePage};
use crate::console::{self, Class};
use crate::keytree;
use crate::profile::{ProfileError, RedisFields};
use crate::runner::{self, BulkAction, Cmd, ScanFlag, Shared, Status, Write};
use crate::value;

pub static DESCRIPTOR: ToolDescriptor = ToolDescriptor {
    id: "redis",
    title_key: "tool-redis",
    icon: ph::LIGHTNING,
    category: ToolCategory::Data,
    accepts: &[Accept::Connection],
};

pub struct RedisFactory;

impl ToolFactory for RedisFactory {
    fn descriptor(&self) -> &ToolDescriptor {
        &DESCRIPTOR
    }
    fn create(&self, services: &Services, restore: Option<serde_json::Value>) -> Box<dyn Tool> {
        let state: State = restore
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        let mut tool = RedisTool::new(state);
        // A restored tab opens its connection itself; nothing calls `open`
        // for it, and without this it would sit on "Connecting…" for ever.
        if tool.state.conn_id.is_some() {
            tool.connect(services);
        }
        Box::new(tool)
    }
}

/// What the workspace restores. Never a secret: the connection id is enough.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub conn_id: Option<String>,
    pub pattern: String,
    pub tab: Tab,
    pub open_key: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tab {
    #[default]
    Keys,
    Console,
    Info,
    PubSub,
    Streams,
    Tools,
}

/// A dialog waiting for an answer.
pub(crate) enum Popup {
    /// Delete the keys listed, named by what the user picked.
    Delete {
        keys: Vec<String>,
        prefix: Option<String>,
        typed: String,
    },
    Rename {
        key: String,
        to: String,
    },
    Ttl {
        key: String,
        text: String,
    },
    NewKey {
        key: String,
        kind: KeyType,
        value: String,
    },
    /// A console command that needs a yes.
    Command {
        line: String,
        args: Vec<String>,
        typed: String,
    },
    AddMember {
        key: String,
        kind: KeyType,
        field: String,
        value: String,
        score: String,
    },
    /// A bulk operation over the keys its preview listed.
    Bulk {
        action: BulkAction,
        keys: Vec<String>,
        pattern: String,
        arg: String,
        typed: String,
    },
    /// `CLIENT KILL` of one connection.
    Kill {
        id: String,
    },
}

pub struct RedisTool {
    pub(crate) state: State,
    pub(crate) shared: Arc<Mutex<Shared>>,
    cmd: Option<mpsc::Sender<Cmd>>,
    scan_flag: Option<ScanFlag>,
    conn_name: String,
    /// `user@host:port`, or `host:port` when the server needs no user.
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
    pub(crate) env_name: String,
    fields: RedisFields,
    /// Expanded group paths in the key tree.
    open_groups: std::collections::HashSet<String>,
    /// The tree's rows, and the tree they were made from; `None` after a
    /// group was opened or closed (BUG-0216).
    tree_rows: Option<(u64, Arc<Vec<keytree::Row>>)>,
    /// The string editor's buffer, and whether it differs from the server.
    editor: String,
    editing: bool,
    pub(crate) popup: Option<Popup>,
    console_input: String,
    console_history: Vec<String>,
    history_at: Option<usize>,
    table: TableState,
    /// Rows of the value table, rebuilt when the page changes.
    rows: Vec<Vec<String>>,
    /// (key, when the TTL was read, what it was): the header counts down
    /// between reads rather than standing still.
    ttl_read: Option<(String, std::time::Instant, i64)>,
    /// The open key read again on a beat (FEAT-0237).
    watch: crate::watch::Watch,
    /// Review-only assistant (ADR-019): it reads the open key and the
    /// console, and its commands can be inserted but never run by it.
    assistant: hs_ui::ai_assistant::AssistantPanel,
    /// What the Tools, Pub/Sub and Streams tabs remember.
    pub(crate) depth: crate::depth::DepthState,
    /// The Keys tab's key column is shown (the toolbar's first item).
    show_keys: bool,
}

impl Drop for RedisTool {
    fn drop(&mut self) {
        self.let_go();
    }
}

impl RedisTool {
    fn new(state: State) -> RedisTool {
        RedisTool {
            state,
            shared: Arc::new(Mutex::new(Shared::default())),
            cmd: None,
            scan_flag: None,
            conn_name: String::new(),
            session_label: String::new(),
            session_user: String::new(),
            conn_error: None,
            waiting_for_vault: false,
            read_only_profile: false,
            protected: false,
            writes_unlocked: false,
            allow_ask: Default::default(),
            env_id: None,
            env_name: String::new(),
            fields: RedisFields::default(),
            open_groups: Default::default(),
            tree_rows: None,
            editor: String::new(),
            editing: false,
            popup: None,
            console_input: String::new(),
            console_history: Vec::new(),
            history_at: None,
            table: TableState::default(),
            rows: Vec::new(),
            ttl_read: None,
            watch: Default::default(),
            assistant: hs_ui::ai_assistant::AssistantPanel::default(),
            depth: Default::default(),
            show_keys: true,
        }
    }

    /// Writes are refused on a read-only profile, and on a protected
    /// environment until the tab unlocks them.
    pub(crate) fn read_only(&self) -> bool {
        self.read_only_profile || (self.protected && !self.writes_unlocked)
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
            "redis-allow-writes",
            &s.t("redis-allow-writes-title"),
            &s.i18n.t_args("redis-allow-writes-body", &[("env", &env)]),
            &format!("{} {}", ph::LOCK_OPEN, s.t("redis-allow-writes")),
            &s.t("cancel"),
            true,
        ) {
            hs_ui::dialog::DialogResult::Ok => {
                self.allow_writes_confirmed();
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
    /// for the environment it named. The typed confirmation
    /// reads `env_name` too, so it asks for the name on screen.
    fn follow(&mut self, env_name: String, protected: bool) {
        self.env_name = env_name;
        self.protected = protected;
        self.writes_unlocked = false;
        // A question that named the environment the tab has left is
        // dropped (CR-0111).
        let lock = self.unlock_env();
        self.allow_ask.follow(lock.as_deref());
    }

    /// Before anything is offered or sent: follow the connection's
    /// environment as it is on this frame (BUG-0108). The client keeps
    /// no flag of its own to refuse on; the tab's is the guard.
    fn follow_environment(&mut self, s: &Services) {
        if self.state.conn_id.is_none() {
            return;
        }
        if let Some((name, protected)) = s.env_change(
            self.state.conn_id.as_deref(),
            &self.env_name,
            self.protected,
        ) {
            self.follow(name, protected);
        }
        self.shared.lock().read_only = self.read_only();
    }

    /// End what runs for this tab: its session, a scan, the big-key finder
    /// and a subscription. Each holds `shared`, so none ends by itself
    /// (BUG-0215).
    fn let_go(&mut self) {
        self.cmd = None;
        if let Some(f) = self.scan_flag.take() {
            f.store(false, Ordering::Relaxed);
        }
        let mut sh = self.shared.lock();
        sh.closed = true;
        sh.pubsub_stop = None;
    }

    /// The tree's rows, made again only when the tree or its open groups
    /// have changed.
    fn tree_rows(&mut self) -> Arc<Vec<keytree::Row>> {
        let sh = self.shared.lock();
        let version = sh.tree.version();
        if let Some((at, rows)) = &self.tree_rows
            && *at == version
        {
            return rows.clone();
        }
        let rows = Arc::new(sh.tree.rows(&|p| self.open_groups.contains(p)));
        self.tree_rows = Some((version, rows.clone()));
        rows
    }

    fn connect(&mut self, s: &Services) {
        self.let_go();
        self.shared = Arc::new(Mutex::new(Shared::default()));
        self.conn_error = None;
        self.waiting_for_vault = false;
        self.popup = None;
        self.allow_ask.cancel();
        self.open_groups.clear();
        self.tree_rows = None;
        let Some(id) = self.state.conn_id.clone() else {
            return;
        };
        let (fields, read_only, env_id, name) = {
            let conns = s.connections.read();
            let Some(c) = conns.by_id(&id) else {
                self.conn_error = Some(s.t("redis-no-profile"));
                return;
            };
            (
                RedisFields::from_table(&c.fields),
                c.read_only,
                c.environment.clone(),
                c.name.clone(),
            )
        };
        self.conn_name = name;
        // What the band calls the session. Redis often has no user at
        // all, and "Session : @host" would be a worse answer than
        // naming the host plainly.
        self.session_user = fields.user.clone();
        self.session_label = if fields.user.is_empty() {
            format!("{}:{}", fields.host, fields.port)
        } else {
            format!("{}@{}:{}", fields.user, fields.host, fields.port)
        };
        self.read_only_profile = read_only;
        self.env_id = env_id.clone();
        self.fields = fields.clone();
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
        let lookup = {
            let envs = s.environments.read().clone();
            let env_id = env_id.clone();
            move |v: &str| envs.substitute(v, env_id.as_deref(), &[])
        };
        let cfg = match fields.resolve(self.read_only(), s.secrets.as_ref(), &lookup) {
            Ok(c) => c,
            Err(e) => {
                self.waiting_for_vault = e == ProfileError::VaultLocked;
                self.conn_error = Some(match e {
                    ProfileError::VaultLocked => s.t("redis-vault-locked"),
                    ProfileError::MissingVariables(v) => s
                        .i18n
                        .t_args("redis-missing-vars", &[("names", &v.join(", "))]),
                    ProfileError::Secret(e) => e,
                    ProfileError::UnsupportedMode(m) => {
                        s.i18n.t_args("redis-mode-unsupported", &[("mode", &m)])
                    }
                });
                return;
            }
        };
        // SSH tunnel: ask the Tunnels service for a local port first.
        let tunnel = (!fields.tunnel_ssh.is_empty()).then(|| {
            s.tunnels
                .ensure_local_forward(&fields.tunnel_ssh, &cfg.host, cfg.port)
        });
        let future = async move {
            let mut cfg: ConnectConfig = cfg;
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
        // One line per connection, so a support log says which server a tab
        // was on. Never the password: that is a vault reference here anyway.
        tracing::info!(
            "redis: connecting {} to {}:{}/{}",
            self.conn_name,
            fields.host,
            fields.port,
            fields.db
        );
        let (tx, flag) = runner::spawn(
            &s.runtime,
            future,
            self.shared.clone(),
            fields.delimiter.clone(),
            self.audit(s),
        );
        self.cmd = Some(tx);
        self.scan_flag = Some(flag);
        self.rescan();
    }

    pub(crate) fn send(&mut self, cmd: Cmd) -> bool {
        match &self.cmd {
            Some(tx) => tx.try_send(cmd).is_ok(),
            None => false,
        }
    }

    fn rescan(&mut self) {
        let pattern = keytree::match_pattern(&self.state.pattern);
        // Stop whatever is running before starting another walk.
        if let Some(f) = &self.scan_flag {
            f.store(false, Ordering::Relaxed);
        }
        self.send(Cmd::Scan { pattern });
    }

    pub(crate) fn open_key(&mut self, key: &str) {
        self.state.open_key = Some(key.to_string());
        self.state.tab = Tab::Keys;
        self.editing = false;
        self.table = TableState::default();
        self.watch.restart();
        self.send(Cmd::Open {
            key: key.to_string(),
        });
    }

    /// What this tab's writes are recorded with (docs/06, the audit log).
    fn audit(&self, s: &Services) -> hs_core::audit::Scope {
        s.audit_scope("redis", self.state.conn_id.as_deref().unwrap_or_default())
    }

    /// Say why `cmd` is refused here, and record that it was.
    fn refuse(&self, cmd: &Cmd, cx: &mut ToolContext) {
        let key = if self.read_only_profile {
            "redis-refused-read-only"
        } else {
            "redis-refused-protected"
        };
        let why = cx.services.i18n.t_args(key, &[("env", &self.env_name)]);
        if let Some(w) = runner::written(cmd) {
            self.audit(cx.services)
                .refused(&w.verb, &w.target, &w.detail, &why);
        }
        cx.toast(ToastLevel::Error, why);
    }

    /// Send a write, unless the guards refuse it.
    pub(crate) fn guarded(&mut self, cmd: Cmd, cx: &mut ToolContext) {
        if self.read_only() {
            self.refuse(&cmd, cx);
        } else {
            self.send(cmd);
        }
    }

    fn guarded_write(&mut self, w: Write, cx: &mut ToolContext) {
        self.guarded(Cmd::Run(w), cx);
    }
}

/// A button with its label beside the icon, for the value pane, the Info
/// tab and the key filter row: a row of bare glyphs made the reader guess
/// which one deletes a key (owner's requirement, 2026-10-27; the filter
/// row joined them with CR-0031).
fn named_button(ui: &mut egui::Ui, icon: &str, label: &str) -> egui::Response {
    ui.button(format!("{icon} {label}"))
}

/// How wide the key list starts beside the value pane; the user drags it.
const KEY_LIST_WIDTH: f32 = 300.0;

/// Rows for the table that shows a collection page.
fn page_rows(page: &ValuePage) -> (Vec<ColumnSpec>, Vec<Vec<String>>) {
    let short = |b: &[u8]| {
        let d = value::decode(b);
        let mut t = d.text.replace('\n', " ");
        if t.chars().count() > 300 {
            t = t.chars().take(300).collect::<String>() + "…";
        }
        t
    };
    match page {
        ValuePage::Pairs { items, .. } => (
            vec![
                ColumnSpec::new("field", 220.0),
                ColumnSpec::new("value", 520.0),
            ],
            items
                .iter()
                .map(|(f, v)| vec![f.clone(), short(v)])
                .collect(),
        ),
        ValuePage::Items { items, start, .. } => (
            vec![
                ColumnSpec::new("#", 80.0).numeric(),
                ColumnSpec::new("value", 660.0),
            ],
            items
                .iter()
                .enumerate()
                .map(|(i, v)| vec![(start + i as u64).to_string(), short(v)])
                .collect(),
        ),
        ValuePage::Scored { items, .. } => (
            vec![
                ColumnSpec::new("score", 120.0).numeric(),
                ColumnSpec::new("member", 620.0),
            ],
            items
                .iter()
                .map(|(m, s)| vec![format!("{s}"), short(m)])
                .collect(),
        ),
        ValuePage::Entries { items } => (
            vec![
                ColumnSpec::new("id", 200.0),
                ColumnSpec::new("fields", 560.0),
            ],
            items
                .iter()
                .map(|(id, fields)| {
                    let text = fields
                        .iter()
                        .map(|(f, v)| format!("{f}={}", short(v)))
                        .collect::<Vec<_>>()
                        .join("  ");
                    vec![id.clone(), text]
                })
                .collect(),
        ),
        _ => (Vec::new(), Vec::new()),
    }
}

/// Parse `INFO` into its sections for the dashboard.
pub fn info_sections(text: &str) -> Vec<(String, Vec<(String, String)>)> {
    let mut out: Vec<(String, Vec<(String, String)>)> = Vec::new();
    for line in text.lines() {
        let line = line.trim_end();
        if let Some(name) = line.strip_prefix("# ") {
            out.push((name.to_string(), Vec::new()));
        } else if let Some((k, v)) = line.split_once(':') {
            if out.is_empty() {
                out.push((String::from("server"), Vec::new()));
            }
            if let Some(last) = out.last_mut() {
                last.1.push((k.to_string(), v.to_string()));
            }
        }
    }
    out.retain(|(_, rows)| !rows.is_empty());
    out
}

impl Tool for RedisTool {
    fn wants_home_tab(&self) -> bool {
        true
    }

    fn home_is_dashboard(&self) -> bool {
        true
    }
    fn subtitle(&self) -> Option<String> {
        Some(self.conn_name.clone()).filter(|s| !s.is_empty())
    }

    fn descriptor(&self) -> &ToolDescriptor {
        &DESCRIPTOR
    }

    fn title(&self) -> std::borrow::Cow<'_, str> {
        if self.conn_name.is_empty() {
            std::borrow::Cow::Borrowed("Redis")
        } else {
            std::borrow::Cow::Borrowed(&self.conn_name)
        }
    }

    fn current_connection(&self) -> Option<&str> {
        self.state.conn_id.as_deref()
    }

    /// The connection, which server it turned out to be, its version
    /// and the session.
    fn header(&self) -> Option<hs_core::tool::ToolHeader> {
        if self.conn_name.is_empty() {
            return None;
        }
        let (flavour, version) = match self.shared.lock().status.clone() {
            Some(Status::Ready(info)) => {
                // "redis" is a name, so it is spelled like one.
                let mut f = info.flavour.clone();
                if let Some(first) = f.get_mut(0..1) {
                    first.make_ascii_uppercase();
                }
                (f, info.version)
            }
            _ => (String::new(), String::new()),
        };
        Some(
            hs_ui::icons::conn_icon("redis", "")
                .header(self.conn_name.clone())
                .plain(flavour)
                .fact("Version", version)
                .fact(
                    if self.session_user.is_empty() {
                        "Host"
                    } else {
                        "Session"
                    },
                    self.session_label.clone(),
                ),
        )
    }

    /// Redis' own mark. Valkey is its fork and has none of its own, so
    /// the two share a glyph and the kind need not be carried here.
    fn tab_icon(&self) -> Option<&'static str> {
        if self.conn_name.is_empty() {
            return None;
        }
        Some(hs_ui::icons::connection_icon("redis", ""))
    }

    /// The product's logo on the tab, where it has one (CR-0036).
    fn tab_icon_uri(&self) -> Option<String> {
        self.tab_icon()?;
        hs_ui::icons::conn_icon("redis", "").uri()
    }

    /// The product's colour for the tab's glyph, where it has no logo.
    fn tab_icon_colour(&self) -> Option<egui::Color32> {
        self.tab_icon()?;
        hs_ui::icons::conn_icon("redis", "").brand()
    }

    /// A renamed profile renames its tab. The name is the only thing
    /// taken: a rename must not disturb a live session.
    fn on_event(&mut self, ev: &hs_core::events::Event, cx: &mut ToolContext) {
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
                if self.state.conn_id.as_deref() != Some(&id) {
                    // Allow Writes was given for the connection it was
                    // asked on (BUG-0108).
                    self.writes_unlocked = false;
                }
                self.state.conn_id = Some(id);
                self.connect(cx.services);
                true
            }
            _ => false,
        }
    }

    fn commands(&self) -> Vec<CommandDescriptor> {
        let c = |id: &str, title: &str| CommandDescriptor {
            id: id.into(),
            title: title.into(),
            shortcut_action: None,
        };
        vec![
            c("redis.key_column", "Redis: Toggle Key Column"),
            c("redis.scan", "Redis: Scan Keys"),
            c("redis.stop", "Redis: Stop the Scan"),
            CommandDescriptor {
                shortcut_action: Some("redis.watch".into()),
                ..c("redis.watch", "Redis: Watch the Open Key")
            },
            c("redis.console", "Redis: Console"),
            c("redis.info", "Redis: Server Info"),
            c("redis.pubsub", "Redis: Pub/Sub"),
            c("redis.streams", "Redis: Streams"),
            c(
                "redis.tools",
                "Redis: Tools (Slowlog, Clients, Big Keys, Bulk Ops)",
            ),
            c("redis.new_key", "Redis: New Key"),
            c("redis.reconnect", "Redis: Reconnect"),
            c("redis.ai", "Redis: AI Assistant"),
        ]
    }

    fn run_command(&mut self, id: &str, cx: &mut ToolContext) -> bool {
        // A shortcut or the palette sends a verb without a control.
        self.follow_environment(cx.services);
        match id {
            "redis.key_column" => {
                self.show_keys = !self.show_keys;
                true
            }
            "redis.scan" => {
                self.rescan();
                true
            }
            "redis.stop" => {
                if let Some(f) = &self.scan_flag {
                    f.store(false, Ordering::Relaxed);
                }
                true
            }
            "redis.watch" => {
                self.watch.on = !self.watch.on;
                self.watch.restart();
                self.state.tab = Tab::Keys;
                true
            }
            "redis.console" => {
                self.state.tab = Tab::Console;
                true
            }
            "redis.ai" => {
                self.assistant.toggle("Redis");
                true
            }
            "redis.info" => {
                self.state.tab = Tab::Info;
                self.send(Cmd::RefreshInfo);
                true
            }
            "redis.pubsub" => {
                self.state.tab = Tab::PubSub;
                true
            }
            "redis.streams" => {
                self.state.tab = Tab::Streams;
                true
            }
            "redis.tools" => {
                self.state.tab = Tab::Tools;
                self.refresh_tools();
                true
            }
            "redis.new_key" => {
                self.popup = Some(Popup::NewKey {
                    key: String::new(),
                    kind: KeyType::String,
                    value: String::new(),
                });
                true
            }
            "redis.reconnect" => {
                self.connect(cx.services);
                true
            }
            _ => false,
        }
    }

    fn printable(&self) -> Option<Printable> {
        let sh = self.shared.lock();
        let info = sh.open_key.as_ref()?;
        let (title, body) = match &sh.page {
            Some(ValuePage::Text { bytes, .. }) => (
                info.key.clone(),
                hs_core::html::pre(&value::decode(bytes).text),
            ),
            Some(p) => {
                let (columns, rows) = page_rows(p);
                let headers: Vec<String> = columns.iter().map(|c| c.name.clone()).collect();
                (info.key.clone(), hs_core::html::table(&headers, &rows))
            }
            None => return None,
        };
        Some(Printable {
            title,
            subtitle: format!("Redis {}", self.conn_name),
            html: body,
        })
    }

    fn sidebar(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) -> bool {
        let s = cx.services;
        let theme = Theme::from_settings(&s.settings.read().appearance);
        // The same header, list rows and add button as the SSH, S3 and
        // database sidebars; the Sidebar toggle hides all of it.
        if form::sidebar_head(
            ui,
            &theme,
            &s.t("redis-connections"),
            &[hs_ui::form::SideAction {
                icon: ph::PLUS,
                label: &s.t("redis-add"),
                tip: &s.t("redis-new-profile"),
            }],
        )
        .is_some()
        {
            cx.actions.push(Action::RunCommand {
                id: "settings:connection:new:redis".into(),
            });
        }
        // The kind's own mark, from the table every list shares.
        let profiles: Vec<(String, String, String, bool, hs_ui::icons::ConnIcon)> = {
            let conns = s.connections.read();
            conns
                .of_redis_kinds()
                .map(|c| {
                    (
                        c.id.clone(),
                        c.name.clone(),
                        RedisFields::from_table(&c.fields).label_for(&c.kind),
                        c.pinned,
                        hs_ui::icons::conn_icon(&c.kind, ""),
                    )
                })
                .collect()
        };
        if profiles.is_empty() {
            form::note(ui, &theme, ph::LIGHTBULB, &s.t("redis-no-profiles"));
            return true;
        }
        egui::ScrollArea::vertical()
            .id_salt("redis-connections")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let mut reorder = hs_ui::reorder::Reorder::new("redis-profiles");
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
                        if row.response.tip(s.t("redis-open-profile")).clicked() {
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
                    if let Err(e) =
                        s.connections
                            .write()
                            .reorder(hs_core::connections::REDIS_KINDS, from, to)
                    {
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
                    cx.open("redis", Some(OpenRequest::Connection { id }));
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
        // Icon plus label, the way the other tools' toolbars read. With
        // Material icons on, Keys wears the key picture its list does.
        let material = s.settings.read().appearance.material_icons("redis");
        // Show/hide toggles come first (CR-0073): the Keys tab's key
        // column, offered only where that column is.
        if self.state.tab == Tab::Keys {
            hs_ui::toolbar::toggle(
                ui,
                &theme,
                &mut self.show_keys,
                ph::SIDEBAR_SIMPLE,
                &s.t("redis-key-column"),
            )
            .tip(s.t("redis-key-column-tip"));
            ui.separator();
        }
        for (tab, icon, key) in [
            (Tab::Keys, ph::KEY, "redis-tab-keys"),
            (Tab::Console, ph::TERMINAL_WINDOW, "redis-tab-console"),
            (Tab::Info, ph::INFO, "redis-tab-info"),
            (Tab::PubSub, ph::BROADCAST, "redis-tab-pubsub"),
            (Tab::Streams, ph::WAVES, "redis-tab-streams"),
            (Tab::Tools, ph::WRENCH, "redis-tab-tools"),
        ] {
            let image = (material && tab == Tab::Keys)
                .then(|| hs_ui::fileicons::for_kind("key"))
                .flatten();
            if hs_ui::toolbar::tab_image(ui, &theme, self.state.tab == tab, image, icon, &s.t(key))
                .clicked()
            {
                self.state.tab = tab;
                match tab {
                    Tab::Info => {
                        self.send(Cmd::RefreshInfo);
                    }
                    Tab::Tools => self.refresh_tools(),
                    _ => {}
                }
            }
        }
        if self.can_unlock() {
            ui.separator();
            let label = format!(
                "{} {}",
                ph::LOCK,
                s.i18n.t_args("redis-protected", &[("env", &self.env_name)])
            );
            if ui.button(label).tip(s.t("redis-unlock-hint")).clicked() {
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
                self.assistant.toggle("Redis");
            }
        });
    }

    fn ui(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        self.follow_environment(cx.services);
        // The assistant takes its column first, so the tool lays out in
        // what is left rather than into whatever happens to be spare.
        let (mut content, assistant_rect) =
            hs_ui::ai_assistant::split_for_assistant(ui, self.assistant.open);
        // Every button in this activity's panes gets the toolbar's own
        // padding, so none of them reads as a link (owner's report,
        // CR-0027).
        content.spacing_mut().button_padding = hs_ui::toolbar::BUTTON_PADDING;
        self.body(&mut content, cx);
        self.assistant_column(ui, assistant_rect, cx);
    }
}

impl RedisTool {
    /// The home tab: what this activity has open, with the last picture of
    /// each pane. Owner's requirement, 2026-10-17.
    fn dashboard(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        let s = cx.services;
        let theme = Theme::from_settings(&s.settings.read().appearance);
        let tabs = s.open_tabs.of("redis");
        let saved: Vec<hs_ui::dashboard::Entry> = {
            let conns = s.connections.read();
            conns
                .of_redis_kinds()
                .map(|c| {
                    // Redis keeps several databases behind one port, so
                    // the index is part of saying where this goes.
                    let f = RedisFields::from_table(&c.fields);
                    hs_ui::dashboard::Entry {
                        id: c.id.clone(),
                        name: c.name.clone(),
                        detail: format!("{}:{} / {}", f.host, f.port, f.db),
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
            title: &s.t("tool-redis"),
            subtitle: &s.t("redis-dashboard-sub"),
            saved: &s.t("dash-saved-connections"),
            empty: &s.t("dash-no-connections"),
            start_here: Some(&s.t("dash-start-here")),
            salt: "redis-dashboard",
            tabs: &tabs,
            labels: &labels,
            extra: None,
            entry_menu: None,
        };
        let material = s.settings.read().appearance.material_icons("redis");
        let pick = hs_ui::dashboard::saved_dashboard(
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
            &[format!("{} {}", hs_ui::icons::ph::PLUS, s.t("redis-add"))],
            &saved,
        );
        match pick {
            Some(hs_ui::dashboard::Pick::Action(_)) => {
                cx.actions.push(hs_core::tool::Action::RunCommand {
                    id: "settings:connection:new:redis".into(),
                });
            }
            Some(hs_ui::dashboard::Pick::Open(id)) => {
                cx.open("redis", Some(OpenRequest::Connection { id }));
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
        if cx.is_home {
            self.dashboard(ui, cx);
            return;
        }
        let s = cx.services;
        let theme = Theme::from_settings(&s.settings.read().appearance);
        // Drain what the runner wants to say.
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
            form::note(ui, &theme, ph::PLUGS_CONNECTED, &s.t("redis-pick-hint"));
            return;
        }
        // Read the status into a local first: the guard would otherwise
        // live across the `self.connect` call in the Failed arm.
        let status = self.shared.lock().status.clone();
        match status {
            Some(Status::Connecting) | None => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(s.t("redis-connecting"));
                });
                return;
            }
            Some(Status::Failed(e)) => {
                form::note(ui, &theme, ph::WARNING, &hs_core::fmt::sentence(&e));
                if ui
                    .button(format!("{} {}", ph::ARROW_CLOCKWISE, s.t("redis-retry")))
                    .clicked()
                {
                    self.connect(s);
                }
                return;
            }
            Some(Status::Ready(_)) => {}
        }
        self.dialogs(ui, cx);
        match self.state.tab {
            Tab::Keys => self.keys_tab(ui, cx),
            Tab::Console => self.console_tab(ui, cx),
            Tab::Info => self.info_tab(ui, cx),
            Tab::PubSub => self.pubsub_tab(ui, cx),
            Tab::Streams => self.streams_tab(ui, cx),
            Tab::Tools => self.tools_tab(ui, cx),
        }
    }

    /// Everything the assistant is told about this tab, and the column it
    /// is drawn in. The context is the open key and the last console
    /// command: what is on screen, nothing more.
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
        let (status, open_key, last) = {
            let sh = self.shared.lock();
            (
                sh.status.clone(),
                sh.open_key.clone(),
                sh.console.last().map(|e| {
                    let body: Vec<String> =
                        e.lines.iter().take(20).map(|l| l.text.clone()).collect();
                    format!("{}\n{}", e.command, body.join("\n"))
                }),
            )
        };
        let server = match &status {
            Some(Status::Ready(info)) => format!("{} {}", info.flavour, info.version),
            _ => "(unknown)".into(),
        };
        let key = open_key
            .map(|k| {
                format!(
                    "Key: {}\nType: {}\nTTL: {}\nEncoding: {}\nSize: {}",
                    k.key,
                    k.kind.map(|t| t.badge().to_string()).unwrap_or_default(),
                    k.ttl_ms
                        .map(|ms| format!("{} ms", ms))
                        .unwrap_or_else(|| "none".into()),
                    k.encoding,
                    k.len.map(|n| n.to_string()).unwrap_or_default(),
                )
            })
            .unwrap_or_else(|| "(no key open)".into());
        let context = format!(
            "Connection: {}\nServer: {server}\nDatabase: {}\nKey pattern: {}\n\n{key}\n\nLast console command:\n{}",
            self.conn_name,
            self.shared.lock().db,
            self.state.pattern,
            last.unwrap_or_else(|| "(none)".into()),
        );
        self.assistant.set_context("Redis key", context);
        if self.assistant.quick_actions.is_empty() {
            self.assistant.quick_actions =
                hs_ui::ai_assistant::QuickAction::for_activity(s, "redis");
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
                // Review only (ADR-019): a command it wrote can be put in
                // the console's input, but the user is the one who sends it.
                self.assistant.can_insert = true;
                let out = self.assistant.ui(ui, s, &theme, "Redis");
                if let Some(code) = out.use_block {
                    self.state.tab = Tab::Console;
                    self.console_input = code.trim().to_string();
                }
            });
    }

    /// The row across the top of the Keys tab: which database, what to match,
    /// scan or stop, and New Key.
    fn keys_controls(&mut self, ui: &mut egui::Ui, theme: &Theme, s: &Services) {
        let theme = theme.clone();
        let (db, keyspace, scanning, found) = {
            let sh = self.shared.lock();
            (sh.db, sh.keyspace.clone(), sh.scanning, sh.tree.len())
        };
        let databases = match &self.shared.lock().status {
            Some(Status::Ready(info)) => info.databases.max(1),
            _ => 16,
        };
        hs_ui::form::centred_row_wrapped(ui, |ui| {
            hs_ui::toolbar::label(ui, s.t("redis-database"));
            let keys_here = keyspace
                .iter()
                .find(|(n, _)| *n == db)
                .map(|(_, k)| *k)
                .unwrap_or(0);
            hs_ui::form::growing_combo(ui, egui::Id::new("redis-db"))
                .width(96.0)
                .selected_text(format!("{db} ({keys_here})"))
                .show_ui(ui, |ui| {
                    for n in 0..databases {
                        let count = keyspace
                            .iter()
                            .find(|(x, _)| *x == n)
                            .map(|(_, k)| *k)
                            .unwrap_or(0);
                        if hs_ui::form::selectable_label(ui, n == db, format!("{n} ({count})"))
                            .clicked()
                            && n != db
                        {
                            self.send(Cmd::Select { db: n });
                            self.rescan();
                        }
                    }
                });
        });
        ui.add_space(form::PANE_GAP);
        // The filter row: the field, then Scan and New Key with their
        // words, the three at one height, and air before the window's
        // edge rather than a button pressed against it (CR-0031).
        form::field_row(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().button_padding = hs_ui::toolbar::BUTTON_PADDING;
                let buttons = 2.0 * 110.0 + form::PANE_GAP;
                let r = ui.add(
                    hs_ui::form::line_edit(&mut self.state.pattern)
                        .hint_text(s.t("redis-pattern-hint"))
                        .desired_width((ui.available_width() - buttons).max(120.0)),
                );
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    self.rescan();
                }
                if scanning {
                    if named_button(ui, ph::STOP, &s.t("redis-stop")).clicked()
                        && let Some(f) = &self.scan_flag
                    {
                        f.store(false, Ordering::Relaxed);
                    }
                } else if named_button(ui, ph::ARROWS_CLOCKWISE, &s.t("redis-scan")).clicked() {
                    self.rescan();
                }
                if named_button(ui, ph::PLUS, &s.t("redis-new-key")).clicked() {
                    self.popup = Some(Popup::NewKey {
                        key: String::new(),
                        kind: KeyType::String,
                        value: String::new(),
                    });
                }
            });
        });
        let capped = self.shared.lock().capped;
        let count_text = if capped {
            s.i18n
                .t_args("redis-scan-capped", &[("n", &found.to_string())])
        } else if scanning {
            s.i18n
                .t_args("redis-scanning", &[("n", &found.to_string())])
        } else {
            s.i18n
                .t_args("redis-key-count", &[("n", &found.to_string())])
        };
        // Air between the filter row and the count, as between any two
        // rows (owner, 2026-11-07).
        ui.add_space(form::ROW_GAP);
        form::hint(ui, &theme, &count_text);
    }

    /// The key tree itself.
    fn key_list(&mut self, ui: &mut egui::Ui, theme: &Theme, s: &Services) {
        let theme = theme.clone();
        // Read once for the whole list rather than per row (FEAT-0084).
        let material = s.settings.read().appearance.material_icons("redis");
        let delimiter = self.fields.delimiter.clone();
        let scanning = self.shared.lock().scanning;
        if let Some(e) = &self.conn_error {
            form::note(ui, &theme, ph::WARNING, e);
            if self.waiting_for_vault
                && ui
                    .button(format!("{} {}", ph::ARROW_CLOCKWISE, s.t("redis-retry")))
                    .clicked()
            {
                self.connect(s);
            }
            return;
        }
        // The tree itself.
        let rows = self.tree_rows();
        // The row is the name button's height before it opens, so the
        // caret, picture, name and badge share one middle line; set inside
        // the row, the 16 px picture was centred on a shorter row and sat
        // high (owner, 2026-11-07).
        let row_h =
            ui.text_style_height(&egui::TextStyle::Body) + 2.0 * ui.spacing().button_padding.y;
        let selected = self.state.open_key.clone();
        let mut to_open: Option<String> = None;
        let mut toggle: Option<String> = None;
        let mut popup: Option<Popup> = None;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show_rows(ui, row_h, rows.len(), |ui, range| {
                for row in rows.get(range).unwrap_or_default() {
                    // One step per level, from the column's own left edge.
                    let indent = 14.0 * row.depth as f32;
                    let is_selected = !row.is_group && selected.as_deref() == Some(&row.path);
                    let saved_h = ui.spacing().interact_size.y;
                    ui.spacing_mut().interact_size.y = row_h;
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        ui.add_space(indent);
                        let icon = if row.is_group {
                            if row.expanded {
                                ph::CARET_DOWN
                            } else {
                                ph::CARET_RIGHT
                            }
                        } else {
                            ph::KEY
                        };
                        // With Material icons on, a group keeps its caret -
                        // that is the expand state, not decoration - and
                        // gains a folder picture; a key trades its glyph for
                        // the key picture (FEAT-0084).
                        let picture = material.then(|| {
                            if row.is_group {
                                hs_ui::fileicons::for_folder(&row.label)
                            } else {
                                hs_ui::fileicons::for_kind("key")
                                    .unwrap_or_else(|| hs_ui::fileicons::for_file(&row.label))
                            }
                        });
                        let label = match (&picture, row.is_group) {
                            (Some(_), true) => format!("{} ({})", row.label, row.count),
                            (Some(_), false) => row.label.clone(),
                            (None, true) => format!("{icon} {} ({})", row.label, row.count),
                            (None, false) => format!("{icon} {}", row.label),
                        };
                        // Caret, then picture, then name, as in every other
                        // tree (owner, 2026-11-06). Both are part of the
                        // row's click target, as the name is.
                        let caret_r = (picture.is_some() && row.is_group).then(|| {
                            ui.add(
                                egui::Label::new(icon)
                                    .selectable(false)
                                    .sense(egui::Sense::click()),
                            )
                        });
                        let pic_r = picture.map(|src| {
                            ui.add(
                                egui::Image::new(src)
                                    .fit_to_exact_size(egui::vec2(16.0, 16.0))
                                    .sense(egui::Sense::click()),
                            )
                        });
                        // A selectable label sizes to its text, so every row
                        // starts at the same left edge; a stretched button
                        // centres its text and makes the list look ragged.
                        let r = hs_ui::form::selectable_label(ui, is_selected, label);
                        let r = match pic_r {
                            Some(p) => r | p,
                            None => r,
                        };
                        let r = match caret_r {
                            Some(c) => r | c,
                            None => r,
                        };
                        if r.clicked() {
                            if row.is_group {
                                toggle = Some(row.path.clone());
                            } else {
                                to_open = Some(row.path.clone());
                            }
                        }
                        if let Some(k) = &row.kind {
                            ui.label(
                                egui::RichText::new(k.badge())
                                    .small()
                                    .color(theme.text_muted),
                            );
                        }
                        r.context_menu(|ui| {
                            if !row.is_group
                                && ui
                                    .button(format!(
                                        "{} {}",
                                        ph::ARROW_SQUARE_OUT,
                                        s.t("redis-open")
                                    ))
                                    .clicked()
                            {
                                to_open = Some(row.path.clone());
                                ui.close();
                            }
                            if ui
                                .button(format!("{} {}", ph::COPY, s.t("redis-copy-key")))
                                .clicked()
                            {
                                ui.ctx().copy_text(row.path.clone());
                                ui.close();
                            }
                            if !row.is_group
                                && ui
                                    .button(format!("{} {}", ph::PENCIL, s.t("redis-rename")))
                                    .clicked()
                            {
                                popup = Some(Popup::Rename {
                                    key: row.path.clone(),
                                    to: row.path.clone(),
                                });
                                ui.close();
                            }
                            if !row.is_group
                                && ui
                                    .button(format!("{} {}", ph::TIMER, s.t("redis-set-ttl")))
                                    .clicked()
                            {
                                popup = Some(Popup::Ttl {
                                    key: row.path.clone(),
                                    text: String::new(),
                                });
                                ui.close();
                            }
                            ui.separator();
                            if !row.is_group
                                && ui
                                    .button(format!("{} {}", ph::TRASH, s.t("redis-delete")))
                                    .clicked()
                            {
                                popup = Some(Popup::Delete {
                                    keys: vec![row.path.clone()],
                                    prefix: None,
                                    typed: String::new(),
                                });
                                ui.close();
                            }
                            if row.is_group
                                && ui
                                    .button(format!("{} {}", ph::TRASH, s.t("redis-delete-prefix")))
                                    .clicked()
                            {
                                let pattern = format!("{}{delimiter}*", row.path);
                                popup = Some(Popup::Delete {
                                    keys: Vec::new(),
                                    prefix: Some(row.path.clone()),
                                    typed: String::new(),
                                });
                                self.send(Cmd::CountPrefix { pattern });
                                ui.close();
                            }
                        });
                    });
                    ui.spacing_mut().interact_size.y = saved_h;
                }
                if rows.is_empty() && !scanning {
                    form::hint(ui, &theme, &s.t("redis-no-keys"));
                }
            });
        if let Some(p) = toggle {
            self.tree_rows = None;
            if !self.open_groups.remove(&p) {
                self.open_groups.insert(p);
            }
        }
        if let Some(k) = to_open {
            self.open_key(&k);
        }
        if popup.is_some() {
            self.popup = popup;
        }
    }
}

impl RedisTool {
    /// The Keys tab: the database picker and filter across the top, the key
    /// list on the left and the open key's value on the right. Both live in
    /// the tab, not the sidebar, so the sidebar stays the connection list.
    fn keys_tab(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        let s = cx.services;
        let theme = Theme::from_settings(&s.settings.read().appearance);
        ui.add_space(form::PANE_GAP);
        self.keys_controls(ui, &theme, s);
        ui.separator();
        ui.add_space(form::PANE_GAP);
        if !self.show_keys {
            self.value_pane(ui, cx);
            return;
        }
        // A resizable column, as S3's and NoSQL's are: egui keeps the
        // width the user drags it to, and the value pane takes the rest.
        egui::Panel::left(ui.id().with("redis-key-list"))
            .resizable(true)
            .default_size(KEY_LIST_WIDTH)
            .size_range(200.0..=640.0)
            .show(ui, |ui| self.key_list(ui, &theme, s));
        self.value_pane(ui, cx);
    }

    fn value_pane(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        let s = cx.services;
        let theme = Theme::from_settings(&s.settings.read().appearance);
        self.watch_key(ui.ctx(), cx);
        let (info, page) = {
            let sh = self.shared.lock();
            (sh.open_key.clone(), sh.page.clone())
        };
        let Some(info) = info else {
            form::note(ui, &theme, ph::KEY, &s.t("redis-no-key-open"));
            return;
        };
        match (&self.ttl_read, info.ttl_ms) {
            (Some((k, _, ms)), Some(now)) if *k == info.key && *ms == now => {}
            (_, Some(now)) => {
                self.ttl_read = Some((info.key.clone(), std::time::Instant::now(), now))
            }
            (_, None) => self.ttl_read = None,
        }
        let kind = info.kind.clone().unwrap_or(KeyType::None);
        // Header: what this key is.
        form::header_bar(ui, &theme, |ui| {
            ui.label(egui::RichText::new(&info.key).strong());
            ui.label(
                egui::RichText::new(kind.badge())
                    .small()
                    .color(theme.accent),
            );
            ui.separator();
            // The TTL is read with the key and counted down here, so it
            // runs rather than standing still until the next reload.
            let fresh = match (&self.ttl_read, info.ttl_ms) {
                (Some((k, at, ms)), Some(_)) if *k == info.key => {
                    Some(ms - at.elapsed().as_millis() as i64)
                }
                _ => info.ttl_ms,
            };
            ui.label(
                egui::RichText::new(format!("TTL {}", value::format_ttl(fresh)))
                    .small()
                    .color(theme.text_muted),
            )
            .tip(s.t("redis-ttl-tip"));
            if fresh.is_some() {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_secs(1));
            }
            if let Some(m) = info.memory {
                ui.label(
                    egui::RichText::new(value::format_bytes(m))
                        .small()
                        .color(theme.text_muted),
                );
            }
            if !info.encoding.is_empty() {
                ui.label(
                    egui::RichText::new(&info.encoding)
                        .small()
                        .color(theme.text_muted),
                );
            }
            if let Some(n) = info.len {
                // A string's length is bytes; a collection's is members.
                let text = if kind == KeyType::String {
                    s.i18n
                        .t_args("redis-length-bytes", &[("n", &n.to_string())])
                } else {
                    s.i18n.t_args("redis-length", &[("n", &n.to_string())])
                };
                ui.label(egui::RichText::new(text).small().color(theme.text_muted));
            }
        });
        // Air under the header rule, and buttons with the toolbar's
        // padding rather than egui's tight default (CR-0031).
        ui.add_space(form::PANE_GAP);
        form::centred_row_wrapped(ui, |ui| {
            ui.spacing_mut().button_padding = hs_ui::toolbar::BUTTON_PADDING;
            ui.spacing_mut().item_spacing.x = form::PANE_GAP;
            if named_button(ui, ph::ARROWS_CLOCKWISE, &s.t("redis-reload")).clicked() {
                let k = info.key.clone();
                self.open_key(&k);
            }
            if named_button(ui, ph::PENCIL, &s.t("redis-rename")).clicked() {
                self.popup = Some(Popup::Rename {
                    key: info.key.clone(),
                    to: info.key.clone(),
                });
            }
            if named_button(ui, ph::TIMER, &s.t("redis-set-ttl")).clicked() {
                self.popup = Some(Popup::Ttl {
                    key: info.key.clone(),
                    text: String::new(),
                });
            }
            if info.ttl_ms.is_some()
                && named_button(ui, ph::INFINITY, &s.t("redis-persist")).clicked()
            {
                let w = Write::Ttl {
                    key: info.key.clone(),
                    ms: None,
                };
                self.guarded_write(w, cx);
            }
            if named_button(ui, ph::TRASH, &s.t("redis-delete")).clicked() {
                self.popup = Some(Popup::Delete {
                    keys: vec![info.key.clone()],
                    prefix: None,
                    typed: String::new(),
                });
            }
            let text = format!("{} {}", ph::EYE, s.t("redis-watch"));
            if form::toggle_button(ui, &mut self.watch.on, &text)
                .tip(s.t("redis-watch-tip"))
                .clicked()
            {
                self.watch.restart();
            }
            if self.watch.on {
                hs_ui::toolbar::label(ui, s.t("redis-watch-every"));
                let secs = |n: u64| s.i18n.t_args("redis-watch-secs", &[("n", &n.to_string())]);
                egui::ComboBox::from_id_salt("redis-watch-every")
                    .width(90.0)
                    .selected_text(secs(self.watch.every))
                    .show_ui(ui, |ui| {
                        for n in crate::watch::BEATS {
                            form::selectable_value(ui, &mut self.watch.every, n, secs(n));
                        }
                    });
            }
            if kind.is_collection()
                && named_button(ui, ph::PLUS, &s.t("redis-add-member")).clicked()
            {
                self.popup = Some(Popup::AddMember {
                    key: info.key.clone(),
                    kind: kind.clone(),
                    field: String::new(),
                    value: String::new(),
                    score: "0".into(),
                });
            }
        });
        ui.add_space(form::PANE_GAP);
        self.watch_line(ui, s, &theme);
        match &page {
            Some(ValuePage::Text { bytes, total }) => {
                let decoded = value::decode(bytes);
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        egui::RichText::new(format!("{:?}", decoded.shape))
                            .small()
                            .color(theme.text_muted),
                    );
                    if decoded.gzip {
                        ui.label(
                            egui::RichText::new(s.t("redis-gzip"))
                                .small()
                                .color(theme.accent),
                        );
                    }
                    if *total as usize > STRING_PREVIEW && bytes.len() < *total as usize {
                        ui.label(
                            egui::RichText::new(s.i18n.t_args(
                                "redis-truncated",
                                &[("shown", &value::format_bytes(bytes.len() as u64))],
                            ))
                            .small()
                            .color(theme.warning),
                        );
                        if ui
                            .button(format!(
                                "{} {}",
                                ph::DOWNLOAD_SIMPLE,
                                s.t("redis-load-full")
                            ))
                            .clicked()
                        {
                            self.send(Cmd::Whole {
                                key: info.key.clone(),
                            });
                        }
                    }
                    if !self.editing {
                        if ui
                            .button(format!("{} {}", ph::PENCIL_SIMPLE, s.t("redis-edit")))
                            .clicked()
                        {
                            self.editor = decoded.text.clone();
                            self.editing = true;
                        }
                    } else {
                        if form::primary_button(
                            ui,
                            &theme,
                            &format!("{} {}", ph::FLOPPY_DISK, s.t("save")),
                        )
                        .clicked()
                        {
                            let w = Write::SetString {
                                key: info.key.clone(),
                                value: self.editor.clone().into_bytes(),
                                keep_ttl: true,
                            };
                            self.guarded_write(w, cx);
                            self.editing = false;
                        }
                        if ui.button(format!("{} {}", ph::X, s.t("cancel"))).clicked() {
                            self.editing = false;
                        }
                    }
                });
                ui.add_space(4.0);
                egui::ScrollArea::both()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if self.editing {
                            ui.add(
                                egui::TextEdit::multiline(&mut self.editor)
                                    .code_editor()
                                    .desired_width(f32::INFINITY)
                                    .desired_rows(20),
                            );
                        } else {
                            let mut shown = decoded.text.clone();
                            ui.add(
                                egui::TextEdit::multiline(&mut shown)
                                    .code_editor()
                                    .interactive(false)
                                    .desired_width(f32::INFINITY)
                                    .desired_rows(20),
                            );
                        }
                    });
            }
            Some(
                p @ (ValuePage::Pairs { .. }
                | ValuePage::Items { .. }
                | ValuePage::Scored { .. }
                | ValuePage::Entries { .. }),
            ) => {
                let (columns, rows) = page_rows(p);
                self.rows = rows;
                let empty_label = s.t("redis-members-none");
                let table = DataTable {
                    theme: &theme,
                    columns: &columns,
                    rows: &self.rows,
                    row_height: hs_ui::table::row_height(),
                    show_filter: true,
                    copy_row_label: &s.t("redis-copy-row"),
                    built_in_menu: true,
                    row_icons: None,
                    empty_hint: Some(&empty_label),
                };
                let found = self.watch.found.as_ref().filter(|_| self.watch.on);
                let resp = table.show_coloured(ui, &mut self.table, &|row, _| {
                    use hs_core::fielddiff::Kind;
                    found?.rows.get(&row).map(|k| match k {
                        Kind::Added => theme.success,
                        _ => theme.warning,
                    })
                });
                if let Some(text) = resp.copied {
                    ui.ctx().copy_text(text);
                }
                if let Some(i) = resp.double_clicked {
                    self.member_editor(i, p, &info.key, kind.clone());
                }
                // More of this collection.
                let (cursor, start) = match p {
                    ValuePage::Pairs { cursor, .. } | ValuePage::Scored { cursor, .. } => {
                        (*cursor, 0)
                    }
                    ValuePage::Items {
                        cursor,
                        items,
                        start,
                    } => (*cursor, start + items.len() as u64),
                    _ => (0, 0),
                };
                let more = match p {
                    ValuePage::Entries { items } => items.len() >= PAGE,
                    _ => cursor != 0,
                };
                if more {
                    ui.add_space(4.0);
                    if ui
                        .button(format!("{} {}", ph::ARROW_DOWN, s.t("redis-load-more")))
                        .clicked()
                    {
                        self.send(Cmd::More {
                            key: info.key.clone(),
                            kind: kind.clone(),
                            cursor,
                            start,
                        });
                    }
                }
            }
            Some(ValuePage::Unsupported(t)) => {
                form::note(
                    ui,
                    &theme,
                    ph::WARNING,
                    &s.i18n.t_args("redis-unsupported-type", &[("type", t)]),
                );
            }
            None => {
                ui.spinner();
            }
        }
    }

    /// Take what the watch's last read brought and ask for the next, on its
    /// beat. Nothing is asked for while a value is being edited.
    fn watch_key(&mut self, ctx: &egui::Context, cx: &mut ToolContext) {
        if !self.watch.on {
            return;
        }
        let s = cx.services;
        let (open, came) = {
            let mut sh = self.shared.lock();
            let open = sh.open_key.as_ref().map(|k| k.key.clone());
            (open, sh.watched.take())
        };
        let Some(open) = open else {
            return;
        };
        match came {
            // Asked for before another key was opened.
            Some((key, _)) if key != open => {}
            Some((_, Ok((info, page)))) => {
                self.watch.waiting = false;
                let new = self.watch.read(s, &page);
                let mut sh = self.shared.lock();
                self.ttl_read = None;
                sh.open_key = Some(info);
                if new {
                    sh.page = Some(page);
                }
            }
            Some((_, Err(e))) => {
                self.watch = Default::default();
                let text = s.i18n.t_args("redis-watch-stopped", &[("error", &e)]);
                cx.toast(ToastLevel::Error, text);
                return;
            }
            None => {}
        }
        if self.editing || self.popup.is_some() {
            return;
        }
        let (due, again) = self.watch.due();
        if due && !self.send(Cmd::Watch { key: open }) {
            self.watch.waiting = false;
        }
        ctx.request_repaint_after(again);
    }

    /// What the watch saw change last, under the key's buttons.
    fn watch_line(&mut self, ui: &mut egui::Ui, s: &Services, theme: &Theme) {
        if !self.watch.on {
            return;
        }
        let text = match &self.watch.found {
            None => s.t("redis-watch-none"),
            Some(f) if f.whole => s.i18n.t_args("redis-watch-whole", &[("time", &f.at)]),
            Some(f) => s.i18n.t_args(
                "redis-watch-found",
                &[
                    ("time", &f.at),
                    ("changed", &f.changed.to_string()),
                    ("added", &f.added.to_string()),
                    ("removed", &f.removed.to_string()),
                ],
            ),
        };
        form::hint(ui, theme, &text);
        ui.add_space(form::ROW_GAP);
        if !self.watch.text.is_empty() {
            egui::Panel::bottom("redis-watch-text")
                .resizable(true)
                .default_size(220.0)
                .size_range(120.0..=600.0)
                .show(ui, |ui| {
                    ui.add_space(form::PANE_GAP);
                    self.watch.text.show(ui, s, theme);
                });
        }
    }

    /// Open the dialog that edits one member of a collection.
    fn member_editor(&mut self, row: usize, page: &ValuePage, key: &str, kind: KeyType) {
        let (field, value, score) = match page {
            ValuePage::Pairs { items, .. } => match items.get(row) {
                Some((f, v)) => (
                    f.clone(),
                    String::from_utf8_lossy(v).into_owned(),
                    String::new(),
                ),
                None => return,
            },
            ValuePage::Items { items, start, .. } => match items.get(row) {
                Some(v) => (
                    (start + row as u64).to_string(),
                    String::from_utf8_lossy(v).into_owned(),
                    String::new(),
                ),
                None => return,
            },
            ValuePage::Scored { items, .. } => match items.get(row) {
                Some((m, sc)) => (
                    String::new(),
                    String::from_utf8_lossy(m).into_owned(),
                    sc.to_string(),
                ),
                None => return,
            },
            _ => return,
        };
        self.popup = Some(Popup::AddMember {
            key: key.to_string(),
            kind,
            field,
            value,
            score,
        });
    }

    fn console_tab(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        let s = cx.services;
        let theme = Theme::from_settings(&s.settings.read().appearance);
        let entries = self.shared.lock().console.clone();
        let input_height = 36.0;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .max_height(ui.available_height() - input_height)
            .stick_to_bottom(true)
            .show(ui, |ui| {
                for e in &entries {
                    ui.label(
                        egui::RichText::new(format!("> {}", e.command))
                            .monospace()
                            .color(theme.accent),
                    );
                    for line in &e.lines {
                        let text = if line.prefix.is_empty() {
                            line.text.clone()
                        } else {
                            format!("{} {}", line.prefix, line.text)
                        };
                        ui.horizontal(|ui| {
                            ui.add_space(12.0 * line.depth as f32);
                            ui.label(egui::RichText::new(text).monospace().color(if line.error {
                                theme.error
                            } else {
                                theme.text
                            }));
                        });
                    }
                }
                if entries.is_empty() {
                    form::hint(ui, &theme, &s.t("redis-console-hint"));
                }
            });
        ui.separator();
        ui.horizontal(|ui| {
            let r = ui.add(
                hs_ui::form::line_edit(&mut self.console_input)
                    .hint_text(s.t("redis-console-input"))
                    .font(egui::TextStyle::Monospace)
                    .desired_width(ui.available_width() - 80.0),
            );
            // ↑/↓ walk the history, the way a shell does.
            if r.has_focus() {
                let (up, down) = ui.input(|i| {
                    (
                        i.key_pressed(egui::Key::ArrowUp),
                        i.key_pressed(egui::Key::ArrowDown),
                    )
                });
                if up && !self.console_history.is_empty() {
                    let at = match self.history_at {
                        Some(0) | None if self.history_at.is_none() => {
                            self.console_history.len() - 1
                        }
                        Some(n) => n.saturating_sub(1),
                        None => self.console_history.len() - 1,
                    };
                    self.history_at = Some(at);
                    self.console_input = self.console_history[at].clone();
                }
                if down {
                    match self.history_at {
                        Some(n) if n + 1 < self.console_history.len() => {
                            self.history_at = Some(n + 1);
                            self.console_input = self.console_history[n + 1].clone();
                        }
                        Some(_) => {
                            self.history_at = None;
                            self.console_input.clear();
                        }
                        None => {}
                    }
                }
            }
            let submit = (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
                || form::primary_button(ui, &theme, &format!("{} {}", ph::PLAY, s.t("redis-run")))
                    .clicked();
            if submit && !self.console_input.trim().is_empty() {
                let line = self.console_input.clone();
                match console::split(&line) {
                    Ok(args) if !args.is_empty() => {
                        self.console_history.push(line.clone());
                        self.history_at = None;
                        self.console_input.clear();
                        r.request_focus();
                        self.run_console(line, args, cx);
                    }
                    Ok(_) => {}
                    Err(e) => cx.toast(ToastLevel::Error, e),
                }
            }
        });
    }

    /// Guards for a typed command, then run it.
    fn run_console(&mut self, line: String, args: Vec<String>, cx: &mut ToolContext) {
        let class = console::classify(&args);
        if class.writes() && self.read_only() {
            return self.refuse(&Cmd::Console { line, args }, cx);
        }
        match class {
            Class::Dangerous | Class::Blocking => {
                self.popup = Some(Popup::Command {
                    line,
                    args,
                    typed: String::new(),
                });
            }
            _ => {
                self.send(Cmd::Console { line, args });
            }
        }
    }

    fn info_tab(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        let s = cx.services;
        let theme = Theme::from_settings(&s.settings.read().appearance);
        ui.horizontal(|ui| {
            if named_button(ui, ph::ARROWS_CLOCKWISE, &s.t("redis-reload")).clicked() {
                self.send(Cmd::RefreshInfo);
            }
        });
        let text = self.shared.lock().info.clone();
        let Some(text) = text else {
            form::hint(ui, &theme, &s.t("redis-info-hint"));
            self.shared.lock().info_at = ui.input(|i| i.time);
            self.send(Cmd::RefreshInfo);
            return;
        };
        let sections = info_sections(&text);
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                // The figures first (docs/tools/redis.md §8), the raw
                // sections folded under them.
                self.info_dashboard(ui, cx);
                form::section(ui, &theme, &s.t("redis-info-raw"), |ui| {
                    for (name, rows) in sections {
                        egui::CollapsingHeader::new(&name)
                            .id_salt(format!("redis-info-fold-{name}"))
                            .show(ui, |ui| {
                                egui::Grid::new(format!("redis-info-{name}"))
                                    .num_columns(2)
                                    .striped(true)
                                    .show(ui, |ui| {
                                        for (k, v) in rows {
                                            ui.label(egui::RichText::new(k).small());
                                            ui.label(egui::RichText::new(v).small().monospace());
                                            ui.end_row();
                                        }
                                    });
                            });
                    }
                });
            });
    }

    /// Re-read what the open Tools section shows.
    fn refresh_tools(&mut self) {
        match self.depth.tool {
            crate::depth::ToolView::Slowlog => {
                self.request_slowlog();
            }
            crate::depth::ToolView::Clients => {
                self.send(Cmd::Clients);
            }
            _ => {}
        }
    }

    fn dialogs(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        let s = cx.services;
        let theme = Theme::from_settings(&s.settings.read().appearance);
        let Some(popup) = self.popup.take() else {
            return;
        };
        let mut keep = Some(popup);
        match keep.as_mut().expect("just set") {
            Popup::Delete {
                keys,
                prefix,
                typed,
            } => {
                // A prefix delete waits for the count before it can say what
                // it would remove.
                if prefix.is_some() && keys.is_empty() {
                    let counted = self.shared.lock().prefix_count.clone();
                    if let Some((_, found, _)) = counted {
                        *keys = found;
                    }
                }
                let n = keys.len();
                let mut close = false;
                let mut go = false;
                egui::Modal::new(egui::Id::new("redis-delete")).show(ui.ctx(), |ui| {
                    ui.set_width(460.0);
                    ui.heading(s.t("redis-delete-title"));
                    ui.add_space(6.0);
                    match prefix.as_deref() {
                        Some(p) if n == 0 => {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(s.i18n.t_args("redis-counting", &[("prefix", p)]));
                            });
                        }
                        Some(p) => {
                            ui.label(s.i18n.t_args(
                                "redis-delete-prefix-body",
                                &[
                                    ("n", &n.to_string()),
                                    ("prefix", p),
                                    ("env", &self.env_name),
                                ],
                            ));
                        }
                        None => {
                            ui.label(s.i18n.t_args(
                                "redis-delete-body",
                                &[("key", keys.first().map(String::as_str).unwrap_or(""))],
                            ));
                        }
                    }
                    // A prefix delete on a protected environment asks for the
                    // prefix to be typed back, as the SQL guard does.
                    let need_typed = prefix.is_some() && self.protected;
                    if need_typed {
                        ui.add_space(8.0);
                        ui.label(s.t("redis-type-prefix"));
                        ui.add(form::line_edit(typed));
                    }
                    ui.add_space(12.0);
                    hs_ui::dialog::button_row(ui, |ui| {
                        let allowed = n > 0
                            && (!need_typed || typed.as_str() == prefix.as_deref().unwrap_or(""));
                        if ui
                            .add_enabled(
                                allowed,
                                egui::Button::new(format!("{} {}", ph::TRASH, s.t("redis-delete"))),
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
                    let keys = std::mem::take(keys);
                    self.shared.lock().prefix_count = None;
                    self.guarded(Cmd::Delete { keys }, cx);
                    close = true;
                }
                if close {
                    self.shared.lock().prefix_count = None;
                    keep = None;
                }
            }
            Popup::Bulk {
                action,
                keys,
                pattern,
                arg,
                typed,
            } => {
                let n = keys.len();
                let mut close = false;
                let mut go = false;
                // On a protected environment the pattern is typed back, as a
                // prefix delete is.
                let need_typed = self.protected;
                // A connection outside any environment is named by itself.
                let place = if self.env_name.is_empty() {
                    self.conn_name.clone()
                } else {
                    self.env_name.clone()
                };
                let verb = s.t(match action {
                    BulkAction::Delete => "redis-bulk-delete",
                    BulkAction::Expire => "redis-bulk-expire",
                    BulkAction::Persist => "redis-bulk-persist",
                    BulkAction::RenamePrefix => "redis-bulk-rename",
                });
                let verb_glyph = match action {
                    BulkAction::Delete => ph::TRASH,
                    BulkAction::Expire => ph::TIMER,
                    BulkAction::Persist => ph::INFINITY,
                    BulkAction::RenamePrefix => ph::PENCIL,
                };
                egui::Modal::new(egui::Id::new("redis-bulk")).show(ui.ctx(), |ui| {
                    ui.set_width(460.0);
                    ui.heading(s.t("redis-bulk-title"));
                    ui.add_space(6.0);
                    ui.label(s.i18n.t_args(
                        "redis-bulk-body",
                        &[
                            ("verb", &verb),
                            ("n", &n.to_string()),
                            ("pattern", pattern.as_str()),
                            ("env", &place),
                        ],
                    ));
                    if need_typed {
                        ui.add_space(8.0);
                        ui.label(s.t("redis-type-pattern"));
                        ui.add(form::line_edit(typed));
                    }
                    ui.add_space(12.0);
                    hs_ui::dialog::button_row(ui, |ui| {
                        let allowed = n > 0 && (!need_typed || typed.as_str() == pattern.as_str());
                        if ui
                            .add_enabled(allowed, egui::Button::new(format!("{verb_glyph} {verb}")))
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
                    let cmd = Cmd::Bulk {
                        action: *action,
                        keys: std::mem::take(keys),
                        pattern: pattern.clone(),
                        arg: arg.clone(),
                    };
                    self.guarded(cmd, cx);
                    close = true;
                }
                if close {
                    keep = None;
                }
            }
            Popup::Kill { id } => {
                let mut close = false;
                let mut go = false;
                egui::Modal::new(egui::Id::new("redis-kill")).show(ui.ctx(), |ui| {
                    ui.set_width(420.0);
                    ui.heading(s.t("redis-kill-title"));
                    ui.add_space(6.0);
                    ui.label(s.i18n.t_args("redis-kill-body", &[("id", id.as_str())]));
                    ui.add_space(12.0);
                    hs_ui::dialog::button_row(ui, |ui| {
                        if ui
                            .button(format!("{} {}", ph::SKULL, s.t("redis-client-kill")))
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
                    self.guarded(Cmd::KillClient { id: id.clone() }, cx);
                    close = true;
                }
                if close {
                    keep = None;
                }
            }
            Popup::Rename { key, to } => {
                let mut close = false;
                let mut go = false;
                egui::Modal::new(egui::Id::new("redis-rename")).show(ui.ctx(), |ui| {
                    ui.set_width(420.0);
                    ui.heading(s.t("redis-rename"));
                    ui.add_space(6.0);
                    ui.add(form::line_edit(to));
                    ui.add_space(12.0);
                    hs_ui::dialog::button_row(ui, |ui| {
                        if form::primary_button(
                            ui,
                            &theme,
                            &format!("{} {}", ph::FLOPPY_DISK, s.t("save")),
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
                    let w = Write::Rename {
                        key: key.clone(),
                        to: to.clone(),
                    };
                    self.guarded_write(w, cx);
                    self.state.open_key = Some(to.clone());
                    close = true;
                }
                if close {
                    keep = None;
                }
            }
            Popup::Ttl { key, text } => {
                let mut close = false;
                let mut go = false;
                egui::Modal::new(egui::Id::new("redis-ttl")).show(ui.ctx(), |ui| {
                    ui.set_width(420.0);
                    ui.heading(s.t("redis-set-ttl"));
                    ui.add_space(6.0);
                    form::hint(ui, &theme, &s.t("redis-ttl-body"));
                    ui.add(form::line_edit(text));
                    ui.add_space(12.0);
                    hs_ui::dialog::button_row(ui, |ui| {
                        if form::primary_button(
                            ui,
                            &theme,
                            &format!("{} {}", ph::FLOPPY_DISK, s.t("save")),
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
                    match text.trim().parse::<i64>() {
                        Ok(secs) if secs > 0 => {
                            let w = Write::Ttl {
                                key: key.clone(),
                                ms: Some(secs * 1000),
                            };
                            self.guarded_write(w, cx);
                            close = true;
                        }
                        _ => cx.toast(ToastLevel::Error, s.t("redis-ttl-invalid")),
                    }
                }
                if close {
                    keep = None;
                }
            }
            Popup::NewKey { key, kind, value } => {
                let mut close = false;
                let mut go = false;
                egui::Modal::new(egui::Id::new("redis-new")).show(ui.ctx(), |ui| {
                    ui.set_width(460.0);
                    ui.heading(s.t("redis-new-key"));
                    ui.add_space(6.0);
                    form::field_grid(ui, "redis-new-grid", |ui| {
                        form::label(ui, &s.t("redis-key"));
                        form::text_field(ui, key, "session:1042:profile");
                        ui.end_row();
                        form::label(ui, &s.t("redis-type"));
                        // Each type wears its own picture in the rotating
                        // colour of its place (CR-0114).
                        let types = [
                            (KeyType::String, ph::TEXT_T),
                            (KeyType::List, ph::LIST_NUMBERS),
                            (KeyType::Set, ph::DOTS_NINE),
                            (KeyType::ZSet, ph::SORT_ASCENDING),
                            (KeyType::Hash, ph::HASH),
                        ];
                        let mark = |i: usize| {
                            form::Mark::glyph(types[i].1, Some(hs_ui::palette8::by_index(i)))
                        };
                        let at = types.iter().position(|(k, _)| k == kind).unwrap_or(0);
                        form::mark_combo(
                            ui,
                            egui::ComboBox::from_id_salt("redis-new-kind"),
                            mark(at),
                            kind.badge().to_string(),
                            |ui| {
                                for (i, (k, _)) in types.iter().enumerate() {
                                    let label = k.badge().to_string();
                                    form::mark_selectable_value(
                                        ui,
                                        kind,
                                        k.clone(),
                                        mark(i),
                                        label,
                                    );
                                }
                            },
                        );
                        ui.end_row();
                        form::label(ui, &s.t("redis-value"));
                        form::text_field(ui, value, "");
                        ui.end_row();
                    });
                    ui.add_space(12.0);
                    hs_ui::dialog::button_row(ui, |ui| {
                        if form::primary_button(
                            ui,
                            &theme,
                            &format!("{} {}", ph::PLUS, s.t("redis-create")),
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
                if go && !key.trim().is_empty() {
                    let bytes = value.clone().into_bytes();
                    let w = match kind {
                        KeyType::List => Write::ListPush {
                            key: key.clone(),
                            value: bytes,
                            front: false,
                        },
                        KeyType::Set => Write::SetAdd {
                            key: key.clone(),
                            value: bytes,
                        },
                        KeyType::ZSet => Write::ZSetAdd {
                            key: key.clone(),
                            member: bytes,
                            score: 0.0,
                        },
                        KeyType::Hash => Write::HashSet {
                            key: key.clone(),
                            field: "field".into(),
                            value: bytes,
                        },
                        _ => Write::SetString {
                            key: key.clone(),
                            value: bytes,
                            keep_ttl: false,
                        },
                    };
                    let k = key.clone();
                    self.guarded_write(w, cx);
                    self.open_key(&k);
                    close = true;
                }
                if close {
                    keep = None;
                }
            }
            Popup::AddMember {
                key,
                kind,
                field,
                value,
                score,
            } => {
                let mut close = false;
                let mut go = false;
                let mut remove = false;
                egui::Modal::new(egui::Id::new("redis-member")).show(ui.ctx(), |ui| {
                    ui.set_width(460.0);
                    ui.heading(s.t("redis-member"));
                    ui.add_space(6.0);
                    form::field_grid(ui, "redis-member-grid", |ui| {
                        match kind {
                            KeyType::Hash => {
                                form::label(ui, &s.t("redis-field"));
                                form::text_field(ui, field, "");
                                ui.end_row();
                            }
                            KeyType::List => {
                                form::label(ui, &s.t("redis-index"));
                                form::text_field(ui, field, "0");
                                ui.end_row();
                            }
                            KeyType::ZSet => {
                                form::label(ui, &s.t("redis-score"));
                                form::text_field(ui, score, "0");
                                ui.end_row();
                            }
                            _ => {}
                        }
                        form::label(ui, &s.t("redis-value"));
                        form::text_field(ui, value, "");
                        ui.end_row();
                    });
                    ui.add_space(12.0);
                    hs_ui::dialog::button_row(ui, |ui| {
                        if form::primary_button(
                            ui,
                            &theme,
                            &format!("{} {}", ph::FLOPPY_DISK, s.t("save")),
                        )
                        .clicked()
                        {
                            go = true;
                        }
                        if ui.button(format!("{} {}", ph::X, s.t("cancel"))).clicked() {
                            close = true;
                        }
                        if form::danger_button(
                            ui,
                            &theme,
                            &format!("{} {}", ph::TRASH, s.t("redis-remove")),
                        )
                        .clicked()
                        {
                            remove = true;
                        }
                    });
                });
                if go || remove {
                    let bytes = value.clone().into_bytes();
                    let w = match (kind.clone(), remove) {
                        (KeyType::Hash, false) => Write::HashSet {
                            key: key.clone(),
                            field: field.clone(),
                            value: bytes,
                        },
                        (KeyType::Hash, true) => Write::HashDelete {
                            key: key.clone(),
                            field: field.clone(),
                        },
                        (KeyType::List, false) => match field.trim().parse::<i64>() {
                            Ok(i) => Write::ListSet {
                                key: key.clone(),
                                index: i,
                                value: bytes,
                            },
                            Err(_) => Write::ListPush {
                                key: key.clone(),
                                value: bytes,
                                front: false,
                            },
                        },
                        (KeyType::List, true) => Write::ListRemove {
                            key: key.clone(),
                            value: bytes,
                        },
                        (KeyType::Set, false) => Write::SetAdd {
                            key: key.clone(),
                            value: bytes,
                        },
                        (KeyType::Set, true) => Write::SetRemove {
                            key: key.clone(),
                            value: bytes,
                        },
                        (KeyType::ZSet, false) => Write::ZSetAdd {
                            key: key.clone(),
                            member: bytes,
                            score: score.trim().parse().unwrap_or(0.0),
                        },
                        (KeyType::ZSet, true) => Write::ZSetRemove {
                            key: key.clone(),
                            member: bytes,
                        },
                        (KeyType::Stream, true) => Write::StreamDelete {
                            key: key.clone(),
                            id: field.clone(),
                        },
                        _ => Write::SetString {
                            key: key.clone(),
                            value: bytes,
                            keep_ttl: true,
                        },
                    };
                    self.guarded_write(w, cx);
                    close = true;
                }
                if close {
                    keep = None;
                }
            }
            Popup::Command { line, args, typed } => {
                let mut close = false;
                let mut go = false;
                let class = console::classify(args);
                egui::Modal::new(egui::Id::new("redis-command")).show(ui.ctx(), |ui| {
                    ui.set_width(460.0);
                    ui.heading(s.t("redis-confirm-command"));
                    ui.add_space(6.0);
                    ui.label(egui::RichText::new(line.as_str()).monospace());
                    ui.add_space(6.0);
                    form::note(
                        ui,
                        &theme,
                        ph::WARNING,
                        &s.t(if class == Class::Blocking {
                            "redis-blocking-body"
                        } else {
                            "redis-dangerous-body"
                        }),
                    );
                    if self.protected {
                        ui.add_space(8.0);
                        ui.label(s.i18n.t_args("redis-type-env", &[("env", &self.env_name)]));
                        ui.add(form::line_edit(typed));
                    }
                    ui.add_space(12.0);
                    hs_ui::dialog::button_row(ui, |ui| {
                        let allowed = !self.protected || typed.as_str() == self.env_name;
                        if ui
                            .add_enabled(
                                allowed,
                                egui::Button::new(format!("{} {}", ph::PLAY, s.t("redis-run"))),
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
                    // Asked again: the environment may have changed while
                    // the dialog was open (BUG-0108).
                    let cmd = Cmd::Console {
                        line: line.clone(),
                        args: args.clone(),
                    };
                    self.guarded(cmd, cx);
                    close = true;
                }
                if close {
                    keep = None;
                }
            }
        }
        self.popup = keep;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// BUG-0215: closing a tab ends its scan and its subscription, which
    /// hold the tab's state themselves.
    #[test]
    fn closing_a_tab_ends_what_runs_for_it() {
        let mut t = RedisTool::new(State::default());
        let flag: ScanFlag = Arc::new(std::sync::atomic::AtomicBool::new(true));
        t.scan_flag = Some(flag.clone());
        let (stop, mut stopped) = tokio::sync::oneshot::channel::<()>();
        t.shared.lock().pubsub_stop = Some(stop);
        let shared = t.shared.clone();
        drop(t);
        assert!(!flag.load(Ordering::Relaxed));
        assert!(shared.lock().closed);
        assert!(
            matches!(
                stopped.try_recv(),
                Err(tokio::sync::oneshot::error::TryRecvError::Closed)
            ),
            "the subscriber is told"
        );
    }

    /// BUG-0216: the rows of a tree that has not changed are the same ones.
    #[test]
    fn the_tree_is_walked_once_until_it_changes() {
        let mut t = RedisTool::new(State::default());
        t.shared.lock().tree = keytree::KeyTree::new(":");
        t.shared.lock().tree.insert("a:b", None);
        let first = t.tree_rows();
        assert!(Arc::ptr_eq(&first, &t.tree_rows()));
        t.shared.lock().tree.insert("c", None);
        let second = t.tree_rows();
        assert_eq!((first.len(), second.len()), (1, 2));
    }

    /// CR-0111: the toolbar's unlock asks first. The click allows
    /// nothing; Allow Writes on the question does; Cancel does not; and
    /// a question that named one environment is dropped when the tab's
    /// environment changes.
    #[test]
    fn the_unlock_asks_before_it_allows_writes() {
        let mut t = RedisTool::new(State::default());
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

    /// BUG-0108: a tab that connected before its environment was
    /// protected refuses its writes from the frame the environment is;
    /// Allow Writes does not survive the change, and the typed
    /// confirmation asks for the environment as it is named now.
    #[test]
    fn a_tab_open_before_its_environment_was_protected_is_guarded_too() {
        let mut t = RedisTool::new(State::default());
        assert!(!t.read_only(), "not protected yet");
        t.follow("PROD".into(), true);
        assert!(t.read_only());
        t.writes_unlocked = true;
        t.follow("PROD-SUPPORT".into(), true);
        assert!(!t.writes_unlocked, "Allow Writes named another environment");
        assert!(t.read_only());
        assert_eq!(t.env_name, "PROD-SUPPORT");
        t.follow(String::new(), false);
        assert!(!t.read_only());
    }

    /// The refusal's message takes the environment's name: sent through a
    /// bare `t()`, the toast showed the placeholder itself (BUG-0111).
    #[test]
    fn the_protected_refusal_is_always_given_its_environment() {
        for src in [include_str!("ui.rs"), include_str!("depth.rs")] {
            assert!(!src.contains(concat!("t(\"redis-refused-", "protected\")")));
            assert!(!src.contains(concat!("services.t(", "key)")));
        }
    }

    #[test]
    fn info_splits_into_its_sections() {
        let text = "# Server\r\nredis_version:7.2.4\r\nuptime_in_seconds:91\r\n\r\n# Clients\r\nconnected_clients:3\r\n";
        let s = info_sections(text);
        assert_eq!(s.len(), 2);
        assert_eq!(s[0].0, "Server");
        assert_eq!(s[0].1[0], ("redis_version".into(), "7.2.4".into()));
        assert_eq!(s[1].0, "Clients");
        assert_eq!(s[1].1.len(), 1);
        // A section with no rows is dropped rather than drawn empty.
        assert!(info_sections("# Empty\n").is_empty());
    }

    #[test]
    fn a_hash_page_becomes_field_and_value_columns() {
        let page = ValuePage::Pairs {
            items: vec![("sku:A1".into(), b"2".to_vec())],
            cursor: 0,
        };
        let (cols, rows) = page_rows(&page);
        assert_eq!(cols.len(), 2);
        assert_eq!(rows[0], vec!["sku:A1".to_string(), "2".to_string()]);
    }

    #[test]
    fn a_list_page_numbers_rows_from_where_the_page_began() {
        let page = ValuePage::Items {
            items: vec![b"a".to_vec(), b"b".to_vec()],
            cursor: 0,
            start: 200,
        };
        let (_, rows) = page_rows(&page);
        assert_eq!(rows[0][0], "200");
        assert_eq!(rows[1][0], "201");
    }

    #[test]
    fn a_stream_page_shows_its_entry_fields_on_one_row() {
        let page = ValuePage::Entries {
            items: vec![("1700-0".into(), vec![("sensor".into(), b"12".to_vec())])],
        };
        let (_, rows) = page_rows(&page);
        assert_eq!(rows[0][0], "1700-0");
        assert_eq!(rows[0][1], "sensor=12");
    }
}
