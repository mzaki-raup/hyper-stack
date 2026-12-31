//! The Why Did It Restart page (docs/tools/containers.md, FEAT-0251): one
//! container's or pod's last end in a sentence, with what it rests on under
//! it - the facts, the log of the run before, the events.

use std::sync::Arc;

use hs_container::k8s;
use hs_container::why::{self, Cause, One, Why};
use hs_core::Services;
use hs_core::connections::ConnectionProfile;
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::loglevel;
use hs_ui::table::{ColumnSpec, DataTable, TableState};
use hs_ui::theme::Theme;
use parking_lot::Mutex;

/// What the page is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Of {
    Pod { namespace: String, name: String },
    Container { id: String, name: String },
}

impl Of {
    fn name(&self) -> &str {
        match self {
            Of::Pod { name, .. } | Of::Container { name, .. } => name,
        }
    }
}

type Line = (String, Option<loglevel::Span>);

/// One container as drawn: its log in lines, each with its level found.
struct Drawn {
    one: One,
    log: Vec<Line>,
}

struct Answer {
    containers: Vec<Drawn>,
    events: Vec<Vec<String>>,
    warnings: Vec<bool>,
    events_error: Option<String>,
}

pub struct Page {
    of: Of,
    /// `ui.input(|i| i.time)` when it opened: the click that opened it is
    /// still held for the frame's second pass (see `selected_at`).
    at: f64,
    slot: Arc<Mutex<Option<Result<Answer, String>>>>,
    answer: Option<Result<Answer, String>>,
    table: TableState,
}

fn when(s: &Services, at: i64) -> String {
    let ago = chrono::Utc::now().timestamp() - at;
    let local = chrono::DateTime::from_timestamp(at, 0)
        .map(|t| t.with_timezone(&chrono::Local))
        .map(|t| t.format("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_default();
    let ago = k8s::short_age(ago.max(1));
    let args = [("at", local.as_str()), ("ago", ago.as_str())];
    s.i18n.t_args("why-when", &args)
}

/// What was read, ready to draw. A secret the vault knows is hidden, as in
/// a runbook's output.
fn answer(s: &Services, why: Why) -> Answer {
    let hide = |t: &str| s.audit.redactor().apply(t);
    let drawn = |mut one: One| {
        one.log = one.log.map(|t| hide(&t)).map_err(|e| hide(&e));
        one.health = hide(&one.health);
        if let Some(e) = &mut one.exit {
            e.message = hide(&e.message);
        }
        if let Cause::Probe(said) | Cause::ProbeBefore(said) | Cause::NotStarted(said) =
            &mut one.cause
        {
            *said = hide(said);
        }
        let lines = one.log.as_deref().unwrap_or_default().lines();
        let log = lines
            .map(|l| (l.to_string(), hs_core::loglevel::level_span(l)))
            .collect();
        Drawn { one, log }
    };
    Answer {
        warnings: why.events.iter().map(|e| e.warning).collect(),
        events: why
            .events
            .iter()
            .map(|e| {
                vec![
                    e.age.clone(),
                    e.reason.clone(),
                    e.count.to_string(),
                    hide(&e.message),
                ]
            })
            .collect(),
        containers: why.containers.into_iter().map(drawn).collect(),
        events_error: why.events_error,
    }
}

/// The answer in a sentence.
fn sentence(s: &Services, one: &One) -> String {
    let t = |key: &str, name: &str, value: &str| s.i18n.t_args(key, &[(name, value)]);
    match &one.cause {
        Cause::Never => s.t("why-never"),
        Cause::OutOfMemory if one.memory.is_empty() => s.t("why-oom-no-limit"),
        Cause::OutOfMemory => t("why-oom", "limit", &one.memory),
        Cause::Probe(_) => s.t("why-probe"),
        Cause::ProbeBefore(_) => s.t("why-probe-before"),
        Cause::NotStarted(why) => t("why-not-started", "reason", why),
        Cause::Killed => s.t("why-killed"),
        Cause::Ended(0) => s.t("why-ended"),
        Cause::Ended(code) => t("why-failed", "code", &code.to_string()),
        Cause::Unknown => s.t("why-unknown"),
    }
}

fn facts(s: &Services, one: &One) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut add = |key: &str, value: String| {
        if !value.is_empty() {
            out.push((s.t(key), value));
        }
    };
    add("cluster-col-restarts", one.restarts.to_string());
    if let Some(e) = &one.exit {
        add(
            "why-exit-code",
            e.code
                .map_or_else(|| s.t("why-not-kept"), |c| c.to_string()),
        );
        add("cluster-col-reason", e.reason.clone());
        add("cluster-col-message", e.message.clone());
        add(
            "why-started",
            e.started.map(|t| when(s, t)).unwrap_or_default(),
        );
        add(
            "why-finished",
            e.finished.map(|t| when(s, t)).unwrap_or_default(),
        );
    }
    if let Cause::Probe(said) | Cause::ProbeBefore(said) = &one.cause {
        add("why-probe-said", said.clone());
    }
    let limit = Some(one.memory.clone()).filter(|m| !m.is_empty());
    add("why-memory", limit.unwrap_or_else(|| s.t("why-no-limit")));
    add("why-probes", one.probe.clone());
    add("why-health", one.health.clone());
    add("why-policy", one.policy.clone());
    out
}

impl Page {
    /// Open the page and start reading, off this thread.
    pub fn open(s: &Services, profile: &ConnectionProfile, of: Of, at: f64) -> Self {
        let slot = Arc::new(Mutex::new(None));
        let (out, waker) = (slot.clone(), s.runtime.waker());
        let fields = hs_container::ContainerFields::from_table(&profile.fields);
        let (s2, of2) = (s.clone(), of.clone());
        match of2 {
            Of::Pod { namespace, name } => {
                s.runtime.spawn(async move {
                    let read = async {
                        let client = k8s::connect(&fields).await?;
                        why::pod(&client, &namespace, &name).await
                    };
                    let read = read.await.map_err(|e| e.to_string());
                    *out.lock() = Some(read.map(|w| answer(&s2, w)));
                    waker.request_repaint();
                });
            }
            Of::Container { id, name } => {
                let engine = hs_container::Engine::new(&profile.kind, fields);
                s.runtime.spawn_blocking(move || {
                    let read = why::container(&engine, &id, &name).map_err(|e| e.to_string());
                    *out.lock() = Some(read.map(|w| answer(&s2, w)));
                    waker.request_repaint();
                });
            }
        }
        Self {
            of,
            at,
            slot,
            answer: None,
            table: TableState::default(),
        }
    }

    /// Draw the page. `false` once it is closed.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        s: &Services,
        profile: &ConnectionProfile,
    ) -> bool {
        if let Some(a) = self.slot.lock().take() {
            self.answer = Some(a);
        }
        let now = ui.input(|i| i.time);
        let fresh = now <= self.at;
        let (mut open, mut again) = (true, false);
        let title = s.i18n.t_args("why-title", &[("name", self.of.name())]);
        form::page_title_marked(
            ui,
            theme,
            form::Mark::glyph(ph::ARROW_COUNTER_CLOCKWISE, Some(theme.warning)),
            &title,
            Some(&s.t("why-sub")),
        );
        form::centred_row_wrapped(ui, |ui| {
            let back = form::button(ui, theme, ph::ARROW_LEFT, &s.t("why-back"));
            open = !back.clicked() || fresh;
            let read = ui.add_enabled(self.answer.is_some(), |ui: &mut egui::Ui| {
                form::button(ui, theme, ph::ARROWS_CLOCKWISE, &s.t("why-again"))
            });
            again = read.clicked() && !fresh;
        });
        ui.add_space(form::PANE_GAP);
        ui.separator();
        let of = &self.of;
        match &self.answer {
            None => {
                ui.add_space(form::PANE_GAP);
                form::centred_row(ui, |ui| {
                    ui.spinner();
                    ui.label(s.t("why-reading"));
                });
            }
            Some(Err(e)) => {
                ui.add_space(form::PANE_GAP);
                form::note(ui, theme, hs_ui::icons::WARNING, e);
            }
            Some(Ok(a)) => {
                egui::ScrollArea::vertical()
                    .id_salt(("why", of.name()))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for (i, d) in a.containers.iter().enumerate() {
                            container(ui, theme, s, d, i);
                        }
                        events(ui, theme, s, a, &mut self.table);
                    });
            }
        }
        if again {
            *self = Self::open(s, profile, self.of.clone(), now);
        }
        open
    }
}

fn container(ui: &mut egui::Ui, theme: &Theme, s: &Services, d: &Drawn, i: usize) {
    let one = &d.one;
    form::subsection(ui, theme, &one.name);
    let colour = match one.cause {
        Cause::Never => theme.text_muted,
        Cause::Unknown | Cause::Killed | Cause::Ended(0) => theme.warning,
        _ => theme.error,
    };
    let text = egui::RichText::new(sentence(s, one)).strong().color(colour);
    ui.add(egui::Label::new(text).wrap());
    ui.add_space(form::ROW_GAP);
    let facts = facts(s, one);
    form::detail_table(
        ui,
        theme,
        ("why-facts", i),
        facts.iter().map(|(k, v)| (k.as_str(), v.as_str())),
    );
    if one.exit.is_none() {
        return;
    }
    ui.add_space(form::ROW_GAP);
    form::centred_row_wrapped(ui, |ui| {
        ui.strong(s.t("why-log"));
        if !d.log.is_empty()
            && form::button(ui, theme, ph::COPY, &s.t("container-copy-output")).clicked()
        {
            ui.ctx()
                .copy_text(one.log.as_deref().unwrap_or_default().to_string());
        }
    });
    match &one.log {
        Err(e) => form::hint(ui, theme, e),
        Ok(_) if d.log.is_empty() => form::hint(ui, theme, &s.t("why-log-empty")),
        Ok(_) => {
            let font = egui::TextStyle::Monospace.resolve(ui.style());
            let row = ui.text_style_height(&egui::TextStyle::Monospace);
            let gap = ui.spacing().item_spacing.y;
            let height = (d.log.len() as f32 * (row + gap)).clamp(40.0, 220.0);
            form::well(ui, theme, Some(height), |ui| {
                egui::ScrollArea::both()
                    .id_salt(("why-log", i))
                    .max_height(height)
                    .auto_shrink([false, false])
                    .stick_to_bottom(true)
                    .show_rows(ui, row, d.log.len(), |ui, rows| {
                        for (text, span) in &d.log[rows] {
                            let job = loglevel::line_job(
                                theme,
                                text,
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
    ui.add_space(form::PANE_GAP);
    ui.separator();
}

fn events(ui: &mut egui::Ui, theme: &Theme, s: &Services, a: &Answer, state: &mut TableState) {
    form::subsection(ui, theme, &s.t("why-events"));
    if let Some(e) = &a.events_error {
        form::hint(ui, theme, e);
        return;
    }
    let columns = [
        ColumnSpec::new(s.t("cluster-col-age"), 90.0),
        ColumnSpec::new(s.t("cluster-col-reason"), 160.0),
        ColumnSpec::new(s.t("cluster-col-count"), 70.0).numeric(),
        ColumnSpec::new(s.t("cluster-col-message"), 560.0),
    ];
    let (copy, empty) = (s.t("table-copy-row"), s.t("why-no-events"));
    let table = DataTable {
        theme,
        columns: &columns,
        rows: &a.events,
        row_height: hs_ui::table::row_height(),
        show_filter: false,
        copy_row_label: &copy,
        built_in_menu: true,
        row_icons: None,
        empty_hint: Some(&empty),
    };
    let colour = |row: usize, col: usize| (col == 1 && a.warnings[row]).then_some(theme.warning);
    let row = hs_ui::table::row_height() + ui.spacing().item_spacing.y;
    let height = hs_ui::table::header_height() + (a.events.len() as f32 + 1.5) * row;
    ui.allocate_ui(egui::vec2(ui.available_width(), height.min(320.0)), |ui| {
        table.show_coloured(ui, state, &colour);
    });
}
