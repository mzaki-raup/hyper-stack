//! A question, model or metric's page (docs/tools/analytics.md §4.3, §4.4):
//! its parameters, Run as a Job with cancel, and the result as a chart, a
//! table or the SQL behind it. Every read runs on the runtime and lands in
//! an inbox drained at frame start; the result is formatted and planned once
//! and drawn from that every frame.

use std::sync::Arc;

use hs_core::jobs::JobId;
use hs_core::tool::{OpenRequest, ToastLevel, ToolContext};
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::table::{ColumnSpec, DataTable, TableState};
use hs_ui::theme::Theme;
use hs_ui::tip::TipExt;
use parking_lot::Mutex;

use crate::chart::{self, Plan, Reason};
use crate::provider::{
    BiProvider, Card, Database, ExportFormat, Kind, Node, Param, ParamKind, Result, Table,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum View {
    Chart,
    Table,
    Sql,
}

enum Loaded<T> {
    Loading,
    Ready(T),
    Failed(String),
}

/// Where a run stands.
enum Run {
    Idle,
    Running(JobId),
    Failed(String),
}

/// A parameter's choices, as the card's value list answered them.
type Choices = Vec<(String, Vec<String>)>;

/// A result made ready to draw: formatted once, planned once.
pub(super) struct Done {
    pub(super) table: Table,
    rows: Vec<Vec<String>>,
    specs: Vec<ColumnSpec>,
    pub(super) plan: Plan,
}

impl Done {
    pub(super) fn new(card: &Card, table: Table) -> Done {
        let rows = table
            .rows
            .iter()
            .map(|r| {
                table
                    .columns
                    .iter()
                    .enumerate()
                    .map(|(i, c)| {
                        r.get(i)
                            .map(|v| chart::value_text(card, c, v))
                            .unwrap_or_default()
                    })
                    .collect()
            })
            .collect();
        let specs = table
            .columns
            .iter()
            .map(|c| {
                let spec = ColumnSpec::new(
                    c.title.clone(),
                    if c.kind.is_number() { 120.0 } else { 180.0 },
                );
                if c.kind.is_number() {
                    spec.numeric()
                } else {
                    spec
                }
            })
            .collect();
        let plan = chart::plan(card, &table);
        Done {
            table,
            rows,
            specs,
            plan,
        }
    }
}

#[derive(Default)]
struct Inbox {
    card: Option<Result<Card>>,
    /// A run's answer with the number of the run it answers.
    run: Option<(u64, Result<Table>)>,
    export: Option<(ExportFormat, Result<Vec<u8>>)>,
}

pub struct Question {
    node: Node,
    card: Loaded<Card>,
    /// Each parameter's text, by id; the card's defaults to begin with.
    values: Vec<(String, String)>,
    view: View,
    run: Run,
    run_no: u64,
    done: Option<Done>,
    table: TableState,
    inbox: Arc<Mutex<Inbox>>,
    exporting: bool,
    /// The choices a question's parameter offers, once the card answered.
    param_choices: std::collections::HashMap<String, Vec<String>>,
    choices: Arc<Mutex<Choices>>,
}

impl Question {
    fn open(s: &hs_core::Services, provider: &Arc<dyn BiProvider>, node: &Node) -> Question {
        let inbox = Arc::new(Mutex::new(Inbox::default()));
        let (p, ib, id) = (provider.clone(), inbox.clone(), node.id.clone());
        s.runtime.spawn(async move {
            let r = p.card(&id).await;
            ib.lock().card = Some(r);
        });
        Question {
            node: node.clone(),
            card: Loaded::Loading,
            values: Vec::new(),
            view: View::Chart,
            run: Run::Idle,
            run_no: 0,
            done: None,
            table: TableState::default(),
            inbox,
            exporting: false,
            param_choices: std::collections::HashMap::new(),
            choices: Arc::new(Mutex::new(Vec::new())),
        }
    }

    /// Run with the parameters as typed, as a Job that can be cancelled.
    pub fn run(&mut self, s: &hs_core::Services, provider: &Arc<dyn BiProvider>) {
        let Loaded::Ready(card) = &self.card else {
            return;
        };
        if matches!(self.run, Run::Running(_)) {
            return;
        }
        self.run_no += 1;
        let no = self.run_no;
        let limit = s.settings.read().analytics.rows_per_run as usize;
        let (p, card, values, inbox) = (
            provider.clone(),
            card.clone(),
            self.values.clone(),
            self.inbox.clone(),
        );
        let title = format!("Run {}", card.name);
        let handle = s.jobs.spawn(title, "analytics", move |h| async move {
            let token = h.cancel_token();
            tokio::select! {
                _ = token.cancelled() => Err("Cancelled".to_string()),
                r = p.run(&card, &values, limit) => {
                    let outcome = r.as_ref().map(|_| ()).map_err(Clone::clone);
                    inbox.lock().run = Some((no, r));
                    outcome
                }
            }
        });
        self.run = Run::Running(handle.id());
    }

    fn cancel(&mut self, s: &hs_core::Services) {
        if let Run::Running(id) = self.run {
            s.jobs.cancel(id);
        }
        // A late answer to the cancelled run is dropped.
        self.run_no += 1;
        self.run = Run::Idle;
    }

    fn export(&mut self, s: &hs_core::Services, provider: &Arc<dyn BiProvider>, f: ExportFormat) {
        let Loaded::Ready(card) = &self.card else {
            return;
        };
        self.exporting = true;
        let (p, card, values, inbox) = (
            provider.clone(),
            card.clone(),
            self.values.clone(),
            self.inbox.clone(),
        );
        s.runtime.spawn(async move {
            let r = p.export(&card, &values, f).await;
            inbox.lock().export = Some((f, r));
        });
    }

    /// Apply what the runtime delivered since the last frame.
    fn drain(&mut self, cx: &mut ToolContext, provider: &Arc<dyn BiProvider>) {
        let (card, run, export) = {
            let mut g = self.inbox.lock();
            (g.card.take(), g.run.take(), g.export.take())
        };
        for (param, values) in self.choices.lock().drain(..) {
            self.param_choices.insert(param, values);
        }
        if let Some(r) = card {
            match r {
                Ok(card) => {
                    // A text parameter may offer a list: ask for it once.
                    for p in &card.params {
                        // A list can belong to a text or a number parameter;
                        // a date has its own field.
                        if p.kind == ParamKind::Date {
                            continue;
                        }
                        let (pr, id, param, ch) = (
                            provider.clone(),
                            card.id.clone(),
                            p.id.clone(),
                            self.choices.clone(),
                        );
                        cx.services.runtime.spawn(async move {
                            if let Ok(values) = pr.card_param_values(&id, &param).await
                                && !values.is_empty()
                            {
                                ch.lock().push((param, values));
                            }
                        });
                    }
                    self.values = card
                        .params
                        .iter()
                        .map(|p| (p.id.clone(), p.default.clone()))
                        .collect();
                    // Open on the card's own display; a table card opens on the table.
                    self.view = if card.display == "table" {
                        View::Table
                    } else {
                        View::Chart
                    };
                    self.card = Loaded::Ready(card);
                    // Metabase runs a question when it is opened.
                    self.run(cx.services, provider);
                }
                Err(e) => self.card = Loaded::Failed(e),
            }
        }
        if let Some((no, r)) = run
            && no == self.run_no
        {
            match (r, &self.card) {
                (Ok(table), Loaded::Ready(card)) => {
                    let done = Done::new(card, table);
                    // A card that cannot be drawn shows its table.
                    if self.view == View::Chart && !done.plan.is_chart() {
                        self.view = View::Table;
                    }
                    self.done = Some(done);
                    self.table = TableState::default();
                    self.run = Run::Idle;
                }
                (Err(e), _) => self.run = Run::Failed(e),
                _ => {}
            }
        }
        if let Some((f, r)) = export {
            self.exporting = false;
            let name = format!("{}.{}", file_stem(&self.node.name), f.ext());
            match r {
                Ok(bytes) => {
                    hs_core::download::save_bytes("analytics-question-export", &name, bytes);
                }
                Err(e) => cx.toast(ToastLevel::Error, e),
            }
        }
        match hs_core::download::saved("analytics-question-export") {
            Some(Ok(path)) => cx.toast(
                ToastLevel::Info,
                cx.services.i18n.t_args(
                    "analytics-exported",
                    &[("path", &path.display().to_string())],
                ),
            ),
            Some(Err(e)) => cx.toast(ToastLevel::Error, e),
            None => {}
        }
    }

    /// The SQL behind the result, and whether Metabase wrote it.
    fn sql(&self) -> Option<(String, bool)> {
        let Loaded::Ready(card) = &self.card else {
            return None;
        };
        match (
            &card.native_sql,
            self.done.as_ref().and_then(|d| d.table.sql.clone()),
        ) {
            (Some(own), _) => Some((own.clone(), false)),
            (None, Some(compiled)) => Some((compiled, true)),
            _ => None,
        }
    }
}

/// A file name from a question's name: no path characters.
fn file_stem(name: &str) -> String {
    let t: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let t = t.trim().to_string();
    if t.is_empty() { "question".into() } else { t }
}

/// Whether `node` opens as a question page.
pub fn is_card(node: &Node) -> bool {
    matches!(node.kind, Kind::Question | Kind::Model | Kind::Metric)
}

/// Draw the page for `node`, opening it first if it is not the one shown.
pub fn page(
    slot: &mut Option<Question>,
    ui: &mut egui::Ui,
    cx: &mut ToolContext,
    theme: &Theme,
    provider: &Arc<dyn BiProvider>,
    node: &Node,
    browse: &mut super::browse::Browse,
) {
    if !slot
        .as_ref()
        .is_some_and(|q| q.node.kind == node.kind && q.node.id == node.id)
    {
        *slot = Some(Question::open(cx.services, provider, node));
    }
    let Some(q) = slot.as_mut() else {
        return;
    };
    q.drain(cx, provider);
    let s = cx.services;
    let url = provider.item_url(node.kind, &node.id);
    form::page_title(
        ui,
        theme,
        &node.name,
        Some(&s.t(&format!("analytics-kind-{}", node.kind.tag()))),
    );
    match &q.card {
        Loaded::Loading => {
            form::centred_row(ui, |ui| {
                ui.spinner();
                ui.label(s.t("analytics-loading"));
            });
            return;
        }
        Loaded::Failed(e) => {
            form::note(ui, theme, ph::WARNING, &hs_core::fmt::sentence(e));
            return;
        }
        Loaded::Ready(_) => {}
    }
    actions(q, ui, cx, theme, provider, &url);
    ui.add_space(form::ROW_GAP);
    params(q, ui, cx, theme);
    ui.add_space(form::PANE_GAP);
    // The question's database, for Open in Database: read once, with the
    // list the Databases section shows.
    browse.ensure_databases(s, provider);
    let db = match &q.card {
        Loaded::Ready(card) => browse.database(&card.database).cloned(),
        _ => None,
    };
    views(q, ui, cx, theme, db.as_ref());
}

fn actions(
    q: &mut Question,
    ui: &mut egui::Ui,
    cx: &mut ToolContext,
    theme: &Theme,
    provider: &Arc<dyn BiProvider>,
    url: &str,
) {
    let s = cx.services;
    form::centred_row_wrapped(ui, |ui| {
        if let Run::Running(_) = q.run {
            if form::button(ui, theme, ph::X, &s.t("analytics-cancel")).clicked() {
                q.cancel(s);
            }
            ui.spinner();
        } else if form::primary_button(ui, theme, &format!("{} {}", ph::PLAY, s.t("analytics-run")))
            .on_hover_text(s.t("analytics-run-tip"))
            .clicked()
        {
            q.run(s, provider);
        }
        if form::button(
            ui,
            theme,
            ph::ARROW_SQUARE_OUT,
            &s.t("analytics-open-browser"),
        )
        .clicked()
        {
            cx.open(
                "browser",
                Some(OpenRequest::Url {
                    url: url.to_string(),
                }),
            );
        }
        if form::button(ui, theme, ph::COPY, &s.t("analytics-copy-link")).clicked() {
            ui.ctx().copy_text(url.to_string());
        }
        let can_export = q.done.is_some() && !q.exporting;
        ui.add_enabled(can_export, |ui: &mut egui::Ui| {
            ui.menu_button(
                format!("{} {}", ph::DOWNLOAD_SIMPLE, s.t("analytics-export")),
                |ui| {
                    for f in ExportFormat::ALL {
                        if ui
                            .button(s.t(&format!("analytics-export-{}", f.ext())))
                            .clicked()
                        {
                            q.export(s, provider, f);
                            ui.close();
                        }
                    }
                },
            )
            .response
        })
        .tip(s.t("analytics-export-tip"));
    });
}

fn params(q: &mut Question, ui: &mut egui::Ui, cx: &mut ToolContext, theme: &Theme) {
    let s = cx.services;
    let Loaded::Ready(card) = &q.card else {
        return;
    };
    if card.params.is_empty() {
        return;
    }
    let months: Vec<String> = (1..=12).map(|m| s.t(&format!("date-month-{m}"))).collect();
    let weekdays: Vec<String> = (1..=7).map(|d| s.t(&format!("date-day-{d}"))).collect();
    let labels = hs_ui::datefield::DateLabels {
        open: &s.t("date-open"),
        today: &s.t("date-today"),
        clear: &s.t("date-clear"),
        months: &months,
        weekdays: &weekdays,
    };
    let list: Vec<Param> = card.params.clone();
    form::field_grid(ui, "analytics-params", |ui| {
        for p in &list {
            let Some(slot) = q.values.iter_mut().find(|(id, _)| *id == p.id) else {
                continue;
            };
            form::label(ui, &p.name);
            match p.kind {
                ParamKind::Date => {
                    hs_ui::datefield::date_field(ui, theme, &p.id, &mut slot.1, &labels);
                }
                ParamKind::Number => match q.param_choices.get(&p.id) {
                    Some(choices) => {
                        form::pick_field_width(
                            ui,
                            theme,
                            &mut slot.1,
                            choices,
                            &s.t("analytics-param-number"),
                            form::FIELD_MIN_WIDTH,
                        );
                    }
                    None => {
                        form::text_field_width(
                            ui,
                            &mut slot.1,
                            &s.t("analytics-param-number"),
                            form::FIELD_MIN_WIDTH,
                        );
                    }
                },
                ParamKind::Text => {
                    // A list the card offers becomes a picker; anything
                    // else stays a typed field (the list may be stale).
                    match q.param_choices.get(&p.id) {
                        Some(choices) => {
                            form::pick_field_width(
                                ui,
                                theme,
                                &mut slot.1,
                                choices,
                                &s.t("analytics-param-text"),
                                form::FIELD_MIN_WIDTH,
                            );
                        }
                        None => {
                            form::text_field_width(
                                ui,
                                &mut slot.1,
                                &s.t("analytics-param-text"),
                                form::FIELD_MIN_WIDTH,
                            );
                        }
                    }
                }
            }
            ui.end_row();
        }
    });
}

fn views(
    q: &mut Question,
    ui: &mut egui::Ui,
    cx: &mut ToolContext,
    theme: &Theme,
    db: Option<&Database>,
) {
    let s = cx.services;
    let labels = [
        s.t("analytics-view-chart"),
        s.t("analytics-view-table"),
        s.t("analytics-view-sql"),
    ];
    let names: Vec<&str> = labels.iter().map(String::as_str).collect();
    let none: [Option<egui::ImageSource<'static>>; 3] = [None, None, None];
    let glyphs = [
        Some((ph::CHART_LINE, theme.text_muted)),
        Some((ph::TABLE, theme.text_muted)),
        Some((ph::CODE, theme.text_muted)),
    ];
    let current = match q.view {
        View::Chart => 0,
        View::Table => 1,
        View::Sql => 2,
    };
    ui.allocate_ui(egui::vec2(ui.available_width().min(420.0), 30.0), |ui| {
        if let Some(i) = hs_ui::tabs::segmented(ui, theme, &names, &none, &glyphs, current) {
            q.view = [View::Chart, View::Table, View::Sql][i];
        }
    });
    ui.add_space(form::PANE_GAP);
    match &q.run {
        Run::Running(_) if q.done.is_none() => {
            form::centred_row(ui, |ui| {
                ui.spinner();
                ui.label(s.t("analytics-running"));
            });
            return;
        }
        Run::Failed(e) => {
            form::note(ui, theme, ph::WARNING, &hs_core::fmt::sentence(e));
            ui.add_space(form::ROW_GAP);
        }
        _ => {}
    }
    let Some(done) = &q.done else {
        form::hint(ui, theme, &s.t("analytics-not-run"));
        return;
    };
    // The status line: how much was read, how long it took.
    let status = s.i18n.t_args(
        "analytics-result-status",
        &[
            ("rows", &done.table.rows.len().to_string()),
            ("ms", &done.table.millis.to_string()),
        ],
    );
    ui.label(egui::RichText::new(status).color(theme.text_muted));
    if done.table.truncated {
        ui.label(
            egui::RichText::new(s.i18n.t_args(
                "analytics-truncated",
                &[("rows", &done.table.rows.len().to_string())],
            ))
            .color(theme.warning),
        );
    }
    ui.add_space(form::PANE_GAP);
    match q.view {
        View::Table => table_view(ui, cx, theme, done, &mut q.table),
        View::Chart => chart_view(ui, cx, theme, done),
        View::Sql => sql_view(ui, cx, theme, q.sql(), db),
    }
}

pub(super) fn table_view(
    ui: &mut egui::Ui,
    cx: &mut ToolContext,
    theme: &Theme,
    done: &Done,
    state: &mut TableState,
) {
    let s = cx.services;
    let height = ui.available_height().max(160.0);
    ui.allocate_ui(egui::vec2(ui.available_width(), height), |ui| {
        DataTable {
            theme,
            columns: &done.specs,
            rows: &done.rows,
            row_height: hs_ui::table::row_height(),
            show_filter: true,
            copy_row_label: &s.t("table-copy-row"),
            built_in_menu: true,
            row_icons: None,
            empty_hint: Some(&s.t("analytics-result-empty")),
        }
        .show(ui, state);
    });
}

fn sql_view(
    ui: &mut egui::Ui,
    cx: &mut ToolContext,
    theme: &Theme,
    sql: Option<(String, bool)>,
    db: Option<&Database>,
) {
    let s = cx.services;
    let Some((text, generated)) = sql else {
        form::note(ui, theme, ph::LIGHTBULB, &s.t("analytics-sql-none"));
        return;
    };
    if generated {
        form::hint(ui, theme, &s.t("analytics-sql-generated"));
        ui.add_space(form::PANE_GAP);
    }
    form::centred_row_wrapped(ui, |ui| {
        if form::button(ui, theme, ph::COPY, &s.t("analytics-sql-copy")).clicked() {
            ui.ctx().copy_text(text.clone());
        }
        super::open_db::button(ui, cx, theme, db, &text);
    });
    ui.add_space(form::PANE_GAP);
    egui::ScrollArea::both()
        .id_salt("analytics-sql")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add(
                egui::Label::new(egui::RichText::new(text).monospace())
                    .selectable(true)
                    .wrap_mode(egui::TextWrapMode::Extend),
            );
        });
}

pub(super) fn chart_view(ui: &mut egui::Ui, cx: &mut ToolContext, theme: &Theme, done: &Done) {
    let s = cx.services;
    match &done.plan {
        Plan::Table(reason) => {
            let key = match reason {
                Reason::NotDrawn => "analytics-chart-not-drawn",
                Reason::NoRows => "analytics-result-empty",
                Reason::NoNumbers => "analytics-chart-no-numbers",
                Reason::IsTable => "analytics-chart-is-table",
            };
            form::note(ui, theme, ph::LIGHTBULB, &s.t(key));
        }
        plan => hs_ui::chart::show(ui, theme, plan),
    }
}
