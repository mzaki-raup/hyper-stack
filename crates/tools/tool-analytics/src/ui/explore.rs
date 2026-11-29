//! Grafana Explore (docs/tools/analytics.md §4.12): one data source, a
//! query in its own language and a time range, run as a Job and read as a
//! table or a chart. Read-only: the query API is the only thing called.

use std::sync::Arc;

use hs_core::jobs::JobId;
use hs_core::tool::{OpenRequest, ToolContext};
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::table::TableState;
use hs_ui::theme::Theme;
use parking_lot::Mutex;

use super::question::{Done, chart_view, table_view};
use crate::provider::grafana::{DEFAULT_RANGE, RANGES, range_bounds};
use crate::provider::{BiProvider, Card, Kind, Node, Result, Table};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum View {
    Chart,
    Table,
}

enum Loaded {
    Ready(Box<Done>),
}

enum Run {
    Idle,
    Running(JobId),
    Failed(String),
}

#[derive(Default)]
struct Inbox {
    run: Option<(u64, Result<Table>)>,
}

pub struct Explore {
    node: Node,
    query: String,
    range: String,
    run: Run,
    result: Option<Loaded>,
    table: TableState,
    view: View,
    run_no: u64,
    inbox: Arc<Mutex<Inbox>>,
}

impl Explore {
    fn open(node: &Node) -> Explore {
        Explore {
            node: node.clone(),
            query: String::new(),
            range: DEFAULT_RANGE.to_string(),
            run: Run::Idle,
            result: None,
            table: TableState::default(),
            view: View::Table,
            run_no: 0,
            inbox: Arc::new(Mutex::new(Inbox::default())),
        }
    }

    /// Run the query as a Job that can be cancelled.
    pub fn run(&mut self, s: &hs_core::Services, provider: &Arc<dyn BiProvider>) {
        if self.query.trim().is_empty() || matches!(self.run, Run::Running(_)) {
            return;
        }
        self.run_no += 1;
        let no = self.run_no;
        let limit = s.settings.read().analytics.rows_per_run as usize;
        let (from, to) = range_bounds(&self.range);
        let (p, id, query, inbox) = (
            provider.clone(),
            self.node.id.clone(),
            self.query.clone(),
            self.inbox.clone(),
        );
        let title = format!("Explore {}", self.node.name);
        let handle = s.jobs.spawn(title, "analytics", move |h| async move {
            let token = h.cancel_token();
            tokio::select! {
                _ = token.cancelled() => Err("Cancelled".to_string()),
                r = p.explore(&id, &query, from, to, limit) => {
                    let outcome = r.as_ref().map(|_| ()).map_err(Clone::clone);
                    inbox.lock().run = Some((no, r));
                    outcome
                }
            }
        });
        self.run = Run::Running(handle.id());
        self.result = None;
    }

    fn cancel(&mut self, s: &hs_core::Services) {
        if let Run::Running(id) = self.run {
            s.jobs.cancel(id);
        }
        self.run_no += 1;
        self.run = Run::Idle;
    }

    fn drain(&mut self) {
        let run = {
            let mut g = self.inbox.lock();
            g.run.take()
        };
        let Some((no, r)) = run else {
            return;
        };
        if no != self.run_no {
            return;
        }
        match r {
            Ok(table) => {
                let card = Card {
                    id: self.node.id.clone(),
                    kind: Kind::Question,
                    name: self.node.name.clone(),
                    description: String::new(),
                    display: "line".into(),
                    native_sql: None,
                    database: String::new(),
                    params: Vec::new(),
                    viz: serde_json::Value::Null,
                };
                let done = Done::new(&card, table);
                self.view = if done.plan.is_chart() {
                    View::Chart
                } else {
                    View::Table
                };
                self.result = Some(Loaded::Ready(Box::new(done)));
                self.table = TableState::default();
                self.run = Run::Idle;
            }
            Err(e) => self.run = Run::Failed(e),
        }
    }
}

/// Draw the page for the data source `node`, opening it first if it is not
/// the one shown.
pub fn page(
    slot: &mut Option<Explore>,
    ui: &mut egui::Ui,
    cx: &mut ToolContext,
    theme: &Theme,
    provider: &Arc<dyn BiProvider>,
    node: &Node,
) {
    if !slot.as_ref().is_some_and(|e| e.node.id == node.id) {
        *slot = Some(Explore::open(node));
    }
    let Some(e) = slot.as_mut() else {
        return;
    };
    e.drain();
    let s = cx.services;
    let url = provider.item_url(node.kind, &node.id);
    form::page_title(
        ui,
        theme,
        &node.name,
        Some(&s.t("analytics-kind-datasource")),
    );
    ui.add_space(form::ROW_GAP);
    form::centred_row_wrapped(ui, |ui| {
        if let Run::Running(_) = e.run {
            if form::button(ui, theme, ph::X, &s.t("analytics-cancel")).clicked() {
                e.cancel(s);
            }
            ui.spinner();
        } else if form::primary_button(
            ui,
            theme,
            &format!("{} {}", ph::PLAY, s.t("analytics-explore-run")),
        )
        .on_hover_text(s.t("analytics-explore-run-tip"))
        .clicked()
        {
            e.run(s, provider);
        }
        if form::button(
            ui,
            theme,
            ph::ARROW_SQUARE_OUT,
            &s.t("analytics-open-browser"),
        )
        .clicked()
        {
            cx.open("browser", Some(OpenRequest::Url { url: url.clone() }));
        }
        let labels: Vec<String> = RANGES.iter().map(|(n, _)| (*n).to_string()).collect();
        form::pick_field_width(ui, theme, &mut e.range, &labels, DEFAULT_RANGE, 170.0);
    });
    ui.add_space(form::PANE_GAP);
    form::label(ui, &s.t("analytics-explore-query"));
    ui.add_space(2.0);
    egui::ScrollArea::vertical()
        .id_salt("analytics-explore-query")
        .max_height(90.0)
        .show(ui, |ui| {
            ui.add(
                egui::TextEdit::multiline(&mut e.query)
                    .hint_text(s.t("analytics-explore-hint"))
                    .desired_width(f32::INFINITY)
                    .font(egui::TextStyle::Monospace),
            );
        });
    ui.add_space(form::PANE_GAP);
    match &e.result {
        None => {
            if let Run::Failed(msg) = &e.run {
                form::note(ui, theme, ph::WARNING, &hs_core::fmt::sentence(msg));
            } else if !matches!(e.run, Run::Running(_)) {
                form::hint(ui, theme, &s.t("analytics-explore-not-run"));
            }
        }
        Some(Loaded::Ready(done)) => {
            let labels = [s.t("analytics-view-chart"), s.t("analytics-view-table")];
            let names: Vec<&str> = labels.iter().map(String::as_str).collect();
            let none: [Option<egui::ImageSource<'static>>; 2] = [None, None];
            let glyphs = [
                Some((ph::CHART_LINE, theme.text_muted)),
                Some((ph::TABLE, theme.text_muted)),
            ];
            let current = if e.view == View::Chart { 0 } else { 1 };
            ui.allocate_ui(egui::vec2(ui.available_width().min(300.0), 30.0), |ui| {
                if let Some(i) = hs_ui::tabs::segmented(ui, theme, &names, &none, &glyphs, current)
                {
                    e.view = if i == 0 { View::Chart } else { View::Table };
                }
            });
            ui.add_space(form::PANE_GAP);
            let status = s.i18n.t_args(
                "analytics-result-status",
                &[
                    ("rows", &done.table.rows.len().to_string()),
                    ("ms", &done.table.millis.to_string()),
                ],
            );
            ui.label(egui::RichText::new(status).color(theme.text_muted));
            ui.add_space(form::PANE_GAP);
            match e.view {
                View::Table => table_view(ui, cx, theme, done, &mut e.table),
                View::Chart => chart_view(ui, cx, theme, done),
            }
        }
    }
}
