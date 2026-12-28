//! A WebSocket request's own parts of the tab (docs/tools/api-client.md,
//! the WebSocket addendum): the message composer with its saved messages,
//! and the conversation with the picked message whole beside it.

use std::sync::Arc;

use hs_core::Services;
use hs_core::runtime::Offload;
use hs_core::tool::{ToastLevel, ToolContext};
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::table::{ColumnSpec, DataTable, TableState};
use hs_ui::theme::Theme;
use parking_lot::Mutex;

use crate::ApiTool;
use crate::model::{MessageKind, SavedMessage};
use crate::send::{Exchange, Prepared};
use crate::ui::{BodyShown, ResponseView};
use crate::ws::{self, Session, State, Talk, Way, What};

/// What a WebSocket request's tab keeps between frames.
#[derive(Default)]
pub(crate) struct WsView {
    session: Option<Session>,
    /// The send whose answer may be, or is, an event stream.
    stream: Option<Stream>,
    /// The last connection's conversation, which outlives it.
    talk: Arc<Mutex<Talk>>,
    table: TableState,
    /// The table's cells, and the edition of the log they are of.
    cells: Vec<Vec<String>>,
    shown: Option<u64>,
    /// How many of the oldest were gone when the cells were made, so the
    /// picked row stays on its message.
    shown_dropped: usize,
    kind: MessageKind,
    text: String,
    /// The picked message: its place counted from the first ever, being
    /// read off the UI thread, then on show.
    picked: Option<usize>,
    reading: Option<Offload<BodyShown>>,
    detail: Option<ResponseView>,
    /// A call that is under way: its only answer is shown whole when it
    /// has ended.
    show_answer: bool,
    confirm_delete: Option<usize>,
}

/// A send that has become an event stream ends with its tab; one that
/// has not is left to finish.
struct Stream {
    talk: Arc<Mutex<Talk>>,
    task: tokio::task::AbortHandle,
}

impl Drop for Stream {
    fn drop(&mut self) {
        let talk = self.talk.lock();
        if talk.events || talk.call {
            self.task.abort();
        }
    }
}

impl WsView {
    /// A send went out: `talk` is where its events go if it is answered
    /// with an event stream.
    pub fn expect(&mut self, talk: Arc<Mutex<Talk>>, task: tokio::task::AbortHandle) {
        self.session = None;
        self.start(talk.clone());
        self.stream = Some(Stream { talk, task });
    }

    /// The conversation on show is an event stream's.
    pub fn has_events(&self) -> bool {
        self.talk.lock().events
    }

    /// An event stream is being read, or asked for again.
    pub fn is_following(&self) -> bool {
        self.stream.is_some()
            && self.has_events()
            && matches!(self.state(), State::Open(_) | State::Waiting(_))
    }

    /// Where the connection stands, for this frame.
    fn state(&self) -> State {
        self.talk.lock().state.clone()
    }

    pub fn is_live(&self) -> bool {
        self.session.is_some() && matches!(self.state(), State::Connecting | State::Open(_))
    }

    pub fn is_open(&self) -> bool {
        self.session.is_some() && matches!(self.state(), State::Open(_))
    }

    pub fn connect(&mut self, s: &Services, p: Prepared) {
        let session = Session::open(s, p);
        self.start(session.talk());
        self.session = Some(session);
    }

    /// The conversation on show is a gRPC call's.
    pub fn has_call(&self) -> bool {
        self.talk.lock().call
    }

    pub fn is_calling(&self) -> bool {
        self.stream.is_some()
            && self.has_call()
            && matches!(self.state(), State::Connecting | State::Open(_))
    }

    pub fn call(&mut self, s: &Services, call: crate::grpc::Call) {
        let talk = Arc::new(Mutex::new(Talk {
            state: State::Connecting,
            call: true,
            ..Talk::default()
        }));
        let tell = ws::Tell::new(s, talk.clone());
        let task = s
            .runtime
            .spawn(crate::grpc::run(call, tell, s.i18n.clone()));
        self.expect(talk, task.abort_handle());
        self.show_answer = true;
    }

    /// The call could not be prepared.
    pub fn fail_call(&mut self, why: String) {
        self.fail(why);
        self.talk.lock().call = true;
    }

    /// The handshake could not be prepared.
    pub fn fail(&mut self, why: String) {
        self.session = None;
        self.start(Arc::new(Mutex::new(Talk {
            state: State::Failed(why),
            ..Talk::default()
        })));
    }

    /// Show `talk` in place of the one before.
    fn start(&mut self, talk: Arc<Mutex<Talk>>) {
        self.stream = None;
        self.talk = talk;
        self.shown = None;
        self.shown_dropped = 0;
        self.unpick();
    }

    pub fn disconnect(&mut self) {
        let said = self.is_open() && self.session.as_ref().is_some_and(Session::close);
        if !said {
            self.session = None;
            self.stream = None;
            // Its task may have been writing: what it writes from here on
            // is in a conversation nobody shows.
            let (events, call, log) = {
                let mut talk = self.talk.lock();
                (talk.events, talk.call, std::mem::take(&mut talk.log))
            };
            self.talk = Arc::new(Mutex::new(Talk {
                state: State::Closed,
                events,
                call,
                log,
            }));
        }
    }

    fn clear(&mut self) {
        self.talk.lock().log.clear();
        self.shown_dropped = 0;
        self.unpick();
    }

    fn unpick(&mut self) {
        self.table.selected = None;
        self.picked = None;
        self.reading = None;
    }
}

fn kind_key(kind: MessageKind) -> &'static str {
    match kind {
        MessageKind::Text => "api-ws-kind-text",
        MessageKind::Json => "api-ws-kind-json",
        MessageKind::Binary => "api-ws-kind-binary",
    }
}

fn kind_mark(kind: MessageKind) -> form::Mark {
    let (glyph, colour) = kind_glyph(kind);
    form::Mark::glyph(glyph, Some(colour))
}

fn kind_glyph(kind: MessageKind) -> (&'static str, egui::Color32) {
    let (glyph, at) = match kind {
        MessageKind::Text => (ph::TEXT_T, 0),
        MessageKind::Json => (ph::BRACKETS_CURLY, 1),
        MessageKind::Binary => (ph::BINARY, 2),
    };
    (glyph, hs_ui::palette8::by_index(at))
}

fn what_key(what: What) -> &'static str {
    match what {
        What::Text => "api-ws-kind-text",
        What::Binary => "api-ws-kind-binary",
        What::Ping => "api-ws-ping",
        What::Pong => "api-ws-pong",
        What::Close => "api-ws-close",
        What::Event => "api-sse-col-event",
        What::Message => "api-ws-col-message",
        What::Metadata => "api-grpc-metadata",
        What::Status => "api-grpc-status",
    }
}

/// The Message tab: what to send, and the messages saved with the request.
pub(crate) fn composer(t: &mut ApiTool, ui: &mut egui::Ui, cx: &mut ToolContext, theme: &Theme) {
    let s = cx.services;
    let mut send = false;
    form::centred_row_wrapped(ui, |ui| {
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
        form::mark_combo(
            ui,
            egui::ComboBox::from_id_salt("api-ws-kind").width(130.0),
            kind_mark(t.ws.kind),
            s.t(kind_key(t.ws.kind)),
            |ui| {
                for kind in MessageKind::ALL {
                    form::mark_selectable_value(
                        ui,
                        &mut t.ws.kind,
                        kind,
                        kind_mark(kind),
                        s.t(kind_key(kind)),
                    );
                }
            },
        );
        ui.add_space(form::BUTTON_GAP);
        let ready = t.ws.is_open();
        if ui
            .add_enabled(ready, |ui: &mut egui::Ui| {
                form::button(ui, theme, ph::PAPER_PLANE_RIGHT, &s.t("api-ws-send"))
            })
            .on_disabled_hover_text(s.t("api-ws-send-closed"))
            .clicked()
        {
            send = true;
        }
        ui.add_space(form::BUTTON_GAP);
        if ui
            .add_enabled(!t.ws.text.trim().is_empty(), |ui: &mut egui::Ui| {
                form::button(ui, theme, ph::BOOKMARK_SIMPLE, &s.t("api-ws-save-message"))
            })
            .clicked()
        {
            t.request.messages.push(SavedMessage {
                name: String::new(),
                kind: t.ws.kind,
                text: t.ws.text.clone(),
            });
        }
    });
    ui.add_space(form::ROW_GAP);
    let r = ui.add(
        egui::TextEdit::multiline(&mut t.ws.text)
            .code_editor()
            .hint_text(s.t(match t.ws.kind {
                MessageKind::Binary => "api-ws-message-hint-binary",
                _ => "api-ws-message-hint",
            }))
            .desired_rows(4)
            .desired_width(f32::INFINITY),
    );
    // Ctrl+Enter sends from the field; Enter alone is a new line.
    if r.has_focus() && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter))
    {
        send = true;
    }
    if send {
        let (kind, text) = (t.ws.kind, t.ws.text.clone());
        t.ws_send(kind, &text, cx);
    }
    saved(t, ui, cx, theme);
}

fn saved(t: &mut ApiTool, ui: &mut egui::Ui, cx: &mut ToolContext, theme: &Theme) {
    let s = cx.services;
    if t.request.messages.is_empty() {
        return;
    }
    ui.add_space(form::ROW_GAP);
    form::subsection(ui, theme, &s.t("api-ws-saved"));
    ui.add_space(form::ROW_GAP);
    let open = t.ws.is_open();
    let (mut load, mut send) = (None, None);
    for (i, m) in t.request.messages.iter_mut().enumerate() {
        let start = ws::preview(&m.text, 60);
        form::centred_row(ui, |ui| {
            if ui
                .add_enabled(open, |ui: &mut egui::Ui| ui.button(ph::PAPER_PLANE_RIGHT))
                .on_hover_text(s.t("api-ws-send"))
                .clicked()
            {
                send = Some(i);
            }
            if ui
                .button(ph::PENCIL_SIMPLE)
                .on_hover_text(s.t("api-ws-load"))
                .clicked()
            {
                load = Some(i);
            }
            if ui
                .button(ph::TRASH)
                .on_hover_text(s.t("api-ws-delete-message"))
                .clicked()
            {
                t.ws.confirm_delete = Some(i);
            }
            let (glyph, colour) = kind_glyph(m.kind);
            ui.colored_label(colour, glyph);
            ui.add(
                form::line_edit(&mut m.name)
                    .hint_text(s.t("api-ws-name-hint"))
                    .desired_width(200.0),
            );
            ui.add(egui::Label::new(egui::RichText::new(start).color(theme.text_muted)).truncate());
        });
        ui.add_space(form::ROW_GAP);
    }
    if let Some(m) = load.and_then(|i| t.request.messages.get(i)) {
        t.ws.kind = m.kind;
        t.ws.text = m.text.clone();
    }
    if let Some(m) = send.and_then(|i| t.request.messages.get(i)).cloned() {
        t.ws_send(m.kind, &m.text, cx);
    }
    if let Some(i) = t.ws.confirm_delete {
        let name = t
            .request
            .messages
            .get(i)
            .map(SavedMessage::title)
            .unwrap_or_default();
        match hs_ui::dialog::confirm(
            &ui.ctx().clone(),
            theme,
            "api-ws-delete",
            &s.t("api-ws-delete-message"),
            &s.i18n.t_args("api-ws-delete-body", &[("name", &name)]),
            &s.t("remove"),
            &s.t("cancel"),
            true,
        ) {
            hs_ui::dialog::DialogResult::Ok => {
                if i < t.request.messages.len() {
                    t.request.messages.remove(i);
                }
                t.ws.confirm_delete = None;
            }
            hs_ui::dialog::DialogResult::Cancel => t.ws.confirm_delete = None,
            hs_ui::dialog::DialogResult::Open => {}
        }
    }
}

/// The lower half of the tab: the state, the conversation, the message.
pub(crate) fn conversation(t: &mut ApiTool, ui: &mut egui::Ui, s: &Services, theme: &Theme) {
    let v = &mut t.ws;
    let state = v.state();
    let grpc = t.request.method == crate::model::GRPC;
    let (events, kept, dropped, ended) = {
        let talk = v.talk.lock();
        let last = talk.log.entries().back();
        (
            talk.events,
            talk.log.entries().len(),
            talk.log.dropped(),
            last.is_some_and(|e| e.what == What::Status),
        )
    };
    // The panel keeps its height rather than shrink to a few rows.
    ui.set_min_height(ui.available_height());
    ui.add_space(form::PANE_GAP);
    form::centred_row_wrapped(ui, |ui| {
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
        let (icon, colour, text) = match &state {
            State::Closed if events => (ph::PLUGS, theme.text_muted, s.t("api-sse-state-stopped")),
            State::Open(_) if events => (
                ph::PLUGS_CONNECTED,
                theme.success,
                s.t("api-sse-state-open"),
            ),
            State::Failed(_) if events => (
                hs_ui::icons::ERROR,
                theme.error,
                s.t("api-sse-state-failed"),
            ),
            State::Waiting(wait) => (
                ph::PLUGS,
                theme.warning,
                s.i18n.t_args(
                    "api-sse-state-waiting",
                    &[("seconds", &wait.as_secs_f32().to_string())],
                ),
            ),
            State::Closed if grpc && ended => (
                hs_ui::icons::CHECK,
                theme.success,
                s.t("api-grpc-state-done"),
            ),
            State::Closed if grpc => {
                let key = if kept > 0 {
                    "api-grpc-state-cancelled"
                } else {
                    "api-grpc-state-idle"
                };
                (ph::PLUGS, theme.text_muted, s.t(key))
            }
            State::Connecting | State::Open(_) if grpc => (
                ph::PLUGS_CONNECTED,
                theme.warning,
                s.t("api-grpc-state-calling"),
            ),
            State::Failed(_) if grpc => (
                hs_ui::icons::ERROR,
                theme.error,
                s.t("api-grpc-state-failed"),
            ),
            State::Closed => (ph::PLUGS, theme.text_muted, s.t("api-ws-state-closed")),
            State::Connecting => (ph::PLUGS, theme.warning, s.t("api-ws-state-connecting")),
            State::Open(p) if p.is_empty() => {
                (ph::PLUGS_CONNECTED, theme.success, s.t("api-ws-state-open"))
            }
            State::Open(p) => (
                ph::PLUGS_CONNECTED,
                theme.success,
                s.i18n
                    .t_args("api-ws-state-open-protocol", &[("protocol", p)]),
            ),
            State::Failed(_) => (hs_ui::icons::ERROR, theme.error, s.t("api-ws-state-failed")),
        };
        hs_ui::toolbar::label(
            ui,
            egui::RichText::new(format!("{icon} {text}")).color(colour),
        );
        ui.add_space(form::OPTION_GAP);
        ui.add(
            form::line_edit(&mut v.table.filter)
                .hint_text(s.t("api-ws-filter"))
                .desired_width(220.0),
        );
        ui.add_space(form::BUTTON_GAP);
        if ui
            .add_enabled(kept > 0, |ui: &mut egui::Ui| {
                form::button(ui, theme, ph::BROOM, &s.t("api-ws-clear"))
            })
            .clicked()
        {
            v.clear();
        }
    });
    if let State::Failed(why) = &state {
        ui.add_space(form::ROW_GAP);
        ui.add(egui::Label::new(egui::RichText::new(why).color(theme.error)).wrap());
    }
    if dropped > 0 {
        ui.add_space(form::ROW_GAP);
        form::hint(
            ui,
            theme,
            &s.i18n.t_args(
                "api-ws-dropped",
                &[
                    ("dropped", &dropped.to_string()),
                    ("kept", &kept.to_string()),
                ],
            ),
        );
    }
    ui.add_space(form::PANE_GAP);
    rows(v, s, events);
    if v.show_answer && matches!(state, State::Closed | State::Failed(_)) {
        v.show_answer = false;
        if let Some(row) = only_answer(v) {
            v.table.selected = Some(row);
            pick(v, s, row);
        }
    }
    // Beside the table once a message is picked.
    if v.picked.is_some() {
        let wide = ui.available_width();
        egui::Panel::right(ui.id().with("api-ws-message"))
            .resizable(true)
            .default_size(wide * 0.45)
            .size_range(260.0..=(wide - 360.0).max(260.0))
            .show(ui, |ui| message(v, ui, s, theme));
    }
    let event_columns = [
        ColumnSpec::new(s.t("api-ws-col-time"), 120.0),
        ColumnSpec::new(s.t("api-sse-col-event"), 140.0),
        ColumnSpec::new(s.t("api-sse-col-id"), 110.0),
        ColumnSpec::new(s.t("api-ws-col-size"), 80.0),
        ColumnSpec::new(s.t("api-sse-col-data"), 300.0),
    ];
    let columns = [
        ColumnSpec::new(s.t("api-ws-col-way"), 110.0),
        ColumnSpec::new(s.t("api-ws-col-time"), 120.0),
        ColumnSpec::new(s.t("api-ws-col-kind"), 80.0),
        ColumnSpec::new(s.t("api-ws-col-size"), 80.0),
        ColumnSpec::new(s.t("api-ws-col-message"), 300.0),
    ];
    let empty = s.t(if events {
        "api-sse-empty"
    } else if grpc {
        "api-grpc-empty"
    } else {
        "api-ws-empty"
    });
    let resp = DataTable {
        theme,
        columns: if events { &event_columns } else { &columns },
        rows: &v.cells,
        row_height: hs_ui::table::ROW_HEIGHT,
        show_filter: false,
        copy_row_label: &s.t("table-copy-row"),
        built_in_menu: true,
        row_icons: None,
        empty_hint: Some(&empty),
    }
    .show(ui, &mut v.table);
    if let Some(row) = resp.clicked {
        pick(v, s, row);
    }
}

/// The row of a call's one answer; `None` when it had several, or none.
fn only_answer(v: &WsView) -> Option<usize> {
    let talk = v.talk.lock();
    let mut rows = talk.log.entries().iter().enumerate();
    let mut answers = rows
        .by_ref()
        .filter(|(_, e)| e.what == What::Message && e.way == Way::Received);
    let (row, _) = answers.next()?;
    answers.next().is_none().then_some(row)
}

/// The cells of the log, made when it changed.
fn rows(v: &mut WsView, s: &Services, events: bool) {
    let talk = v.talk.lock();
    let log = &talk.log;
    if v.shown == Some(log.version()) {
        return;
    }
    v.cells = log
        .entries()
        .iter()
        .map(|e| {
            if events {
                return vec![
                    e.at.clone(),
                    ws::preview(&e.name, 60),
                    ws::preview(&e.id, 60),
                    e.size.to_string(),
                    ws::preview(&e.text, 200),
                ];
            }
            vec![
                match e.way {
                    Way::Sent => format!("{} {}", ph::ARROW_UP, s.t("api-ws-sent")),
                    Way::Received => format!("{} {}", ph::ARROW_DOWN, s.t("api-ws-received")),
                },
                e.at.clone(),
                s.t(what_key(e.what)),
                // A status is no message: it has no size of its own.
                if e.what == What::Status {
                    String::new()
                } else {
                    e.size.to_string()
                },
                ws::preview(&e.text, 200),
            ]
        })
        .collect();
    let gone = log.dropped().saturating_sub(v.shown_dropped);
    v.table.selected = v.table.selected.and_then(|i| i.checked_sub(gone));
    v.shown_dropped = log.dropped();
    v.shown = Some(log.version());
}

/// Read a message for the viewer, off the UI thread: it can be 16 MB.
fn pick(v: &mut WsView, s: &Services, row: usize) {
    let talk = v.talk.lock();
    // The row is one of the cells': the log may have moved on since.
    let place = (row + v.shown_dropped).checked_sub(talk.log.dropped());
    let Some(e) = place.and_then(|i| talk.log.entries().get(i)) else {
        return;
    };
    v.picked = Some(row + v.shown_dropped);
    let body = e.text.clone().into_bytes();
    drop(talk);
    v.reading = Some(s.runtime.offload(move || {
        BodyShown::of(&Exchange {
            status: 0,
            status_text: String::new(),
            version: String::new(),
            headers: Vec::new(),
            body,
            millis: 0,
            remote: String::new(),
        })
    }));
}

fn message(v: &mut WsView, ui: &mut egui::Ui, s: &Services, theme: &Theme) {
    let detail = v.detail.get_or_insert_with(|| ResponseView::new(s));
    if let Some(shown) = v.reading.as_ref().and_then(Offload::take) {
        detail.set(shown);
        v.reading = None;
    }
    if v.reading.is_some() {
        // The pane keeps its width: it shrinks to what is drawn in it.
        ui.set_min_width(ui.available_width());
        ui.spinner();
        return;
    }
    detail.show(ui, s, theme);
}

impl ApiTool {
    /// Send one message over the open socket, its variables resolved.
    pub(crate) fn ws_send(&mut self, kind: MessageKind, text: &str, cx: &mut ToolContext) {
        let s = cx.services;
        let scopes = self.scopes(s);
        let mut missing = Vec::new();
        let text = crate::plan::resolve(s, &scopes, text, &mut missing);
        if !missing.is_empty() {
            missing.sort();
            missing.dedup();
            let names = missing.join(", ");
            cx.toast(
                ToastLevel::Error,
                s.i18n.t_args("api-missing-vars", &[("names", &names)]),
            );
            return;
        }
        match ws::message(kind, &text) {
            Err(e) => cx.toast(
                ToastLevel::Error,
                s.i18n.t_args("api-ws-bad-base64", &[("detail", &e)]),
            ),
            Ok(m) => {
                if !self.ws.session.as_ref().is_some_and(|x| x.send(m)) {
                    cx.toast(ToastLevel::Error, s.t("api-ws-not-sent"));
                }
            }
        }
    }
}
