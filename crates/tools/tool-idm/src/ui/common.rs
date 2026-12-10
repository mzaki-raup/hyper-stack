//! What every section of the tab shares (docs/tools/idm.md §3.3, §4.10):
//! a read's three states, the paging line, the sections' marks, and the
//! queue that writes go through.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use hs_core::Services;
use hs_core::tool::ToastLevel;
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::theme::Theme;
use hs_ui::tip::TipExt;
use parking_lot::Mutex;

use crate::guarded::Guarded;
use crate::provider::{Availability, Caps, IdmError, LogoutAll, Page, Paged, Secret, Section};
use crate::runner::Session;

/// A read the screen is waiting for or showing.
#[derive(Debug, Clone, Default)]
pub enum Load<T> {
    /// Not asked for yet.
    #[default]
    Idle,
    Loading,
    Ready(T),
    Failed(IdmError),
}

impl<T> Load<T> {
    pub fn ready(&self) -> Option<&T> {
        match self {
            Load::Ready(v) => Some(v),
            _ => None,
        }
    }

    pub fn ready_mut(&mut self) -> Option<&mut T> {
        match self {
            Load::Ready(v) => Some(v),
            _ => None,
        }
    }

    pub fn is_idle(&self) -> bool {
        matches!(self, Load::Idle)
    }
}

impl<T> From<crate::provider::Result<T>> for Load<T> {
    fn from(r: crate::provider::Result<T>) -> Self {
        match r {
            Ok(v) => Load::Ready(v),
            Err(e) => Load::Failed(e),
        }
    }
}

/// Take the newest answer of `topic` into `slot`, once it has come.
pub fn take<T: Send + 'static>(session: &Session, topic: &'static str, slot: &mut Load<T>) {
    if let Some(r) = session.take::<crate::provider::Result<T>>(topic) {
        *slot = r.into();
    }
}

/// Queue a read under `topic` and mark `slot` loading. A full queue
/// leaves the slot as it was, to be asked again next frame.
pub fn ask<T, F, Fut>(session: &mut Session, topic: &'static str, slot: &mut Load<T>, work: F)
where
    T: Send + 'static,
    F: FnOnce(Arc<Guarded>) -> Fut + Send + 'static,
    Fut: Future<Output = crate::provider::Result<T>> + Send + 'static,
{
    if session.submit(topic, work).is_ok() {
        *slot = Load::Loading;
    }
}

/// What a finished write hands back to the tab.
pub enum WriteOk {
    Done,
    /// The id of what was created, to select it.
    Created(String),
    /// A regenerated client secret, shown masked.
    Secret(Secret),
    LogoutAll(LogoutAll),
}

/// What the tab re-reads after a write (§4.10: every write ends with a
/// re-read of what it changed).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum After {
    /// The section's list and its open item.
    Reload(Section),
    /// The section's list, then select the created item.
    Select(Section),
    /// The section's list; the item it showed is gone.
    Gone(Section),
}

type WriteFuture = Pin<Box<dyn Future<Output = crate::provider::Result<WriteOk>> + Send>>;
pub type WriteFn = Box<dyn FnOnce(Arc<Guarded>) -> WriteFuture + Send>;

/// One write, ready to send once its dialog (if any) is answered.
pub struct WriteReq {
    /// The toast on success, in words ("Disabled alice.").
    pub done: String,
    pub run: WriteFn,
    pub after: After,
}

impl WriteReq {
    pub fn new<F, Fut>(done: String, after: After, run: F) -> WriteReq
    where
        F: FnOnce(Arc<Guarded>) -> Fut + Send + 'static,
        Fut: Future<Output = crate::provider::Result<WriteOk>> + Send + 'static,
    {
        WriteReq {
            done,
            run: Box::new(move |p| Box::pin(run(p))),
            after,
        }
    }
}

/// A write that came back.
pub struct Done {
    pub done: String,
    pub after: After,
    pub result: crate::provider::Result<WriteOk>,
}

/// Writes in flight. They do not go through the session's topics: a
/// newer write must never abort an older one half-way.
#[derive(Default, Clone)]
pub struct Writes {
    finished: Arc<Mutex<Vec<Done>>>,
    running: Arc<Mutex<usize>>,
}

impl Writes {
    pub fn send(&self, s: &Services, provider: Arc<Guarded>, req: WriteReq) {
        let finished = self.finished.clone();
        let running = self.running.clone();
        *running.lock() += 1;
        let waker = s.runtime.waker();
        let WriteReq { done, run, after } = req;
        s.runtime.spawn(async move {
            let result = run(provider).await;
            finished.lock().push(Done {
                done,
                after,
                result,
            });
            *running.lock() -= 1;
            waker.request_repaint();
        });
    }

    pub fn drain(&self) -> Vec<Done> {
        std::mem::take(&mut *self.finished.lock())
    }
}

/// What a section asks of the tab this frame.
#[derive(Default)]
pub struct Out {
    pub dialog: Option<super::dialogs::Dialog>,
    pub writes: Vec<WriteReq>,
    pub toasts: Vec<(ToastLevel, String)>,
    /// An admin console page (`#/{realm}/…` after the console's base).
    pub console: Option<String>,
    pub open: Vec<hs_core::tool::OpenRequest>,
}

/// What a section draws with.
pub struct Cx<'a> {
    pub s: &'a Services,
    pub theme: &'a Theme,
    pub session: &'a mut Session,
    pub realm: &'a str,
    pub caps: &'a Caps,
    /// The page size from Settings → Identity.
    pub page: Page,
    /// Why writes are refused on this tab, when they are (§6.1).
    pub refusal: Option<String>,
    pub out: &'a mut Out,
    /// A palette command for the selected item, waiting for the control
    /// that does the same thing to take it (§9).
    pub verb: &'a mut Option<&'static str>,
}

impl Cx<'_> {
    /// Whether the waiting palette command is `id`.
    pub fn verb_is(&self, id: &str) -> bool {
        *self.verb == Some(id)
    }

    /// Take the waiting palette command when it is `id`: true when the
    /// write may run, else its reason as a toast - the same rule as the
    /// button it stands for.
    pub fn verb(&mut self, id: &str, may: &Result<(), String>) -> bool {
        if !self.verb_is(id) {
            return false;
        }
        *self.verb = None;
        match may {
            Ok(()) => true,
            Err(why) => {
                self.out.toasts.push((ToastLevel::Warning, why.clone()));
                false
            }
        }
    }
    /// Whether a write that needs `role` can be offered, and if not why
    /// (the read-only tab first, then the account's roles).
    pub fn may_write(&self, role: &str) -> Result<(), String> {
        if let Some(r) = &self.refusal {
            return Err(r.clone());
        }
        match self.caps.write(self.realm, role) {
            Availability::Yes => Ok(()),
            Availability::No(why) => Err(hs_core::fmt::sentence(&why)),
        }
    }

    pub fn t(&self, key: &str) -> String {
        self.s.t(key)
    }

    pub fn ta(&self, key: &str, args: &[(&str, &str)]) -> String {
        self.s.i18n.t_args(key, args)
    }
}

/// A button for a write: enabled only when `may` is Ok and `enabled`,
/// with the reason it is not as its tooltip (never hidden, §3.3).
pub fn write_button(
    ui: &mut egui::Ui,
    theme: &Theme,
    may: &Result<(), String>,
    enabled: bool,
    icon: &str,
    label: &str,
    disabled_tip: &str,
) -> bool {
    let on = may.is_ok() && enabled;
    let r = ui.add_enabled(on, |ui: &mut egui::Ui| form::button(ui, theme, icon, label));
    let tip = match may {
        Err(why) => why.clone(),
        Ok(()) => disabled_tip.to_string(),
    };
    r.tip_disabled(tip).clicked()
}

/// The paging line under a list (§3.3): "1–50 of 1,284", Previous and
/// Next, or More where the server gives no count. Returns the page to
/// read, when one was asked for.
pub fn paging<T>(ui: &mut egui::Ui, theme: &Theme, s: &Services, p: &Paged<T>) -> Option<Page> {
    let mut go = None;
    ui.add_space(form::PANE_GAP);
    form::centred_row(ui, |ui| {
        let (from, to, total) = p.span();
        let text = match total {
            Some(t) => s.i18n.t_args(
                "idm-paging-of",
                &[
                    ("from", &from.to_string()),
                    ("to", &to.to_string()),
                    ("total", &group(t)),
                ],
            ),
            None => s.i18n.t_args(
                "idm-paging",
                &[("from", &from.to_string()), ("to", &to.to_string())],
            ),
        };
        ui.label(egui::RichText::new(text).color(theme.text_muted));
        ui.add_space(form::BUTTON_GAP);
        let prev = p.page.previous();
        if ui
            .add_enabled_ui(prev.is_some(), |ui| {
                form::button(ui, theme, ph::CARET_LEFT, &s.t("idm-previous"))
            })
            .inner
            .clicked()
        {
            go = prev;
        }
        let label = if total.is_some() {
            s.t("idm-next")
        } else {
            s.t("idm-more")
        };
        if ui
            .add_enabled_ui(p.more, |ui| {
                form::button(ui, theme, ph::CARET_RIGHT, &label)
            })
            .inner
            .clicked()
        {
            go = Some(p.page.next());
        }
    });
    go
}

/// 1284 → "1,284".
pub fn group(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// A read's state drawn where its content goes: a spinner, the error, or
/// nothing once it is ready (the caller draws that).
pub fn state_note<T>(ui: &mut egui::Ui, theme: &Theme, s: &Services, load: &Load<T>) -> bool {
    match load {
        Load::Idle | Load::Loading => {
            form::centred_row(ui, |ui| {
                ui.spinner();
                ui.label(s.t("idm-loading"));
            });
            false
        }
        Load::Failed(e) => {
            form::note(
                ui,
                theme,
                ph::WARNING,
                &hs_core::fmt::sentence(&e.to_string()),
            );
            false
        }
        Load::Ready(_) => true,
    }
}

/// A section's picture and colour, the same in the browse column, the
/// item page's header and the palette (§3.6).
pub fn section_mark(section: Section) -> (&'static str, egui::Color32) {
    let (glyph, rgb) = match section {
        Section::Users => (ph::USER, [0x24, 0x96, 0xed]),
        Section::Groups => (ph::USERS_THREE, [0x8e, 0x6c, 0xef]),
        Section::RealmRoles => (ph::SHIELD_STAR, [0xef, 0x6c, 0x00]),
        Section::ClientRoles => (ph::SHIELD, [0xf9, 0xa8, 0x25]),
        Section::Clients => (ph::APP_WINDOW, [0x26, 0xa6, 0x9a]),
        Section::Sessions => (ph::CLOCK, [0x43, 0xa0, 0x47]),
        Section::LoginEvents => (ph::SIGN_IN, [0xd8, 0x1b, 0x60]),
        Section::AdminEvents => (ph::LIST_CHECKS, [0x5c, 0x6b, 0xc0]),
        Section::RealmSettings => (ph::GEAR_SIX, [0x78, 0x90, 0x9c]),
        Section::Directory => (ph::TREE_STRUCTURE, [0x3b, 0x7d, 0xd8]),
    };
    (glyph, egui::Color32::from_rgb(rgb[0], rgb[1], rgb[2]))
}

pub fn section_key(section: Section) -> &'static str {
    match section {
        Section::Users => "idm-section-users",
        Section::Groups => "idm-section-groups",
        Section::RealmRoles => "idm-section-realm-roles",
        Section::ClientRoles => "idm-section-client-roles",
        Section::Clients => "idm-section-clients",
        Section::Sessions => "idm-section-sessions",
        Section::LoginEvents => "idm-section-login-events",
        Section::AdminEvents => "idm-section-admin-events",
        Section::RealmSettings => "idm-section-realm-settings",
        Section::Directory => "idm-section-directory",
    }
}

/// One row of the item-kind column (CR-0074): a 20 px glyph in the
/// section's colour, the name in body text, a 30 px row.
pub fn rail_row(
    ui: &mut egui::Ui,
    theme: &Theme,
    selected: bool,
    section: Section,
    name: &str,
) -> egui::Response {
    let (glyph, colour) = section_mark(section);
    let body = egui::TextStyle::Body.resolve(ui.style());
    let fmt = |font: egui::FontId, color: egui::Color32| egui::TextFormat {
        font_id: font,
        color,
        valign: egui::Align::Center,
        ..Default::default()
    };
    let mut job = egui::text::LayoutJob::default();
    job.append(glyph, 0.0, fmt(egui::FontId::proportional(20.0), colour));
    job.append("  ", 0.0, fmt(body.clone(), theme.text));
    job.append(name, 0.0, fmt(body, theme.text));
    form::add_selectable(
        ui,
        egui::Button::selectable(selected, job).min_size(egui::vec2(ui.available_width(), 30.0)),
    )
}

/// A coloured chip of state ("Enabled", "Disabled", "Temporary").
pub fn chip(ui: &mut egui::Ui, text: &str, colour: egui::Color32) {
    hs_ui::badge::badge(ui, text, colour.linear_multiply(0.25), colour);
}

/// An epoch-milliseconds time as local "2026-11-08 10:12", or "" for none.
pub fn when(ms: i64) -> String {
    if ms <= 0 {
        return String::new();
    }
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|t| {
            t.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}

/// The item page's empty state: "Select a user to see it here."
pub fn nothing_selected(ui: &mut egui::Ui, theme: &Theme, text: &str) {
    form::pane(ui, |ui| form::note(ui, theme, ph::INFO, text));
}

/// A read that takes many requests, run as a [`hs_core::jobs`] Job with
/// progress and cancel (§7); its answer lands here.
pub struct JobSlot<T> {
    job: Option<hs_core::jobs::JobHandle>,
    slot: Arc<Mutex<Option<Result<T, String>>>>,
    pub result: Option<Result<T, String>>,
}

impl<T> Default for JobSlot<T> {
    fn default() -> Self {
        JobSlot {
            job: None,
            slot: Arc::new(Mutex::new(None)),
            result: None,
        }
    }
}

impl<T: Send + 'static> JobSlot<T> {
    /// Start `work` as a Job unless one runs or an answer is held.
    pub fn start<F, Fut>(&mut self, s: &Services, title: String, work: F)
    where
        F: FnOnce(hs_core::jobs::JobHandle) -> Fut + Send + 'static,
        Fut: Future<Output = Result<T, String>> + Send + 'static,
    {
        if self.job.is_some() || self.result.is_some() {
            return;
        }
        let slot = self.slot.clone();
        let waker = s.runtime.waker();
        self.job = Some(s.jobs.spawn(title, "idm", move |h| async move {
            let r = work(h).await;
            let failed = r.as_ref().err().cloned();
            *slot.lock() = Some(r);
            waker.request_repaint();
            match failed {
                Some(e) => Err(e),
                None => Ok(()),
            }
        }));
    }

    /// Take the answer once it came; true while the Job still runs.
    pub fn poll(&mut self) -> bool {
        if let Some(r) = self.slot.lock().take() {
            self.result = Some(r);
            self.job = None;
        }
        self.job.is_some()
    }

    /// Cancel a running Job (the request is dropped) and forget the answer.
    pub fn reset(&mut self) {
        if let Some(j) = self.job.take() {
            j.cancel_token().cancel();
        }
        *self.slot.lock() = None;
        self.result = None;
    }
}

impl<T> Drop for JobSlot<T> {
    fn drop(&mut self) {
        if let Some(j) = self.job.take() {
            j.cancel_token().cancel();
        }
    }
}

/// Server JSON shown read-only in the editor engine (search and the
/// JSON colours), as the API client shows a response. The text is
/// already masked by the provider (§6.5); it is laid out once per change.
pub struct JsonView {
    text: String,
    buf: hs_editor::buffer::Buffer,
    cursors: hs_editor::cursor::Cursors,
    view: hs_editor::view::EditorView,
}

impl JsonView {
    pub fn new(s: &Services, salt: &str) -> JsonView {
        let st = s.settings.read();
        let dark = Theme::from_settings(&st.appearance).dark;
        let mut view = hs_editor::view::EditorView::new(
            egui::Id::new(("idm-json", salt)),
            hs_editor::languages::by_extension("json"),
            dark,
            st.editor.font_size,
        );
        view.read_only = true;
        JsonView {
            text: String::new(),
            buf: hs_editor::buffer::Buffer::from_text(""),
            cursors: hs_editor::cursor::Cursors::default(),
            view,
        }
    }

    pub fn show(&mut self, ui: &mut egui::Ui, theme: &Theme, text: &str) {
        if self.text != text {
            self.text = text.to_string();
            self.buf = hs_editor::buffer::Buffer::from_text(text);
            self.cursors = hs_editor::cursor::Cursors::default();
        }
        let ed = hs_editor::view::EditorTheme::for_theme(theme);
        self.view.show(ui, &mut self.buf, &mut self.cursors, &ed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_are_grouped_in_thousands() {
        assert_eq!(group(0), "0");
        assert_eq!(group(999), "999");
        assert_eq!(group(1284), "1,284");
        assert_eq!(group(1_000_000), "1,000,000");
    }

    /// BUG-0126: a write button that does not fit what is left of a
    /// wrapping row moves to the next row, enabled or not; it never runs
    /// past the row's right edge.
    #[test]
    fn a_write_button_moves_to_the_next_row_of_a_wrapping_row() {
        let theme = Theme::dark();
        let ctx = egui::Context::default();
        for may in [Ok(()), Err(String::from("Read-only"))] {
            let (mut edge, mut right) = (0.0, 0.0);
            for _ in 0..3 {
                let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
                    ui.allocate_ui(egui::vec2(260.0, 200.0), |ui| {
                        ui.set_max_width(260.0);
                        edge = ui.max_rect().right();
                        let row = form::centred_row_wrapped(ui, |ui| {
                            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                            for label in ["Reset Password", "Remove From Group", "Delete User"] {
                                write_button(ui, &theme, &may, true, "", label, "");
                            }
                        });
                        right = row.response.rect.right();
                    });
                });
            }
            assert!(right <= edge + 0.5, "the row runs to {right}, past {edge}");
        }
    }

    /// A read-only tab's write controls stay on screen, disabled, with the
    /// reason as their tooltip (§3.3, FEAT-0116).
    #[test]
    fn a_refused_write_button_is_disabled_and_says_why() {
        use egui_kittest::Harness;
        use egui_kittest::kittest::Queryable;
        let theme = Theme::dark();
        let why = "Read-only: PRODUCTION is a protected environment";
        let mut h = Harness::new_ui_state(
            |ui, clicked: &mut bool| {
                ui.ctx()
                    .global_style_mut(|s| s.interaction.tooltip_delay = 0.0);
                let may: Result<(), String> = Err(why.into());
                *clicked |= write_button(ui, &theme, &may, true, "x", "Delete", "");
            },
            false,
        );
        h.run();
        h.get_by_label_contains("Delete").click();
        h.run();
        assert!(!*h.state(), "the button is drawn, and a click does nothing");
        h.get_by_label_contains("Delete").hover();
        h.run_steps(3);
        assert!(h.query_by_label_contains(why).is_some(), "the reason shows");
    }

    /// A built-in role or client (FEAT-0112, FEAT-0113): writes are allowed,
    /// but Delete is drawn disabled and a click on it does nothing.
    #[test]
    fn a_built_in_object_cannot_be_deleted_from_its_page() {
        use egui_kittest::Harness;
        use egui_kittest::kittest::Queryable;
        let theme = Theme::dark();
        let mut h = Harness::new_ui_state(
            |ui, clicked: &mut bool| {
                let builtin = crate::provider::is_builtin_role("offline_access", "hs-demo", None);
                *clicked |= write_button(
                    ui,
                    &theme,
                    &Ok(()),
                    !builtin,
                    "x",
                    "Delete",
                    "Built-in roles cannot be deleted",
                );
            },
            false,
        );
        h.run();
        h.get_by_label_contains("Delete").click();
        h.run();
        assert!(!*h.state(), "a built-in role's Delete does nothing");
    }

    #[test]
    fn a_time_of_zero_is_blank() {
        assert_eq!(when(0), "");
        assert!(when(1_762_600_000_000).starts_with("2025-"));
    }
}
