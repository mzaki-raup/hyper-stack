//! A Hop Server's tab (`docs/tools/etl.md` §4.9.3 - §4.9.5): the toolbar,
//! the server's figures, its pipelines and workflows in one table, and the
//! picked run beside it with its transforms and its log. Run and Stop are
//! Jobs; both ask the tab's guard before they are offered and again before
//! they are sent.

use std::collections::HashMap;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use chrono::{DateTime, Local, Utc};
use hs_core::Services;
use hs_core::loglevel::level_span;
use hs_core::tool::{Action, CommandDescriptor, ToastLevel, ToolContext};
use hs_ui::dashboard as dash;
use hs_ui::dialog::{self, DialogResult};
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::kv_editor::{KvEditor, KvRow};
use hs_ui::loglevel::Span;
use hs_ui::table::{ColumnSpec, DataTable, TableState};
use hs_ui::theme::Theme;
use parking_lot::Mutex;

use crate::hopfile::Kind;
use crate::server::client::{LOG_LEVELS, RunRequest, run_name};
use crate::server::guard::{Guard, Verb, Why, production_hop_environment};
use crate::server::model::{Run, ServerStatus, State};
use crate::server::profile::{HopFields, ProfileError, short};
use crate::server::session::{Detail, Note, Session};

/// The tallest the transforms or actions table grows before it scrolls.
const PARTS_MAX: f32 = 220.0;
/// The least height of the log's well.
const LOG_MIN: f32 = 240.0;
/// Auto-Refresh's interval (§4.9.3).
const AUTO_EVERY: Duration = Duration::from_secs(5);

/// A run handed over from a project tab's Run on Server…, by the server's
/// connection id: the server's tab takes it on its next frame.
pub(crate) static HANDED: LazyLock<Mutex<HashMap<String, RunDialog>>> =
    LazyLock::new(Default::default);

/// What a request to open the server `id` answers to.
pub fn server_uri(id: &str) -> String {
    format!("etl://server/{id}")
}

/// The mark a Hop Server wears: its sidebar row, its tab and its header.
pub(crate) fn mark() -> hs_ui::icons::ConnIcon {
    hs_ui::icons::conn_icon(crate::server::profile::KIND, "")
}

/// The Run dialog's fields (§4.9.4).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RunDialog {
    pub kind: Kind,
    pub file: String,
    pub run_config: String,
    pub level: String,
    pub params: Vec<KvRow>,
    /// A project's own run configurations (pipeline, workflow), when the
    /// dialog was opened from its tab; the server's otherwise.
    pub configs: Option<(Vec<String>, Vec<String>)>,
}

impl Default for RunDialog {
    fn default() -> Self {
        RunDialog {
            kind: Kind::Pipeline,
            file: String::new(),
            run_config: "local".into(),
            level: "Basic".into(),
            params: Vec::new(),
            configs: None,
        }
    }
}

impl RunDialog {
    pub fn request(&self) -> RunRequest {
        RunRequest {
            kind: self.kind,
            file: self.file.trim().to_string(),
            run_config: self.run_config.trim().to_string(),
            level: self.level.clone(),
            params: self
                .params
                .iter()
                .filter(|p| p.enabled)
                .map(|p| (p.key.clone(), p.value.clone()))
                .collect(),
        }
    }
}

/// How the Run dialog ended this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DialogEnd {
    Open,
    Run,
    Cancel,
}

fn kind_word(s: &Services, kind: Kind) -> String {
    s.t(match kind {
        Kind::Pipeline => "etl-server-kind-pipeline",
        Kind::Workflow => "etl-server-kind-workflow",
    })
}

/// The Run dialog, for a server's tab and for a project's Run on Server….
/// `servers` is the Server dropdown (saved servers and the chosen id) a
/// project tab shows; `why_not` is the guard's refusal, which disables Run.
pub(crate) fn run_dialog(
    ctx: &egui::Context,
    theme: &Theme,
    s: &Services,
    d: &mut RunDialog,
    server_configs: (&[String], &[String]),
    servers: Option<(&[(String, String)], &mut String)>,
    why_not: Option<&str>,
) -> DialogEnd {
    let mut end = DialogEnd::Open;
    let modal = egui::Modal::new(egui::Id::new("etl-server-run")).show(ctx, |ui| {
        ui.set_width(600.0);
        ui.heading(s.t("etl-server-run-title"));
        ui.add_space(form::ROW_GAP);
        form::field_grid(ui, "etl-server-run-grid", |ui| {
            if let Some((list, chosen)) = servers {
                form::label(ui, &s.t("etl-server-run-server"));
                let name = list
                    .iter()
                    .find(|(id, _)| id == chosen)
                    .map(|(_, n)| n.as_str())
                    .unwrap_or_default();
                // The server's own mark, in the box and on every row
                // (CR-0081).
                let grown = hs_ui::form::growing_combo(ui, egui::Id::new("etl-server-run-server"))
                    .width(form::FIELD_MIN_WIDTH);
                form::mark_combo(ui, grown, form::Mark::conn(mark(), theme), name, |ui| {
                    for (id, n) in list {
                        if form::mark_selectable(
                            ui,
                            id == chosen,
                            form::Mark::conn(mark(), theme),
                            n.as_str(),
                        )
                        .clicked()
                        {
                            *chosen = id.clone();
                        }
                    }
                });
                ui.end_row();
            }
            form::label(ui, &s.t("etl-server-run-kind"));
            // Each kind wears the picture its files wear in the project
            // tree (CR-0114).
            let material = s.settings.read().appearance.material_icons("etl");
            form::mark_combo(
                ui,
                egui::ComboBox::from_id_salt("etl-server-run-kind").width(form::FIELD_MIN_WIDTH),
                super::file_art(d.kind, material, theme).mark(),
                kind_word(s, d.kind),
                |ui| {
                    for k in [Kind::Pipeline, Kind::Workflow] {
                        let mark = super::file_art(k, material, theme).mark();
                        form::mark_selectable_value(ui, &mut d.kind, k, mark, kind_word(s, k));
                    }
                },
            );
            ui.end_row();
            form::label(ui, &s.t("etl-server-run-file"));
            if form::text_field(ui, &mut d.file, "transforms/add-constants.hpl").changed()
                && let Some(k) = Kind::of(d.file.trim())
            {
                // The extension says which call runs it.
                d.kind = k;
            }
            ui.end_row();
            form::row_hint(ui, theme, &s.t("etl-server-run-file-hint"));
            form::label(ui, &s.t("etl-server-run-config"));
            let (pipeline, workflow) = match &d.configs {
                Some((p, w)) => (p.as_slice(), w.as_slice()),
                None => server_configs,
            };
            let options = match d.kind {
                Kind::Pipeline => pipeline,
                Kind::Workflow => workflow,
            };
            form::pick_field(ui, theme, &mut d.run_config, options, "local");
            ui.end_row();
            form::label(ui, &s.t("etl-server-run-level"));
            egui::ComboBox::from_id_salt("etl-server-run-level")
                .width(form::FIELD_MIN_WIDTH)
                .selected_text(d.level.clone())
                .show_ui(ui, |ui| {
                    for l in LOG_LEVELS {
                        if form::selectable_label(ui, d.level == *l, *l).clicked() {
                            d.level = (*l).to_string();
                        }
                    }
                });
            ui.end_row();
        });
        ui.add_space(form::ROW_GAP);
        form::subsection(ui, theme, &s.t("etl-server-run-params"));
        ui.add_space(form::ROW_GAP);
        KvEditor {
            theme,
            key_hint: &s.t("etl-server-run-param-name"),
            value_hint: &s.t("etl-server-run-param-value"),
            add_label: &s.t("etl-server-run-param-add"),
            allow_secret: false,
        }
        .show(ui, &mut d.params);
        if let Some(why) = why_not {
            ui.add_space(form::ROW_GAP);
            form::note(ui, theme, ph::LOCK, why);
        }
        ui.add_space(form::ROW_GAP);
        hs_ui::dialog::button_row(ui, |ui| {
            let ready = why_not.is_none() && !d.file.trim().is_empty();
            ui.add_enabled_ui(ready, |ui| {
                if form::primary_button(
                    ui,
                    theme,
                    &format!("{} {}", ph::PLAY, s.t("etl-server-run-go")),
                )
                .clicked()
                {
                    end = DialogEnd::Run;
                }
            });
            ui.add_space(form::BUTTON_GAP);
            if form::button(ui, theme, ph::X, &s.t("cancel")).clicked() {
                end = DialogEnd::Cancel;
            }
        });
    });
    if modal.should_close() && end == DialogEnd::Open {
        end = DialogEnd::Cancel;
    }
    end
}

/// The protected environment a connection belongs to, by its own
/// environment or, with none, the active one.
pub(crate) fn protected_env(s: &Services, env_id: Option<&str>) -> Option<String> {
    let envs = s.environments.read();
    let env = env_id
        .or(envs.active.as_deref())
        .and_then(|e| envs.by_id(e));
    env.filter(|e| e.protected).map(|e| e.name.clone())
}

/// The guard a server's tab starts with, from its profile.
pub(crate) fn guard_for(
    s: &Services,
    env_id: Option<&str>,
    f: &HopFields,
    read_only: bool,
) -> Guard {
    Guard {
        protected: protected_env(s, env_id),
        hop_environment: production_hop_environment(&f.hop_environment),
        profile_read_only: read_only,
        unlocked: false,
    }
}

fn when(t: Option<DateTime<Utc>>) -> String {
    t.map(|t| {
        t.with_timezone(&Local)
            .format("%Y-%m-%d %H:%M:%S")
            .to_string()
    })
    .unwrap_or_default()
}

fn bytes(n: u64) -> String {
    const MB: f64 = 1024.0 * 1024.0;
    let mb = n as f64 / MB;
    if mb >= 1024.0 {
        format!("{:.1} GB", mb / 1024.0)
    } else {
        format!("{mb:.0} MB")
    }
}

fn uptime(ms: u64) -> String {
    let minutes = ms / 60_000;
    let (d, h, m) = (minutes / 1440, minutes % 1440 / 60, minutes % 60);
    if d > 0 {
        format!("{d} d {h} h")
    } else if h > 0 {
        format!("{h} h {m} min")
    } else {
        format!("{m} min")
    }
}

fn state_colour(theme: &Theme, state: State) -> Option<egui::Color32> {
    match state {
        State::Failed => Some(theme.error),
        State::Stopped | State::Paused => Some(theme.warning),
        State::Running | State::Waiting => Some(theme.accent),
        State::Finished | State::Unknown => None,
    }
}

/// The figures under the header, as they are shown.
#[derive(Default)]
struct Facts {
    status: String,
    uptime: String,
    memory: String,
    memory_label: String,
    load_label: String,
    load: String,
    threads: String,
    os: String,
}

pub(crate) struct ServerView {
    pub conn_id: String,
    pub name: String,
    pub address: String,
    env_id: Option<String>,
    fields: HopFields,
    read_only: bool,
    pub guard: Guard,
    session: Option<Session>,
    conn_error: Option<String>,
    waiting_for_vault: bool,
    auto: bool,
    last_refresh: Instant,
    runs: Vec<Run>,
    rows: Vec<Vec<String>>,
    rows_for: u64,
    table: TableState,
    facts: Facts,
    json_api: Option<bool>,
    configs: (Vec<String>, Vec<String>),
    picked: Option<(Kind, String)>,
    detail_for: Option<(String, u64)>,
    detail_run: Option<Run>,
    detail_error: Option<String>,
    part_rows: Vec<Vec<String>>,
    parts_table: TableState,
    log: Vec<(String, Option<Span>)>,
    log_dropped: u64,
    follow: bool,
    dialog: Option<RunDialog>,
    confirm_unlock: bool,
    confirm_stop: Option<Run>,
}

impl ServerView {
    /// A tab for the saved server `id`, connecting.
    pub fn open(s: &Services, id: &str) -> ServerView {
        let mut view = ServerView {
            conn_id: id.to_string(),
            name: String::new(),
            address: String::new(),
            env_id: None,
            fields: HopFields::default(),
            read_only: false,
            guard: Guard::default(),
            session: None,
            conn_error: None,
            waiting_for_vault: false,
            auto: true,
            last_refresh: Instant::now(),
            runs: Vec::new(),
            rows: Vec::new(),
            rows_for: 0,
            table: TableState::default(),
            facts: Facts::default(),
            json_api: None,
            configs: Default::default(),
            picked: None,
            detail_for: None,
            detail_run: None,
            detail_error: None,
            part_rows: Vec::new(),
            parts_table: TableState::default(),
            log: Vec::new(),
            log_dropped: 0,
            follow: true,
            dialog: None,
            confirm_unlock: false,
            confirm_stop: None,
        };
        view.connect(s);
        view
    }

    /// Open (or reopen) the session from the profile. The vault and the
    /// variables are read here; the client is built on the runtime. A
    /// reconnect is guarded again (§4.9.5).
    pub fn connect(&mut self, s: &Services) {
        self.session = None;
        self.conn_error = None;
        self.waiting_for_vault = false;
        self.rows_for = 0;
        self.runs.clear();
        self.rows.clear();
        self.json_api = None;
        self.unpick();
        let profile = s.connections.read().by_id(&self.conn_id).cloned();
        let Some(c) = profile else {
            self.conn_error = Some(s.t("etl-server-no-profile"));
            return;
        };
        self.fields = HopFields::from_table(&c.fields);
        self.name = c.name.clone();
        self.address = short(&self.fields.url);
        self.env_id = c.environment.clone();
        self.read_only = c.read_only;
        self.guard = guard_for(s, self.env_id.as_deref(), &self.fields, c.read_only);
        let env_id = self.env_id.clone();
        let lookup = {
            let envs = s.environments.read().clone();
            move |v: &str| envs.substitute(v, env_id.as_deref(), &[])
        };
        match self.fields.resolve(s.secrets.as_ref(), &lookup) {
            Ok(cfg) => {
                tracing::info!("etl: connecting server tab {}", self.conn_id);
                self.session = Some(Session::connect(&s.runtime, cfg));
                self.last_refresh = Instant::now();
            }
            Err(e) => {
                let locked = ProfileError::Auth(hs_core::service_auth::AuthError::VaultLocked);
                self.waiting_for_vault = e == locked;
                self.conn_error = Some(match e {
                    e if e == locked => s.t("etl-server-vault-locked"),
                    ProfileError::MissingVariables(v) => s
                        .i18n
                        .t_args("etl-server-missing-vars", &[("names", &v.join(", "))]),
                    other => other.to_string(),
                });
            }
        }
    }

    fn unpick(&mut self) {
        self.picked = None;
        self.table.selected = None;
        self.detail_for = None;
        self.detail_run = None;
        self.detail_error = None;
        self.part_rows.clear();
        self.log.clear();
        self.log_dropped = 0;
        if let Some(session) = &self.session {
            session.unpick();
        }
    }

    fn pick(&mut self, kind: Kind, id: &str, name: &str) {
        if self.picked.as_ref() == Some(&(kind, id.to_string())) {
            return;
        }
        self.unpick();
        self.picked = Some((kind, id.to_string()));
        self.table.selected = self.runs.iter().position(|r| r.kind == kind && r.id == id);
        self.follow = true;
        if let Some(session) = &self.session {
            session.pick(kind, id, name);
        }
    }

    /// The picked run as the server last listed it.
    fn picked_run(&self) -> Option<&Run> {
        let (kind, id) = self.picked.as_ref()?;
        self.runs
            .iter()
            .find(|r| r.kind == *kind && r.id == *id)
            .or(self.detail_run.as_ref())
    }

    pub fn header(&self) -> Option<hs_core::tool::ToolHeader> {
        if self.name.is_empty() {
            return None;
        }
        let mut h = mark()
            .header(self.name.clone())
            .plain("Hop Server".to_string())
            .fact("Address", self.address.clone());
        if !self.fields.hop_environment.trim().is_empty() {
            h = h.fact(
                "Hop Environment",
                self.fields.hop_environment.trim().to_string(),
            );
        }
        if !self.fields.tls_verify {
            h = h.fact("TLS", "Not verified".to_string());
        }
        if !self.facts.os.is_empty() {
            h = h.fact("System", self.facts.os.clone());
        }
        Some(h)
    }

    pub fn on_event(&mut self, ev: &hs_core::events::Event, cx: &mut ToolContext) {
        match ev {
            hs_core::events::Event::ConnectionsChanged => {
                let changed = {
                    let conns = cx.services.connections.read();
                    let Some(c) = conns.by_id(&self.conn_id) else {
                        return;
                    };
                    self.name = c.name.clone();
                    c.environment != self.env_id
                        || c.read_only != self.read_only
                        || HopFields::from_table(&c.fields) != self.fields
                };
                // An edit of the profile reaches an open tab at once.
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

    /// Take what the session answered since the last frame: the rows are
    /// rebuilt when an answer arrived, not per frame.
    fn sync(&mut self, s: &Services, cx: &mut ToolContext) -> (bool, Option<String>, bool) {
        let Some(session) = self.session.clone() else {
            return (false, None, false);
        };
        let mut select = None;
        let mut notes = Vec::new();
        let (loading, error, has_status) = {
            let mut sh = session.shared.lock();
            if sh.status_version != self.rows_for
                && let Some(status) = &sh.status
            {
                self.take_status(s, status);
                self.rows_for = sh.status_version;
            }
            if self.json_api != sh.json_api {
                self.json_api = sh.json_api;
                self.configs = (sh.pipeline_configs.clone(), sh.workflow_configs.clone());
            }
            if let Some(d) = &sh.detail {
                self.take_detail(d);
            }
            select = sh.select.take().or(select);
            notes.append(&mut sh.notes);
            (
                sh.loading,
                sh.error.as_ref().map(ToString::to_string),
                sh.status.is_some(),
            )
        };
        if let Some((kind, id, name)) = select {
            self.pick(kind, &id, &name);
        }
        for note in notes {
            let (level, text) = match note {
                Note::RunEnded { name, ok: true, .. } => (
                    ToastLevel::Success,
                    s.i18n.t_args("etl-server-note-ended", &[("name", &name)]),
                ),
                Note::RunEnded { name, message, .. } => (
                    ToastLevel::Error,
                    s.i18n.t_args(
                        "etl-server-note-failed",
                        &[("name", &name), ("message", &message)],
                    ),
                ),
                Note::Stopped(name) => (
                    ToastLevel::Success,
                    s.i18n.t_args("etl-server-note-stopped", &[("name", &name)]),
                ),
                Note::StopRefused(message) => (
                    ToastLevel::Error,
                    s.i18n
                        .t_args("etl-server-note-stop-refused", &[("message", &message)]),
                ),
                Note::NothingToStop(name) => (
                    ToastLevel::Warning,
                    s.i18n
                        .t_args("etl-server-note-nothing-to-stop", &[("name", &name)]),
                ),
                Note::StillRunning(name) => (
                    ToastLevel::Warning,
                    s.i18n
                        .t_args("etl-server-note-still-running", &[("name", &name)]),
                ),
                Note::Failed(message) => (ToastLevel::Error, hs_core::fmt::sentence(&message)),
            };
            cx.toast(level, text);
        }
        (loading, error, has_status)
    }

    fn take_status(&mut self, s: &Services, status: &ServerStatus) {
        self.runs = status.runs.clone();
        self.rows = self
            .runs
            .iter()
            .map(|r| {
                vec![
                    kind_word(s, r.kind),
                    r.name.clone(),
                    r.status.clone(),
                    when(r.started),
                    when(r.ended),
                    r.errors.to_string(),
                ]
            })
            .collect();
        self.table.selected = self.picked.as_ref().and_then(|(kind, id)| {
            self.runs
                .iter()
                .position(|r| r.kind == *kind && r.id == *id)
        });
        let dash = || "—".to_string();
        self.facts = Facts {
            status: status.status.clone(),
            uptime: status.uptime_ms.map(uptime).unwrap_or_else(dash),
            memory: status.memory_free.map(bytes).unwrap_or_else(dash),
            memory_label: match status.memory_total {
                Some(total) => s
                    .i18n
                    .t_args("etl-server-fact-memory-of", &[("total", &bytes(total))]),
                None => s.t("etl-server-fact-memory"),
            },
            load_label: match status.cpu_cores {
                Some(cores) => s
                    .i18n
                    .t_args("etl-server-fact-load-of", &[("cores", &cores.to_string())]),
                None => s.t("etl-server-fact-load"),
            },
            load: status
                .load_avg
                .map(|l| format!("{l:.2}"))
                .unwrap_or_else(dash),
            threads: status.threads.map(|n| n.to_string()).unwrap_or_else(dash),
            os: status.os.clone(),
        };
    }

    fn take_detail(&mut self, d: &Detail) {
        if self.picked.as_ref() != Some(&(d.kind, d.id.clone())) {
            return;
        }
        let key = (d.id.clone(), d.version);
        if self.detail_for.as_ref() == Some(&key) {
            return;
        }
        self.detail_for = Some(key);
        self.detail_run = d.run.clone();
        self.detail_error = d.error.as_ref().map(ToString::to_string);
        self.part_rows = d
            .parts
            .iter()
            .map(|p| match d.kind {
                Kind::Pipeline => vec![
                    p.name.clone(),
                    p.copy.clone(),
                    p.read.to_string(),
                    p.written.to_string(),
                    p.input.to_string(),
                    p.output.to_string(),
                    p.updated.to_string(),
                    p.rejected.to_string(),
                    p.errors.to_string(),
                    p.status.clone(),
                    p.seconds.clone(),
                    p.speed.clone(),
                ],
                Kind::Workflow => vec![
                    p.name.clone(),
                    p.status.clone(),
                    p.read.to_string(),
                    p.written.to_string(),
                    p.input.to_string(),
                    p.output.to_string(),
                    p.updated.to_string(),
                    p.rejected.to_string(),
                    p.errors.to_string(),
                ],
            })
            .collect();
        // Only the lines that arrived are laid out; the ones the session
        // dropped at its cap are dropped here too.
        if d.log.dropped > self.log_dropped {
            let cut = ((d.log.dropped - self.log_dropped) as usize).min(self.log.len());
            self.log.drain(..cut);
            self.log_dropped = d.log.dropped;
        }
        let held = self.log.len().min(d.log.lines.len());
        for line in &d.log.lines[held..] {
            self.log.push((line.clone(), level_span(line)));
        }
    }

    /// The main toolbar (§4.9.3).
    pub fn toolbar(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        let s = cx.services;
        let theme = Theme::from_settings(&s.settings.read().appearance);
        let connected = self.session.is_some();
        if hs_ui::toolbar::btn_enabled(
            ui,
            &theme,
            connected,
            ph::ARROWS_CLOCKWISE,
            &s.t("etl-refresh"),
        )
        .on_hover_text(s.t("etl-server-refresh-tip"))
        .clicked()
        {
            self.run_command("etl.server.refresh", cx);
        }
        hs_ui::toolbar::toggle(
            ui,
            &theme,
            &mut self.auto,
            ph::TIMER,
            &s.t("etl-server-auto"),
        )
        .on_hover_text(s.t("etl-server-auto-tip"));
        let run_why = self.guard.why_not(Verb::Run, None);
        let run = hs_ui::toolbar::btn_enabled(
            ui,
            &theme,
            connected && run_why.is_none(),
            ph::PLAY,
            &s.t("etl-server-run"),
        );
        let run = match &run_why {
            Some(why) => run.on_disabled_hover_text(why.sentence(&s.i18n)),
            None => run.on_hover_text(s.t("etl-server-run-tip")),
        };
        if run.clicked() {
            self.run_command("etl.server.run", cx);
        }
        let stop_why = self
            .guard
            .why_not(Verb::Stop, self.picked_run().map(|r| r.state.ended()));
        let stop = hs_ui::toolbar::btn_enabled(
            ui,
            &theme,
            connected && stop_why.is_none(),
            ph::STOP,
            &s.t("etl-server-stop"),
        );
        let stop = match &stop_why {
            Some(why) => stop.on_disabled_hover_text(why.sentence(&s.i18n)),
            None => stop.on_hover_text(s.t("etl-server-stop-tip")),
        };
        if stop.clicked() {
            self.run_command("etl.server.stop", cx);
        }
        if self.guard.can_unlock()
            && hs_ui::toolbar::btn(ui, &theme, ph::LOCK_OPEN, &s.t("etl-server-allow-writes"))
                .on_hover_text(s.t("etl-server-allow-writes-tip"))
                .clicked()
        {
            self.confirm_unlock = true;
        }
    }

    pub fn run_command(&mut self, id: &str, cx: &mut ToolContext) -> bool {
        let s = cx.services;
        match id {
            "etl.server.refresh" | "etl.refresh" | "run.alt" => {
                match &self.session {
                    Some(session) => session.refresh(),
                    None => self.connect(s),
                }
                self.last_refresh = Instant::now();
                true
            }
            "etl.server.auto" => {
                self.auto = !self.auto;
                true
            }
            "etl.server.run" => {
                match self.guard.why_not(Verb::Run, None) {
                    Some(why) => self.refused("run", "", why.sentence(&s.i18n), cx),
                    None if self.session.is_some() => self.dialog = Some(RunDialog::default()),
                    None => {}
                }
                true
            }
            "etl.server.stop" => {
                let picked = self.picked_run().cloned();
                match self
                    .guard
                    .why_not(Verb::Stop, picked.as_ref().map(|r| r.state.ended()))
                {
                    Some(why @ (Why::NothingPicked | Why::Ended)) => {
                        cx.toast(ToastLevel::Warning, why.sentence(&s.i18n))
                    }
                    Some(why) => {
                        let name = picked.map(|r| r.name).unwrap_or_default();
                        self.refused("stop", &name, why.sentence(&s.i18n), cx);
                    }
                    None => self.confirm_stop = picked,
                }
                true
            }
            _ => false,
        }
    }

    /// What this tab's writes are recorded with (docs/06, the audit log).
    fn audit(&self, s: &Services) -> hs_core::audit::Scope {
        s.audit_scope("etl", &self.conn_id)
    }

    /// Say why a run verb is refused here, and record that it was.
    fn refused(&self, verb: &str, target: &str, why: String, cx: &mut ToolContext) {
        self.audit(cx.services).refused(verb, target, "", &why);
        cx.toast(ToastLevel::Warning, why);
    }

    /// Send a run: the guard is asked again here, whatever the dialog
    /// showed when it was opened.
    fn start(&mut self, d: &RunDialog, cx: &mut ToolContext) -> bool {
        let s = cx.services;
        if let Some(why) = self.guard.why_not(Verb::Run, None) {
            self.refused("run", &d.request().file, why.sentence(&s.i18n), cx);
            return false;
        }
        let Some(session) = &self.session else {
            return false;
        };
        let request = d.request();
        let name = run_name(&request.file);
        let title = s.i18n.t_args(
            "etl-server-job-run",
            &[("name", &name), ("server", &self.name)],
        );
        session.run(&s.jobs, request, title, self.audit(s));
        cx.toast(
            ToastLevel::Info,
            s.i18n.t_args("etl-server-note-started", &[("name", &name)]),
        );
        true
    }

    fn dialogs(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext, theme: &Theme) {
        let s = cx.services;
        // A run handed over from a project's tab: sent at once when the
        // guard allows it, shown in the dialog with the reason otherwise.
        if self.session.is_some()
            && let Some(handed) = HANDED.lock().remove(&self.conn_id)
            && !self.start(&handed, cx)
        {
            self.dialog = Some(handed);
        }
        if let Some(mut d) = self.dialog.take() {
            let why = self
                .guard
                .why_not(Verb::Run, None)
                .map(|w| w.sentence(&s.i18n));
            let configs = (self.configs.0.as_slice(), self.configs.1.as_slice());
            match run_dialog(ui.ctx(), theme, s, &mut d, configs, None, why.as_deref()) {
                DialogEnd::Open => self.dialog = Some(d),
                DialogEnd::Run => {
                    if !self.start(&d, cx) {
                        self.dialog = Some(d);
                    }
                }
                DialogEnd::Cancel => {}
            }
        }
        if self.confirm_unlock {
            let body = match (&self.guard.protected, &self.guard.hop_environment) {
                (Some(env), _) => s
                    .i18n
                    .t_args("etl-server-allow-writes-body", &[("env", env)]),
                (None, Some(env)) => s
                    .i18n
                    .t_args("etl-server-allow-writes-body-hop", &[("env", env)]),
                (None, None) => String::new(),
            };
            match dialog::confirm(
                ui.ctx(),
                theme,
                "etl-server-allow-writes",
                &s.t("etl-server-allow-writes-title"),
                &body,
                &format!("{} {}", ph::LOCK_OPEN, s.t("etl-server-allow-writes")),
                &s.t("cancel"),
                true,
            ) {
                DialogResult::Ok => {
                    self.guard.unlocked = true;
                    self.confirm_unlock = false;
                }
                DialogResult::Cancel => self.confirm_unlock = false,
                DialogResult::Open => {}
            }
        }
        if let Some(run) = self.confirm_stop.clone() {
            match dialog::confirm(
                ui.ctx(),
                theme,
                "etl-server-stop",
                &s.t("etl-server-stop-title"),
                &s.i18n.t_args(
                    "etl-server-stop-body",
                    &[("name", &run.name), ("server", &self.name)],
                ),
                &format!("{} {}", ph::STOP, s.t("etl-server-stop")),
                &s.t("cancel"),
                true,
            ) {
                DialogResult::Ok => {
                    self.confirm_stop = None;
                    // Asked again: the tab may have been locked meanwhile.
                    match self.guard.why_not(Verb::Stop, Some(false)) {
                        Some(why) => cx.toast(ToastLevel::Warning, why.sentence(&s.i18n)),
                        None => {
                            if let Some(session) = &self.session {
                                let title = s.i18n.t_args(
                                    "etl-server-job-stop",
                                    &[("name", &run.name), ("server", &self.name)],
                                );
                                session.stop(&s.jobs, run, title, self.audit(s));
                            }
                        }
                    }
                }
                DialogResult::Cancel => self.confirm_stop = None,
                DialogResult::Open => {}
            }
        }
    }

    pub fn body(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        let s = cx.services;
        let theme = Theme::from_settings(&s.settings.read().appearance);
        // The environment can become protected after the tab connected.
        self.guard.follow(protected_env(s, self.env_id.as_deref()));
        if let Some(e) = self.conn_error.clone() {
            form::pane(ui, |ui| {
                form::note(ui, &theme, ph::WARNING, &hs_core::fmt::sentence(&e));
                ui.add_space(form::ROW_GAP);
                self.retry_row(ui, cx, &theme);
            });
            return;
        }
        let (loading, error, has_status) = self.sync(s, cx);
        if !has_status {
            form::pane(ui, |ui| match &error {
                Some(e) => {
                    form::note(
                        ui,
                        &theme,
                        ph::WARNING,
                        &s.i18n.t_args(
                            "etl-server-unreachable",
                            &[
                                ("server", &self.address),
                                ("why", &hs_core::fmt::sentence(e)),
                            ],
                        ),
                    );
                    ui.add_space(form::ROW_GAP);
                    self.retry_row(ui, cx, &theme);
                }
                None => {
                    form::centred_row(ui, |ui| {
                        ui.spinner();
                        ui.label(
                            s.i18n
                                .t_args("etl-server-connecting", &[("server", &self.address)]),
                        );
                    });
                }
            });
            return;
        }
        // Auto-Refresh, while the tab is in front (this is only drawn then).
        if self.auto {
            let since = self.last_refresh.elapsed();
            if since >= AUTO_EVERY {
                if let Some(session) = &self.session {
                    session.refresh();
                }
                self.last_refresh = Instant::now();
                ui.ctx().request_repaint_after(AUTO_EVERY);
            } else {
                ui.ctx().request_repaint_after(AUTO_EVERY - since);
            }
        }
        form::pane(ui, |ui| {
            if let Some(why) = self.guard.refusal() {
                form::note(ui, &theme, ph::LOCK, &why.sentence(&s.i18n));
                ui.add_space(form::PANE_GAP);
            } else if self.guard.is_protected() {
                form::note(ui, &theme, ph::LOCK_OPEN, &s.t("etl-server-writes-allowed"));
                ui.add_space(form::PANE_GAP);
            }
            if let Some(e) = &error {
                form::note(ui, &theme, ph::WARNING, &hs_core::fmt::sentence(e));
                ui.add_space(form::PANE_GAP);
            }
            self.figures(ui, s, &theme);
            ui.add_space(form::PANE_GAP);
            ui.separator();
        });
        let mut clicked = None;
        if self.picked.is_some() {
            let width = ui.available_width();
            egui::Panel::left(ui.id().with("etl-server-runs"))
                .resizable(true)
                .default_size((width * 0.5).max(420.0))
                .size_range(360.0..=(width - 420.0).max(360.0))
                .show(ui, |ui| {
                    form::pane(ui, |ui| clicked = self.runs_table(ui, s, &theme, loading));
                });
            // The column scrolls as one when the window is short, so the
            // log is never cut off at the pane's edge.
            form::pane(ui, |ui| {
                let view = ui.available_height();
                egui::ScrollArea::vertical()
                    .id_salt("etl-server-detail")
                    .auto_shrink([false; 2])
                    .show(ui, |ui| self.detail(ui, s, &theme, view));
            });
        } else {
            form::pane(ui, |ui| clicked = self.runs_table(ui, s, &theme, loading));
        }
        if let Some(i) = clicked
            && let Some(run) = self.runs.get(i).cloned()
        {
            self.pick(run.kind, &run.id, &run.name);
        }
        self.dialogs(ui, cx, &theme);
    }

    fn retry_row(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext, theme: &Theme) {
        let s = cx.services;
        form::centred_row(ui, |ui| {
            if form::button(ui, theme, ph::ARROWS_CLOCKWISE, &s.t("etl-server-retry")).clicked() {
                self.connect(s);
            }
            ui.add_space(form::BUTTON_GAP);
            if form::button(ui, theme, ph::PENCIL_SIMPLE, &s.t("etl-server-edit")).clicked() {
                cx.actions.push(Action::RunCommand {
                    id: format!("settings:connection:{}", self.conn_id),
                });
            }
        });
    }

    fn figures(&self, ui: &mut egui::Ui, s: &Services, theme: &Theme) {
        let f = &self.facts;
        let api = match self.json_api {
            Some(true) => s.t("etl-server-fact-api-yes"),
            Some(false) => s.t("etl-server-fact-api-no"),
            None => "—".to_string(),
        };
        let stat = |icon: &'static str, value: &str, label: &str| {
            (icon, value.to_string(), label.to_string())
        };
        let figures = [
            stat(ph::PULSE, &f.status, &s.t("etl-server-fact-status")),
            stat(ph::CLOCK, &f.uptime, &s.t("etl-server-fact-uptime")),
            stat(ph::MEMORY, &f.memory, &f.memory_label),
            stat(ph::GAUGE, &f.load, &f.load_label),
            stat(ph::STACK, &f.threads, &s.t("etl-server-fact-threads")),
            stat(ph::PLUGS, &api, &s.t("etl-server-fact-api")),
        ];
        let stats: Vec<dash::Stat<'_>> = figures
            .iter()
            .map(|(icon, value, label)| dash::Stat {
                icon,
                value,
                label,
                picture: None,
            })
            .collect();
        dash::stats(ui, theme, &stats);
    }

    /// The server's pipelines and workflows; the clicked row, if any.
    fn runs_table(
        &mut self,
        ui: &mut egui::Ui,
        s: &Services,
        theme: &Theme,
        loading: bool,
    ) -> Option<usize> {
        form::centred_row(ui, |ui| {
            form::subsection(ui, theme, &s.t("etl-server-runs"));
            if loading {
                ui.spinner();
            }
        });
        ui.add_space(form::PANE_GAP);
        let columns = [
            ColumnSpec::new(s.t("etl-server-col-kind"), 100.0),
            ColumnSpec::new(s.t("etl-server-col-name"), 240.0),
            ColumnSpec::new(s.t("etl-server-col-status"), 170.0),
            ColumnSpec::new(s.t("etl-server-col-started"), 160.0),
            ColumnSpec::new(s.t("etl-server-col-ended"), 160.0),
            ColumnSpec::new(s.t("etl-server-col-errors"), 70.0).numeric(),
        ];
        let runs = &self.runs;
        DataTable {
            theme,
            columns: &columns,
            rows: &self.rows,
            row_height: hs_ui::table::row_height(),
            show_filter: true,
            copy_row_label: &s.t("table-copy-row"),
            built_in_menu: true,
            row_icons: None,
            empty_hint: Some(&s.t("etl-server-runs-none")),
        }
        .show_coloured(ui, &mut self.table, &|row, col| {
            (col == 2)
                .then(|| runs.get(row).and_then(|r| state_colour(theme, r.state)))
                .flatten()
        })
        .clicked
    }

    /// The picked run beside the list: its facts, its transforms or
    /// actions, and its log.
    fn detail(&mut self, ui: &mut egui::Ui, s: &Services, theme: &Theme, view: f32) {
        let Some(run) = self.picked_run().cloned() else {
            return;
        };
        let top = ui.cursor().top();
        let material = s.settings.read().appearance.material_icons("etl");
        let mut close = false;
        form::centred_row(ui, |ui| {
            form::subsection(ui, theme, &s.t("etl-server-run-heading"));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if form::button(ui, theme, ph::X, &s.t("etl-server-close")).clicked() {
                    close = true;
                }
            });
        });
        if close {
            self.unpick();
            return;
        }
        ui.add_space(form::PANE_GAP);
        ui.separator();
        ui.add_space(form::PANE_GAP);
        form::centred_row(ui, |ui| {
            let art = super::file_art(run.kind, material, theme);
            match art.icon.clone() {
                hs_ui::tree::TreeIcon::Image(source) => {
                    ui.add(egui::Image::new(source).fit_to_exact_size(egui::vec2(16.0, 16.0)));
                }
                hs_ui::tree::TreeIcon::Glyph(_) => {
                    ui.label(egui::RichText::new(art.glyph).color(art.colour));
                }
            }
            ui.label(egui::RichText::new(&run.name).strong());
        });
        ui.add_space(form::PANE_GAP);
        ui.separator();
        ui.add_space(form::PANE_GAP);
        if let Some(e) = &self.detail_error {
            form::note(ui, theme, ph::WARNING, &hs_core::fmt::sentence(e));
            ui.add_space(form::PANE_GAP);
        }
        let (started, ended, errors) = (when(run.started), when(run.ended), run.errors.to_string());
        let (l_status, l_started, l_ended, l_errors, l_error, l_id) = (
            s.t("etl-server-col-status"),
            s.t("etl-server-col-started"),
            s.t("etl-server-col-ended"),
            s.t("etl-server-col-errors"),
            s.t("etl-server-fact-error"),
            s.t("etl-server-fact-id"),
        );
        let mut facts = vec![
            (l_status.as_str(), run.status.as_str()),
            (l_started.as_str(), started.as_str()),
            (l_ended.as_str(), ended.as_str()),
            (l_errors.as_str(), errors.as_str()),
        ];
        if !run.error.trim().is_empty() {
            facts.push((l_error.as_str(), run.error.as_str()));
        }
        facts.push((l_id.as_str(), run.id.as_str()));
        form::detail_table(ui, theme, "etl-server-run-facts", facts);
        ui.add_space(form::ROW_GAP);
        let parts_title = match run.kind {
            Kind::Pipeline => "etl-server-transforms",
            Kind::Workflow => "etl-server-actions",
        };
        form::subsection(ui, theme, &s.t(parts_title));
        ui.add_space(form::PANE_GAP);
        let n = |key: &str, width: f32| ColumnSpec::new(s.t(key), width).numeric();
        let figures = [
            n("etl-server-col-read", 70.0),
            n("etl-server-col-written", 76.0),
            n("etl-server-col-input", 70.0),
            n("etl-server-col-output", 70.0),
            n("etl-server-col-updated", 76.0),
            n("etl-server-col-rejected", 76.0),
            n("etl-server-col-errors", 70.0),
        ];
        let mut columns = vec![ColumnSpec::new(s.t("etl-server-col-name"), 200.0)];
        match run.kind {
            Kind::Pipeline => {
                columns.push(n("etl-server-col-copy", 56.0));
                columns.extend(figures);
                columns.push(ColumnSpec::new(s.t("etl-server-col-status"), 110.0));
                columns.push(n("etl-server-col-seconds", 76.0));
                columns.push(n("etl-server-col-speed", 76.0));
            }
            Kind::Workflow => {
                columns.push(ColumnSpec::new(s.t("etl-server-col-status"), 110.0));
                columns.extend(figures);
            }
        }
        // As tall as its rows, with room for the sideways bar its columns
        // need in a column this narrow (GOTCHAS, 2026-11-15).
        let row = hs_ui::table::row_height() + ui.spacing().item_spacing.y;
        let parts_height = (hs_ui::table::header_height()
            + self.part_rows.len().max(1) as f32 * row
            + 8.0
            + ui.spacing().scroll.allocated_width())
        .min(PARTS_MAX);
        ui.allocate_ui(egui::vec2(ui.available_width(), parts_height), |ui| {
            DataTable {
                theme,
                columns: &columns,
                rows: &self.part_rows,
                row_height: hs_ui::table::row_height(),
                show_filter: false,
                copy_row_label: &s.t("table-copy-row"),
                built_in_menu: true,
                row_icons: None,
                empty_hint: Some(&s.t("etl-server-parts-none")),
            }
            .show(ui, &mut self.parts_table);
        });
        ui.add_space(form::ROW_GAP);
        form::centred_row_wrapped(ui, |ui| {
            form::subsection(ui, theme, &s.t("etl-server-log"));
            ui.add_space(form::BUTTON_GAP);
            if form::button(ui, theme, hs_ui::icons::COPY, &s.t("etl-server-log-copy")).clicked() {
                let text: Vec<&str> = self.log.iter().map(|(l, _)| l.as_str()).collect();
                ui.ctx().copy_text(text.join("\n"));
            }
            ui.add_space(form::BUTTON_GAP);
            form::toggle_button(
                ui,
                &mut self.follow,
                &format!("{} {}", ph::ARROW_LINE_DOWN, s.t("etl-server-log-follow")),
            );
        });
        if self.log_dropped > 0 {
            ui.add_space(form::PANE_GAP);
            form::hint(
                ui,
                theme,
                &s.i18n.t_args(
                    "etl-server-log-dropped",
                    &[("count", &self.log_dropped.to_string())],
                ),
            );
        }
        ui.add_space(form::PANE_GAP);
        let font = egui::TextStyle::Monospace.resolve(ui.style());
        let row_height = ui.fonts_mut(|f| f.row_height(&font));
        let (log, follow) = (&self.log, self.follow);
        // What is left of the column, and never less than a readable block.
        let left = view - (ui.cursor().top() - top) - 2.0 * form::PANE_GAP;
        form::well(ui, theme, Some(left.max(LOG_MIN)), |ui| {
            if log.is_empty() {
                form::hint(ui, theme, &s.t("etl-server-log-none"));
                return;
            }
            egui::ScrollArea::both()
                .id_salt("etl-server-log")
                .auto_shrink([false; 2])
                .stick_to_bottom(follow)
                .show_rows(ui, row_height, log.len(), |ui, range| {
                    for (line, span) in &log[range] {
                        let job = hs_ui::loglevel::line_job(
                            theme,
                            line,
                            span.as_ref(),
                            font.clone(),
                            theme.text,
                        );
                        ui.add(egui::Label::new(job).selectable(true).extend());
                    }
                });
        });
    }
}

/// The palette commands a server's tab adds (§4.9.3).
pub fn commands() -> Vec<CommandDescriptor> {
    let c = |id: &str, title: &str| CommandDescriptor {
        id: id.into(),
        title: title.into(),
        shortcut_action: None,
    };
    vec![
        c("etl.server.refresh", "ETL: Refresh Hop Server"),
        c("etl.server.auto", "ETL: Auto-Refresh Hop Server"),
        c("etl.server.run", "ETL: Run on Hop Server…"),
        c("etl.server.stop", "ETL: Stop the Selected Run"),
        c("etl.server.add", "ETL: Add Hop Server…"),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn figures_read_as_a_person_would_say_them() {
        assert_eq!(bytes(512 * 1024 * 1024), "512 MB");
        assert_eq!(bytes(3 * 1024 * 1024 * 1024 / 2), "1.5 GB");
        assert_eq!(uptime(59_000), "0 min");
        assert_eq!(uptime(3 * 3_600_000 + 12 * 60_000), "3 h 12 min");
        assert_eq!(uptime(2 * 86_400_000 + 5 * 3_600_000), "2 d 5 h");
        assert_eq!(when(None), "");
    }

    #[test]
    fn the_dialog_sends_only_the_parameters_that_are_ticked() {
        let d = RunDialog {
            file: " transforms/a.hpl ".into(),
            params: vec![
                KvRow {
                    enabled: true,
                    key: "ROWS".into(),
                    value: "10".into(),
                    secret: false,
                },
                KvRow {
                    enabled: false,
                    key: "SKIP".into(),
                    value: "1".into(),
                    secret: false,
                },
            ],
            ..Default::default()
        };
        let r = d.request();
        assert_eq!(r.file, "transforms/a.hpl");
        assert_eq!(r.params, vec![("ROWS".to_string(), "10".to_string())]);
        assert_eq!(
            (r.run_config.as_str(), r.level.as_str()),
            ("local", "Basic")
        );
    }

    #[test]
    fn a_state_wears_the_colour_of_how_bad_it_is() {
        let theme = Theme::dark();
        assert_eq!(state_colour(&theme, State::Failed), Some(theme.error));
        assert_eq!(state_colour(&theme, State::Stopped), Some(theme.warning));
        assert_eq!(state_colour(&theme, State::Running), Some(theme.accent));
        assert_eq!(state_colour(&theme, State::Finished), None);
    }
}
