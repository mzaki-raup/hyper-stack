//! The Email activity's screens (`docs/tools/email.md` §3): the dashboard
//! on the home tab, the saved servers in the sidebar, and one tab per
//! server with its header band, toolbar, list and message column.

mod compare;
mod dashboard;
mod list;
mod message;
mod sidebar;
mod tab;
mod writes;

use hs_core::Services;
use hs_core::tool::{
    Accept, CommandDescriptor, OpenRequest, Tool, ToolCategory, ToolContext, ToolDescriptor,
    ToolFactory,
};
use hs_ui::icons::ph;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

use crate::profile::{EmailFields, ProfileError};
use crate::provider::ListQuery;
use crate::runner::{Cmd, Session};

pub static DESCRIPTOR: ToolDescriptor = ToolDescriptor {
    id: "email",
    title_key: "tool-email",
    icon: ph::ENVELOPE,
    category: ToolCategory::Infra,
    accepts: &[Accept::Connection],
};

pub struct EmailFactory;

impl ToolFactory for EmailFactory {
    fn descriptor(&self) -> &ToolDescriptor {
        &DESCRIPTOR
    }
    fn create(&self, services: &Services, restore: Option<serde_json::Value>) -> Box<dyn Tool> {
        let state: State = restore
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        let mut tool = EmailTool {
            state,
            ..Default::default()
        };
        if tool.state.conn_id.is_some() {
            tool.connect(services);
        }
        Box::new(tool)
    }
}

/// What the workspace restores: the server and whether the list is shown.
/// Never a message, a search or a secret (§6).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub conn_id: Option<String>,
    /// The list column is shown (§3.3: hideable).
    pub list: bool,
}

impl Default for State {
    fn default() -> Self {
        State {
            conn_id: None,
            list: true,
        }
    }
}

/// Downloads a Job has read, waiting for the save dialog: the suggested
/// file name and the bytes, or the failure in words.
pub type Saves = Arc<Mutex<Vec<(String, Result<Vec<u8>, String>)>>>;

/// The header band's labels, read from the locale when the tab connects:
/// `Tool::header` is not handed the services.
#[derive(Default)]
struct Labels {
    server: String,
    messages: String,
    tls: String,
    tls_off: String,
}

#[derive(Default)]
pub struct EmailTool {
    state: State,
    conn_name: String,
    kind: String,
    /// "Mailpit · 127.0.0.1:8025", the tab's subtitle.
    address: String,
    url: String,
    conn_error: Option<String>,
    waiting_for_vault: bool,
    /// The profile as connected, so an edit of it reconnects.
    fields: Option<EmailFields>,
    env_id: Option<String>,
    tls_off: bool,
    session: Option<Session>,
    list: list::ListView,
    /// The picked message, read (§4.3).
    message: Option<message::MessageView>,
    saves: Saves,
    /// The write guard (§6): the protected environment, the profile's
    /// read-only flag, and Allow Writes for this tab.
    guard: crate::guard::Guard,
    read_only: bool,
    /// A confirmation waiting for its answer.
    dialog: Option<writes::Dialog>,
    /// The open message beside another (FEAT-0241).
    comparing: Option<compare::CompareDialog>,
    /// Writes their Jobs have finished, for the toast and the re-list.
    done: writes::Done,
    /// Live (§4.5): re-list on Settings → Email's timer while the tab is
    /// shown; when it last did.
    live: bool,
    last_live: Option<std::time::Instant>,
    /// Mailpit's read-on-open note was given on this protected server.
    read_note_given: bool,
    labels: Labels,
    assistant: hs_ui::ai_assistant::AssistantPanel,
}

impl EmailTool {
    /// Open (or reopen) the tab's session from its profile. The vault and
    /// the variables are read here; the client is built on the runtime.
    fn connect(&mut self, s: &Services) {
        self.session = None;
        self.conn_error = None;
        self.waiting_for_vault = false;
        self.list = list::ListView::default();
        self.message = None;
        self.labels = Labels {
            server: s.t("email-header-server"),
            messages: s.t("email-header-messages"),
            tls: s.t("email-header-tls"),
            tls_off: s.t("email-header-tls-off"),
        };
        let Some(id) = self.state.conn_id.clone() else {
            return;
        };
        let (kind, fields, env_id, name, read_only) = {
            let conns = s.connections.read();
            let Some(c) = conns.by_id(&id) else {
                self.conn_error = Some(s.t("email-no-profile"));
                return;
            };
            (
                c.kind.clone(),
                EmailFields::from_table(&c.kind, &c.fields),
                c.environment.clone(),
                c.name.clone(),
                c.read_only,
            )
        };
        // A reconnect is read-only again (§6).
        self.read_only = read_only;
        self.guard = crate::guard::Guard {
            protected: protected_env(s, env_id.as_deref()),
            profile_read_only: read_only,
            unlocked: false,
        };
        self.dialog = None;
        self.comparing = None;
        self.read_note_given = false;
        self.conn_name = name;
        self.kind = kind.clone();
        self.address = fields.label_for(&kind);
        self.url = fields.url.clone();
        self.env_id = env_id.clone();
        self.fields = Some(fields.clone());
        self.tls_off = !fields.tls_verify;
        let lookup = {
            let envs = s.environments.read().clone();
            move |v: &str| envs.substitute(v, env_id.as_deref(), &[])
        };
        let cfg = match fields.resolve(&kind, s.secrets.as_ref(), &lookup) {
            Ok(c) => c,
            Err(e) => {
                self.waiting_for_vault =
                    e == ProfileError::Auth(hs_core::service_auth::AuthError::VaultLocked);
                self.conn_error = Some(match e {
                    ProfileError::Auth(hs_core::service_auth::AuthError::VaultLocked) => {
                        s.t("email-vault-locked")
                    }
                    ProfileError::MissingVariables(v) => s
                        .i18n
                        .t_args("email-missing-vars", &[("names", &v.join(", "))]),
                    other => other.to_string(),
                });
                return;
            }
        };
        tracing::info!("email: connecting tab {id}");
        let session = Session::spawn(&s.runtime, cfg);
        self.list.caps = session.caps();
        self.list.product = hs_core::connections::kind_label(&kind).to_string();
        self.list.server = crate::profile::short(&self.url).to_string();
        let page = u64::from(s.settings.read().email.page_size.clamp(10, 500));
        self.list.ask(
            &session,
            ListQuery {
                start: 0,
                limit: page,
                search: String::new(),
                mailbox: String::new(),
            },
        );
        self.session = Some(session);
    }

    /// Take what the session has answered since the last frame.
    fn drain(&mut self, cx: &mut ToolContext, ctx: &egui::Context) {
        let s = cx.services;
        // A download read by its Job: now the save dialog.
        match hs_core::download::saved("email-save") {
            Some(Ok(path)) => cx.toast(
                hs_core::tool::ToastLevel::Success,
                s.i18n
                    .t_args("email-saved-to", &[("path", &path.display().to_string())]),
            ),
            Some(Err(e)) => cx.toast(hs_core::tool::ToastLevel::Error, e),
            None => {}
        }
        // One dialog at a time: the next download asks when this one's
        // has answered (BUG-0098).
        let next = {
            let mut saves = self.saves.lock();
            (!saves.is_empty() && !hs_core::file_dialog::is_open()).then(|| saves.remove(0))
        };
        match next {
            Some((name, Ok(bytes))) => {
                hs_core::download::save_bytes("email-save", &name, bytes);
            }
            Some((_, Err(e))) => cx.toast(hs_core::tool::ToastLevel::Error, e),
            None => {}
        }
        let Some(session) = &self.session else {
            return;
        };
        if let Some((q, r)) = session.take_listing() {
            self.list.accept(q, r);
        }
        if let Some((id, r)) = session.take_message() {
            // Mailpit marks a message read when it is read (§4.3).
            // Opening a message marks it read where the server keeps the
            // flag (§4.3): Mailpit does it on the read; smtp4dev and
            // Inbucket are sent it - a write, so only where the guard lets
            // writes through.
            let flag = session.caps().read_flag;
            let unread = self.list.is_unread(&id);
            if r.is_ok() && flag.shown() {
                match flag {
                    crate::provider::ReadFlag::ReadAndUnread => self.list.mark_read(&id),
                    _ if unread && self.guard.refusal().is_none() => {
                        writes::mark_read_on_open(self, s, &id);
                        self.list.mark_read(&id);
                    }
                    _ => {}
                }
            }
            if let Some(m) = &mut self.message {
                m.accept(&id, r, &s.i18n);
            }
        }
        if let Some((id, r)) = session.take_raw()
            && let Some(m) = &mut self.message
        {
            m.accept_raw(&id, r);
        }
        if let Some(((id, part), r)) = session.take_part()
            && let Some(m) = &mut self.message
        {
            m.accept_part(ctx, &id, &part, r);
        }
        if let Some(id) = &self.state.conn_id {
            let info = session.info();
            let figure = match self.list.counts() {
                Some((total, unread)) => (Some(total), unread),
                None => (info.messages, info.unread),
            };
            dashboard::FIGURES.lock().insert(id.clone(), figure);
        }
    }
}

impl Tool for EmailTool {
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
        if self.conn_name.is_empty() {
            std::borrow::Cow::Borrowed("Email")
        } else {
            std::borrow::Cow::Borrowed(&self.conn_name)
        }
    }

    fn subtitle(&self) -> Option<String> {
        Some(self.address.clone()).filter(|s| !s.is_empty())
    }

    fn current_connection(&self) -> Option<&str> {
        self.state.conn_id.as_deref()
    }

    fn current_uri(&self) -> Option<String> {
        self.state.conn_id.as_ref().map(|id| format!("email:{id}"))
    }

    fn header(&self) -> Option<hs_core::tool::ToolHeader> {
        if self.conn_name.is_empty() {
            return None;
        }
        let info = self.session.as_ref().map(|s| s.info()).unwrap_or_default();
        let product = if info.product.is_empty() {
            hs_core::connections::kind_label(&self.kind).to_string()
        } else {
            info.label()
        };
        let count = self
            .list
            .counts()
            .map(|(total, _)| total)
            .or(info.messages)
            .map(|n| n.to_string())
            .unwrap_or_default();
        let mut h = hs_ui::icons::conn_icon(&self.kind, "")
            .header(self.conn_name.clone())
            .plain(product)
            .fact(
                self.labels.server.clone(),
                crate::profile::short(&self.url).to_string(),
            )
            .fact(self.labels.messages.clone(), count);
        if self.tls_off {
            h = h.fact(self.labels.tls.clone(), self.labels.tls_off.clone());
        }
        Some(h)
    }

    fn tab_icon(&self) -> Option<&'static str> {
        (!self.kind.is_empty()).then(|| hs_ui::icons::connection_icon(&self.kind, ""))
    }

    fn tab_icon_uri(&self) -> Option<String> {
        self.tab_icon()?;
        hs_ui::icons::conn_icon(&self.kind, "").uri()
    }

    fn tab_icon_colour(&self) -> Option<egui::Color32> {
        self.tab_icon()?;
        hs_ui::icons::conn_icon(&self.kind, "").brand()
    }

    fn draws_toolbar(&self) -> bool {
        true
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        if !cx.is_home && self.state.conn_id.is_some() {
            tab::toolbar(self, ui, cx);
        }
        let s = cx.services;
        let theme = hs_ui::theme::Theme::from_settings(&s.settings.read().appearance);
        hs_ui::toolbar::hard_right(ui, |ui| {
            if hs_ui::toolbar::btn(ui, &theme, ph::SPARKLE, &s.t("ai-assistant"))
                .on_hover_text(s.t("ai-shared-button-tip"))
                .clicked()
            {
                self.assistant.toggle("Email");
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
        tab::commands()
    }

    fn run_command(&mut self, id: &str, cx: &mut ToolContext) -> bool {
        tab::run_command(self, id, cx)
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
                    c.environment != self.env_id
                        || c.read_only != self.read_only
                        || self.fields.as_ref()
                            != Some(&EmailFields::from_table(&c.kind, &c.fields))
                };
                // An edit of the profile (its address or credential) or of
                // its environment reaches an open tab at once.
                if changed {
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
                let ours = cx
                    .services
                    .connections
                    .read()
                    .by_id(&id)
                    .is_some_and(|c| hs_core::connections::is_email_kind(&c.kind));
                if !ours {
                    return false;
                }
                if self.state.conn_id.as_deref() == Some(id.as_str()) {
                    return true;
                }
                self.state = State {
                    conn_id: Some(id),
                    ..Default::default()
                };
                self.connect(cx.services);
                true
            }
            _ => false,
        }
    }

    fn sidebar(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) -> bool {
        sidebar::show(self, ui, cx)
    }

    fn ui(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        if cx.is_home {
            dashboard::show(ui, cx);
            return;
        }
        // Before anything is offered or sent: the environment may have
        // become protected since the tab connected (BUG-0106).
        self.guard
            .follow(protected_env(cx.services, self.env_id.as_deref()));
        self.drain(cx, ui.ctx());
        writes::drain(self, cx);
        writes::live(self, ui.ctx(), cx.services);
        writes::dialogs(self, ui.ctx(), cx);
        if let Some(c) = &mut self.comparing {
            let s = cx.services;
            let theme = hs_ui::theme::Theme::from_settings(&s.settings.read().appearance);
            let provider = self.session.as_ref().and_then(Session::provider);
            let names = [self.list.product.as_str(), self.list.server.as_str()];
            if !c.show(ui.ctx(), s, &theme, provider, names) {
                self.comparing = None;
            }
        }
        let (mut content, assistant_rect) =
            hs_ui::ai_assistant::split_for_assistant(ui, self.assistant.open);
        tab::body(self, &mut content, cx);
        tab::assistant_column(self, ui, assistant_rect, cx);
    }
}

/// The protected environment the server belongs to, if it does: its own,
/// else the active one, as the other activities' guards read it.
fn protected_env(s: &Services, env_id: Option<&str>) -> Option<String> {
    let envs = s.environments.read();
    let env = env_id
        .or(envs.active.as_deref())
        .and_then(|e| envs.by_id(e));
    env.filter(|e| e.protected).map(|e| e.name.clone())
}

/// Ask the session for a page; `true` once it is queued.
fn send_list(session: &Session, q: ListQuery) -> bool {
    session.send(Cmd::List(q))
}
