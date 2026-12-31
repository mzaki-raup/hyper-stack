//! The Runner tab (docs/tools/api-client.md §9): a collection's or a
//! folder's run, its options, the results as they arrive and the picked
//! result's detail beside them.

use std::path::PathBuf;

use hs_core::jobs::{JobId, Progress};
use hs_core::runtime::Offload;
use hs_core::tool::{ToastLevel, ToolContext};
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::table::{ColumnSpec, DataTable, TableState};
use hs_ui::theme::Theme;

use crate::runner::{self, DataRow, Options, Past, Report, Row, Shared, Totals};
use crate::{ApiAsk, ApiTool};

/// A data file read off the UI thread: its path, and its rows or why not.
type DataRead = Offload<(PathBuf, Result<Vec<DataRow>, String>)>;

/// What a Runner tab keeps between frames.
#[derive(Default)]
pub(crate) struct RunnerView {
    options: Options,
    /// The data file as picked, its rows, or why it could not be read.
    data_path: Option<PathBuf>,
    data: Vec<DataRow>,
    data_error: Option<String>,
    data_reading: Option<DataRead>,
    /// The run under way: what it shares and its Job.
    live: Option<(Shared, JobId)>,
    /// How many requests the run under way will make.
    total: usize,
    /// The results shown: of the run under way, the last run, or a past
    /// report that was opened.
    rows: Vec<Row>,
    /// The table's text for `rows`, added to as results arrive.
    cells: Vec<Vec<String>>,
    totals: Totals,
    /// The finished or opened report, for Export HTML.
    report: Option<Report>,
    /// The results shown are a past report's: they have no response detail.
    from_file: bool,
    table: TableState,
    /// The picked row's console lines and where each names its level,
    /// read when the pick changes.
    levels: Option<(usize, Vec<Option<hs_ui::loglevel::Span>>)>,
    past: Vec<Past>,
    past_listed: bool,
    past_listing: Option<Offload<Vec<Past>>>,
    opening: Option<Offload<Result<Report, String>>>,
    exporting: Option<Offload<Result<PathBuf, String>>>,
}

impl RunnerView {
    /// Read the picked data file off the UI thread.
    pub(crate) fn read_data(&mut self, path: PathBuf, cx: &mut ToolContext) {
        self.data_reading = Some(cx.services.runtime.offload(move || {
            let rows = std::fs::read_to_string(&path)
                .map_err(|e| e.to_string())
                .and_then(|text| runner::parse_data(&text));
            (path, rows)
        }));
    }

    /// Write the report in front to `path` as a page, off the UI thread.
    pub(crate) fn export(&mut self, path: PathBuf, cx: &mut ToolContext) {
        let Some(report) = self.report.clone() else {
            return;
        };
        let words = words(cx.services);
        self.exporting = Some(cx.services.runtime.offload(move || {
            std::fs::write(&path, report.html(&words))
                .map(|()| path.clone())
                .map_err(|e| format!("{}: {e}", path.display()))
        }));
    }

    fn show_rows(&mut self, rows: Vec<Row>) {
        self.rows.clear();
        self.cells.clear();
        self.totals = Totals::default();
        self.table = TableState::default();
        self.levels = None;
        for r in rows {
            self.push(r);
        }
    }

    fn push(&mut self, row: Row) {
        self.cells.push(cells(&row));
        self.rows.push(row);
        self.totals = Totals::of(&self.rows);
    }

    /// Take in what arrived since the last frame.
    fn poll(&mut self, collection_id: &str, cx: &mut ToolContext) {
        let s = cx.services;
        if let Some((path, rows)) = self.data_reading.as_ref().and_then(Offload::take) {
            self.data_reading = None;
            match rows {
                Ok(rows) if rows.is_empty() => {
                    self.data_error = Some(s.t("api-run-data-empty"));
                    self.data.clear();
                }
                Ok(rows) => {
                    self.options.iterations = (rows.len() as u32).clamp(1, runner::MAX_ITERATIONS);
                    self.data = rows;
                    self.data_error = None;
                }
                Err(e) => {
                    self.data_error = Some(e);
                    self.data.clear();
                }
            }
            self.data_path = Some(path);
        }
        if let Some(list) = self.past_listing.as_ref().and_then(Offload::take) {
            self.past_listing = None;
            self.past = list;
        }
        if !self.past_listed {
            self.past_listed = true;
            self.list_past(collection_id, cx);
        }
        if let Some(opened) = self.opening.as_ref().and_then(Offload::take) {
            self.opening = None;
            match opened {
                Ok(report) => {
                    self.show_rows(report.rows.clone());
                    self.report = Some(report);
                    self.from_file = true;
                }
                Err(e) => cx.toast(ToastLevel::Error, e),
            }
        }
        if let Some(written) = self.exporting.as_ref().and_then(Offload::take) {
            self.exporting = None;
            match written {
                Ok(path) => cx.toast(
                    ToastLevel::Success,
                    s.i18n
                        .t_args("api-exported", &[("path", &path.display().to_string())]),
                ),
                Err(e) => cx.toast(ToastLevel::Error, e),
            }
        }
        let Some((live, _)) = &self.live else {
            return;
        };
        let (new, total, done) = {
            let mut l = live.lock();
            (
                l.rows.get(self.rows.len()..).unwrap_or_default().to_vec(),
                l.total,
                l.done.take(),
            )
        };
        self.total = total;
        for r in new {
            self.push(r);
        }
        if let Some((report, saved)) = done {
            self.live = None;
            let t = report.totals();
            let cancelled = report.cancelled;
            self.report = Some(report);
            match saved {
                Err(e) => cx.toast(ToastLevel::Error, e),
                Ok(_) if cancelled => cx.toast(ToastLevel::Info, s.t("api-run-cancelled")),
                Ok(_) => cx.toast(
                    if t.failed == 0 {
                        ToastLevel::Success
                    } else {
                        ToastLevel::Error
                    },
                    s.i18n.t_args(
                        "api-run-finished",
                        &[
                            ("requests", &t.requests.to_string()),
                            ("failed", &t.failed.to_string()),
                        ],
                    ),
                ),
            }
            self.list_past(collection_id, cx);
        }
    }

    fn list_past(&mut self, collection_id: &str, cx: &mut ToolContext) {
        let dir = runner::reports_dir(cx.services.workspace.read().root());
        let id = collection_id.to_string();
        self.past_listing = Some(
            cx.services
                .runtime
                .offload(move || runner::past_reports(&dir, &id)),
        );
    }
}

/// A row's cells, in the table's column order.
fn cells(r: &Row) -> Vec<String> {
    let name = if r.folder.is_empty() {
        r.name.clone()
    } else {
        format!("{} / {}", r.folder, r.name)
    };
    vec![
        r.iteration.to_string(),
        format!("{} {name}", r.method),
        if r.status == 0 {
            "-".to_string()
        } else {
            format!("{} {}", r.status, r.status_text)
        },
        format!("{} ms", r.millis),
        format!("{} B", r.size),
        if r.tests.is_empty() {
            "-".to_string()
        } else {
            format!("{} / {}", r.tests_passed(), r.tests.len())
        },
    ]
}

fn words(s: &hs_core::Services) -> runner::Words {
    runner::Words {
        title: s.t("api-run-report"),
        collection: s.t("api-run-collection"),
        folder: s.t("api-run-folder"),
        environment: s.t("api-run-environment"),
        started: s.t("api-run-started"),
        duration: s.t("api-run-duration"),
        requests: s.t("dash-requests"),
        failed: s.t("api-run-failed"),
        skipped: s.t("api-run-skipped-count"),
        tests: s.t("api-run-tests"),
        cancelled: s.t("api-run-was-cancelled"),
        iteration: s.t("api-run-col-iteration"),
        request: s.t("api-run-col-request"),
        status: s.t("api-run-col-status"),
        time: s.t("api-run-col-time"),
        size: s.t("api-run-col-size"),
        passed: s.t("api-run-passed"),
    }
}

/// Start the run of `folder` of the collection `cid` (the whole collection
/// for `None`) as a Job.
fn start(t: &mut ApiTool, cid: &str, folder: Option<&str>, cx: &mut ToolContext) {
    let s = cx.services;
    if t.runner.live.is_some() {
        return;
    }
    let Some(c) = t.collections.iter().find(|c| c.id == cid) else {
        return;
    };
    let input = runner::Input {
        collection: c.clone(),
        folder: folder.map(str::to_string),
        libraries: t.libraries.clone(),
        globals: t.globals.clone(),
        options: t.runner.options.clone(),
        data: t.runner.data.clone(),
        data_file: t
            .runner
            .data_path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
    };
    let title = s.i18n.t_args("api-run-job", &[("name", &c.name)]);
    let live = Shared::default();
    let shared = live.clone();
    let services = s.clone();
    let dir = runner::reports_dir(s.workspace.read().root());
    let waker = s.runtime.waker();
    let handle = s.jobs.spawn(title, "api", move |job| async move {
        let cancel = job.cancel_token();
        let progress = {
            let (job, waker) = (job.clone(), waker.clone());
            move |part: f32| {
                job.set_progress(Progress::Fraction(part));
                waker.request_repaint();
            }
        };
        let report = runner::run(&services, &input, &cancel, &shared, &progress).await;
        let cancelled = report.cancelled;
        let to_save = report.clone();
        let saved = tokio::task::spawn_blocking(move || runner::save_report(&dir, &to_save))
            .await
            .unwrap_or_else(|e| Err(e.to_string()));
        shared.lock().done = Some((report, saved));
        waker.request_repaint();
        if cancelled {
            Err("cancelled".to_string())
        } else {
            Ok(())
        }
    });
    t.runner.show_rows(Vec::new());
    t.runner.report = None;
    t.runner.from_file = false;
    t.runner.total = 0;
    t.runner.live = Some((live, handle.id()));
}

pub(crate) fn show(
    t: &mut ApiTool,
    cid: &str,
    folder: Option<&str>,
    ui: &mut egui::Ui,
    cx: &mut ToolContext,
    theme: &Theme,
) {
    let s = cx.services;
    t.runner.poll(cid, cx);
    let mark = form::Mark::glyph(ph::PLAY, Some(crate::ACTIVITY_COLOUR)).sized(26.0);
    let Some(c) = t.collections.iter().find(|c| c.id == cid) else {
        form::page_title_marked(ui, theme, mark, &s.t("api-run-title"), None);
        form::hint(ui, theme, &s.t("api-manage-missing"));
        return;
    };
    let folder_name = folder.and_then(|f| runner::folder_name(c, f));
    let count = runner::request_ids(c, folder).len();
    let title = match &folder_name {
        Some(f) => format!("{} - {} / {f}", s.t("api-run-title"), c.name),
        None => format!("{} - {}", s.t("api-run-title"), c.name),
    };
    form::page_title_marked(ui, theme, mark, &title, Some(&s.t("api-run-hint")));
    let running = t.runner.live.is_some();
    let protected = s
        .environments
        .read()
        .active_env()
        .filter(|e| e.protected)
        .map(|e| e.name.clone());
    let mut run = false;
    let mut cancel = false;
    let mut open_past: Option<PathBuf> = None;

    // The options. They are the next run's, so they rest while one runs.
    form::centred_row_wrapped(ui, |ui| {
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
        let v = &mut t.runner;
        hs_ui::toolbar::label(ui, s.t("api-run-iterations"));
        ui.add_enabled(
            !running,
            hs_ui::scroll::Wheel(
                egui::DragValue::new(&mut v.options.iterations).range(1..=runner::MAX_ITERATIONS),
            ),
        );
        ui.add_space(form::OPTION_GAP);
        hs_ui::toolbar::label(ui, s.t("api-run-delay"));
        ui.add_enabled(
            !running,
            hs_ui::scroll::Wheel(
                egui::DragValue::new(&mut v.options.delay_ms)
                    .range(0..=60_000)
                    .speed(10),
            ),
        );
        ui.add_space(form::OPTION_GAP);
        ui.add_enabled(
            !running,
            egui::Checkbox::new(&mut v.options.stop_on_failure, s.t("api-run-stop")),
        );
        if let Some(env) = &protected {
            ui.add_space(form::OPTION_GAP);
            ui.add_enabled(
                !running,
                egui::Checkbox::new(
                    &mut v.options.allow_protected,
                    s.i18n.t_args("api-run-allow", &[("env", env)]),
                ),
            );
        }
    });
    ui.add_space(form::ROW_GAP);
    form::centred_row_wrapped(ui, |ui| {
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
        let v = &mut t.runner;
        hs_ui::toolbar::label(ui, s.t("api-run-data"));
        let mut shown = v
            .data_path
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        let browse = s.t("api-run-browse");
        let clear = s.t("api-run-clear");
        let room = form::button_width(ui, ph::FOLDER_OPEN, &browse)
            + form::button_width(ui, ph::X, &clear)
            + 2.0 * form::BUTTON_GAP
            + ui.spacing().item_spacing.x * 2.0;
        // A path is long: the field may take more than a form field's
        // usual most, and still leaves its two buttons their room.
        let width = (ui.available_width() - room - 48.0).clamp(200.0, 900.0);
        ui.add_enabled(
            false,
            form::line_edit(&mut shown)
                .hint_text(s.t("api-run-data-hint"))
                .desired_width(width),
        );
        if ui
            .add_enabled(!running, |ui: &mut egui::Ui| {
                form::button(ui, theme, ph::FOLDER_OPEN, &browse)
            })
            .clicked()
        {
            t.file_ask.ask(ApiAsk::RunData, || {
                hs_core::file_dialog::Dialog::new()
                    .add_filter("CSV, JSON", &["csv", "json"])
                    .pick_file()
            });
        }
        if ui
            .add_enabled(!running && v.data_path.is_some(), |ui: &mut egui::Ui| {
                form::button(ui, theme, ph::X, &clear)
            })
            .clicked()
        {
            v.data_path = None;
            v.data.clear();
            v.data_error = None;
        }
    });
    {
        let v = &t.runner;
        if let Some(e) = &v.data_error {
            ui.add_space(form::ROW_GAP);
            ui.colored_label(theme.error, e);
        } else if let Some(first) = v.data.first() {
            ui.add_space(form::ROW_GAP);
            let names: Vec<&str> = first.iter().map(|(k, _)| k.as_str()).collect();
            form::hint(
                ui,
                theme,
                &s.i18n.t_args(
                    "api-run-data-rows",
                    &[
                        ("rows", &v.data.len().to_string()),
                        ("names", &names.join(", ")),
                    ],
                ),
            );
        }
    }
    ui.add_space(form::ROW_GAP);
    form::centred_row_wrapped(ui, |ui| {
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
        if running {
            if form::button(ui, theme, ph::STOP, &s.t("api-cancel")).clicked() {
                cancel = true;
            }
            ui.spinner();
        } else if ui
            .add_enabled(count > 0, |ui: &mut egui::Ui| {
                form::primary_button(ui, theme, &format!("{} {}", ph::PLAY, s.t("api-run-run")))
            })
            .clicked()
        {
            run = true;
        }
        ui.add_space(form::BUTTON_GAP);
        if ui
            .add_enabled(
                !running && t.runner.report.is_some(),
                |ui: &mut egui::Ui| form::button(ui, theme, ph::EXPORT, &s.t("api-run-export")),
            )
            .clicked()
        {
            let name = format!("{}.html", hs_core::storage::slug(&c.name));
            t.file_ask.ask(ApiAsk::RunReport, || {
                hs_core::file_dialog::Dialog::new()
                    .add_filter("HTML", &["html"])
                    .set_file_name(name)
                    .save_file()
            });
        }
        ui.add_space(form::BUTTON_GAP);
        hs_ui::toolbar::label(ui, s.t("api-run-past"));
        // A dropdown stays in what is left of its row, so its caption
        // (which does move to the next row) leads it.
        form::growing_combo(ui, egui::Id::new(("api-run-past", cid)))
            .selected_text(match t.runner.past.len() {
                0 => s.t("api-run-past-none"),
                n => s
                    .i18n
                    .t_args("api-run-past-count", &[("count", &n.to_string())]),
            })
            .show_ui(ui, |ui| {
                for p in &t.runner.past {
                    let text = format!(
                        "{}   {}{} / {}",
                        p.started,
                        if p.folder.is_empty() {
                            String::new()
                        } else {
                            format!("{}   ", p.folder)
                        },
                        p.requests - p.failed,
                        p.requests
                    );
                    if form::selectable_label(ui, false, text).clicked() && !running {
                        open_past = Some(p.path.clone());
                    }
                }
            });
    });
    ui.add_space(form::PANE_GAP);
    ui.separator();
    ui.add_space(form::PANE_GAP);

    // The totals of what is shown.
    {
        let v = &t.runner;
        let tot = v.totals;
        let requests = if running {
            format!("{} / {}", tot.requests, v.total)
        } else if v.rows.is_empty() {
            count.to_string()
        } else {
            tot.requests.to_string()
        };
        hs_ui::dashboard::stats(
            ui,
            theme,
            &[
                hs_ui::dashboard::Stat {
                    icon: ph::PAPER_PLANE_TILT,
                    value: &requests,
                    label: &s.t("dash-requests"),
                    picture: None,
                },
                hs_ui::dashboard::Stat {
                    icon: ph::X_CIRCLE,
                    value: &tot.failed.to_string(),
                    label: &s.t("api-run-failed"),
                    picture: None,
                },
                hs_ui::dashboard::Stat {
                    icon: ph::PROHIBIT,
                    value: &tot.skipped.to_string(),
                    label: &s.t("api-run-skipped-count"),
                    picture: None,
                },
                hs_ui::dashboard::Stat {
                    icon: ph::LIST_CHECKS,
                    value: &format!("{} / {}", tot.tests - tot.tests_failed, tot.tests),
                    label: &s.t("api-run-tests"),
                    picture: None,
                },
                hs_ui::dashboard::Stat {
                    icon: ph::TIMER,
                    value: &format!("{} ms", tot.millis),
                    label: &s.t("api-run-col-time"),
                    picture: None,
                },
            ],
        );
    }
    ui.add_space(form::PANE_GAP);

    // The picked result's detail in a column of its own, the table in
    // what is left.
    let picked = t.runner.table.selected.filter(|i| *i < t.runner.rows.len());
    if let Some(i) = picked {
        if t.runner.levels.as_ref().map(|(at, _)| *at) != Some(i) {
            let levels = crate::log_levels(&t.runner.rows[i].detail.logs);
            t.runner.levels = Some((i, levels));
        }
        egui::Panel::right(ui.id().with(("api-run-detail", cid)))
            .resizable(true)
            .default_size(460.0)
            .size_range(320.0..=900.0)
            .show(ui, |ui| detail(ui, theme, s, &t.runner, i));
    }
    let columns = [
        ColumnSpec::new(s.t("api-run-col-iteration"), 50.0).numeric(),
        ColumnSpec::new(s.t("api-run-col-request"), 320.0),
        ColumnSpec::new(s.t("api-run-col-status"), 130.0),
        ColumnSpec::new(s.t("api-run-col-time"), 90.0).numeric(),
        ColumnSpec::new(s.t("api-run-col-size"), 90.0).numeric(),
        ColumnSpec::new(s.t("api-run-tests"), 100.0).numeric(),
    ];
    let v = &mut t.runner;
    let (rows, state) = (&v.rows, &mut v.table);
    let empty = if count == 0 {
        s.t("api-run-no-requests")
    } else {
        s.t("api-run-empty")
    };
    DataTable {
        theme,
        columns: &columns,
        rows: &v.cells,
        row_height: hs_ui::table::row_height(),
        show_filter: false,
        copy_row_label: &s.t("table-copy-row"),
        built_in_menu: true,
        row_icons: None,
        empty_hint: Some(&empty),
    }
    .show_coloured(ui, state, &|row, col| {
        let r = rows.get(row)?;
        match col {
            2 | 5 if r.skipped => Some(theme.warning),
            2 if r.status == 0 || !r.error.is_empty() => Some(theme.error),
            2 => Some(theme.success),
            5 if r.tests.iter().any(|t| !t.passed) => Some(theme.error),
            5 if !r.tests.is_empty() => Some(theme.success),
            _ => None,
        }
    });

    if run {
        start(t, cid, folder, cx);
    }
    if cancel && let Some((_, id)) = &t.runner.live {
        s.jobs.cancel(*id);
    }
    if let Some(path) = open_past {
        t.runner.opening = Some(s.runtime.offload(move || {
            hs_core::storage::read_json::<Report>(&path).map_err(|e| e.to_string())
        }));
    }
}

/// The picked result: what was asked, what the tests said, what the
/// scripts logged and what came back.
fn detail(ui: &mut egui::Ui, theme: &Theme, s: &hs_core::Services, v: &RunnerView, i: usize) {
    let r = &v.rows[i];
    ui.add_space(form::PANE_GAP);
    // A step above the sub-sections under it (Tests, Headers, Body).
    let size = ui.text_style_height(&egui::TextStyle::Body) + 3.0;
    ui.label(
        egui::RichText::new(s.t("api-run-detail"))
            .size(size)
            .strong()
            .color(theme.text),
    );
    ui.add_space(form::PANE_GAP);
    ui.separator();
    ui.add_space(form::PANE_GAP);
    ui.horizontal_wrapped(|ui| {
        let colour = crate::ui::method_rgb(&r.method).unwrap_or(theme.text);
        ui.colored_label(colour, &r.method);
        ui.label(&r.name);
    });
    ui.add_space(form::PANE_GAP);
    ui.separator();
    ui.add_space(form::PANE_GAP);
    egui::ScrollArea::vertical()
        .id_salt("api-run-detail-scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add(egui::Label::new(egui::RichText::new(&r.url).monospace()).wrap());
            if !r.error.is_empty() {
                ui.add_space(form::ROW_GAP);
                ui.add(
                    egui::Label::new(egui::RichText::new(&r.error).color(if r.skipped {
                        theme.warning
                    } else {
                        theme.error
                    }))
                    .wrap(),
                );
            }
            form::subsection(ui, theme, &s.t("api-run-tests"));
            if r.tests.is_empty() {
                form::hint(ui, theme, &s.t("api-run-no-tests"));
            }
            for x in &r.tests {
                ui.horizontal_wrapped(|ui| {
                    ui.colored_label(
                        if x.passed { theme.success } else { theme.error },
                        if x.passed {
                            hs_ui::icons::CHECK
                        } else {
                            hs_ui::icons::ERROR
                        },
                    );
                    ui.label(&x.name);
                    if !x.passed {
                        ui.colored_label(theme.text_muted, &x.message);
                    }
                });
            }
            if v.from_file {
                ui.add_space(form::ROW_GAP);
                form::hint(ui, theme, &s.t("api-run-not-saved"));
                return;
            }
            if !r.detail.logs.is_empty() {
                form::subsection(ui, theme, &s.t("api-resp-console"));
                let levels = v.levels.as_ref().map(|(_, l)| l.as_slice()).unwrap_or(&[]);
                crate::ui::console_lines(ui, theme, &r.detail.logs, levels);
            }
            if !r.detail.headers.is_empty() {
                form::subsection(ui, theme, &s.t("api-resp-headers"));
                form::detail_table(
                    ui,
                    theme,
                    "api-run-detail-headers",
                    r.detail
                        .headers
                        .iter()
                        .map(|(k, v)| (k.as_str(), v.as_str())),
                );
            }
            if !r.detail.body.is_empty() {
                form::subsection(ui, theme, &s.t("api-resp-body"));
                ui.add(egui::Label::new(egui::RichText::new(&r.detail.body).monospace()).wrap());
                if r.detail.body_cut {
                    ui.add_space(form::ROW_GAP);
                    form::hint(ui, theme, &s.t("api-run-body-cut"));
                }
            }
        });
}
