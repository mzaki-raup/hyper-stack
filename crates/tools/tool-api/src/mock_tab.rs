//! The Mock tab (docs/tools/api-client.md §13): what is served, Start and
//! Stop, and the requests that came in.

use std::cell::Cell;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use hs_core::Services;
use hs_core::jobs::{JobId, Progress};
use hs_core::runtime::Offload;
use hs_core::tool::{ToastLevel, ToolContext};
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::table::{ColumnSpec, DataTable, TableState};
use hs_ui::theme::Theme;
use hs_ui::tip::TipExt;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::mock::{self, Route, Shared, Status};
use crate::model::Collection;
use crate::{ApiAsk, ApiTool, TabMode};

/// The tab's glyph, wherever the mock server is named.
pub(crate) const ICON: &str = ph::HARD_DRIVES;

/// Where a Mock tab's routes come from.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum MockSource {
    #[default]
    None,
    Collection(String),
    /// An OpenAPI file, read without being imported.
    File(PathBuf),
}

impl MockSource {
    pub(crate) fn uri(&self) -> String {
        match self {
            Self::None => "api://mock".to_string(),
            Self::Collection(id) => format!("api://mock/{id}"),
            Self::File(p) => format!("api://mock/file/{}", p.display()),
        }
    }

    /// The source `rest` of an `api://` address names, if it is one.
    pub(crate) fn of(rest: &str) -> Option<Self> {
        if rest == "mock" {
            return Some(Self::None);
        }
        let rest = rest.strip_prefix("mock/")?;
        Some(match rest.strip_prefix("file/") {
            Some(p) => Self::File(PathBuf::from(p)),
            None => Self::Collection(rest.to_string()),
        })
    }
}

/// A server that was started from this tab. It ends with the tab, whose
/// Stop is the way to it.
struct Live {
    shared: Arc<Shared>,
    cancel: CancellationToken,
    job: JobId,
}

impl Drop for Live {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

#[derive(Default)]
pub(crate) struct MockView {
    /// Off when the source has changed since the routes were made of it.
    pub(crate) fresh: Cell<bool>,
    reading: Option<Offload<Result<Collection, String>>>,
    routes: Arc<Vec<Route>>,
    route_cells: Vec<Vec<String>>,
    route_table: TableState,
    /// Why the file could not be read, or the server not started.
    error: Option<String>,
    /// Listen on every address: asked for each time, never kept.
    everyone: bool,
    confirm_everyone: bool,
    live: Option<Live>,
    /// The log is in front, not the routes.
    show_log: bool,
    log_cells: Vec<Vec<String>>,
    log_status: Vec<u16>,
    /// The shared count the log's cells were made at.
    log_seen: Option<u64>,
    log_table: TableState,
}

impl MockView {
    /// `none` is what the table says of a route without an example.
    fn take(&mut self, routes: Vec<Route>, none: &str) {
        self.route_cells = routes
            .iter()
            .map(|r| {
                vec![
                    r.method.clone(),
                    r.path.clone(),
                    r.name.clone(),
                    match r.first_example() {
                        // Most are named by their status: `200 OK`.
                        Some(e) if e.name.starts_with(&e.status.to_string()) => e.name.clone(),
                        Some(e) => format!("{} · {}", e.status, e.name),
                        None => none.to_string(),
                    },
                    r.examples.len().to_string(),
                ]
            })
            .collect();
        self.route_table.selected = None;
        self.routes = Arc::new(routes);
        if let Some(live) = &self.live {
            *live.shared.routes.write() = self.routes.clone();
        }
    }

    /// Forget the source that was: another one was picked.
    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }

    /// Lay the log out again when a request came in.
    fn read_log(&mut self) {
        let Some(live) = &self.live else { return };
        let total = live.shared.total.load(Ordering::Relaxed);
        if self.log_seen != Some(total) {
            self.log_seen = Some(total);
            let log = live.shared.log.lock();
            // The newest first, so it is in sight without scrolling.
            self.log_status = log.iter().rev().map(|l| l.status).collect();
            self.log_cells = log.iter().rev().map(log_row).collect();
            self.log_table.selected = None;
        }
    }

    /// The address of the running server.
    fn address(&self) -> Option<SocketAddr> {
        match *self.live.as_ref()?.shared.status.lock() {
            Status::Running(at) => Some(at),
            _ => None,
        }
    }
}

/// Bring the routes up to the source, and the server's end into the tab.
fn poll(t: &mut ApiTool, source: &MockSource, s: &Services) {
    let none = s.t("api-mock-no-example");
    let v = &mut t.mock;
    if !v.fresh.replace(true) {
        match source {
            MockSource::None => v.take(Vec::new(), &none),
            MockSource::Collection(id) => {
                let found = t.collections.iter().find(|c| &c.id == id);
                v.take(found.map(mock::routes).unwrap_or_default(), &none);
            }
            MockSource::File(path) => {
                let path = path.clone();
                let read = move || crate::importers::import_file(&path);
                v.reading = Some(s.runtime.offload(read));
            }
        }
    }
    if let Some(read) = v.reading.as_ref().and_then(Offload::take) {
        v.reading = None;
        match read {
            Ok(c) => {
                v.error = None;
                v.take(mock::routes(&c), &none);
            }
            Err(e) if e == "unknown" => v.error = Some(s.t("api-import-unknown")),
            Err(e) => v.error = Some(e),
        }
    }
    v.read_log();
    let ended = v.live.as_ref().map(|l| l.shared.status.lock().clone());
    match ended {
        Some(Status::Failed(why)) => {
            v.error = Some(s.i18n.t_args("api-mock-failed", &[("error", &why)]));
            v.live = None;
        }
        // The log stays in sight: its cells are the tab's own.
        Some(Status::Stopped) => v.live = None,
        _ => {}
    }
}

fn start(t: &mut ApiTool, s: &Services) {
    let v = &mut t.mock;
    if v.live.is_some() || v.routes.is_empty() {
        return;
    }
    let ip = if v.everyone {
        Ipv4Addr::UNSPECIFIED
    } else {
        Ipv4Addr::LOCALHOST
    };
    let at = SocketAddr::from((ip, t.state.mock_port()));
    let shared = Arc::new(Shared::default());
    *shared.routes.write() = v.routes.clone();
    let title = s
        .i18n
        .t_args("api-mock-job", &[("address", &at.to_string())]);
    let (served, waker) = (shared.clone(), s.runtime.waker());
    let handle = s.jobs.spawn(title, "api", move |job| {
        job.set_progress(Progress::Serving);
        mock::run(at, served, job.cancel_token(), waker)
    });
    v.error = None;
    v.log_cells.clear();
    v.log_status.clear();
    v.log_seen = None;
    v.log_table = TableState::default();
    v.live = Some(Live {
        shared,
        cancel: handle.cancel_token(),
        job: handle.id(),
    });
}

/// Start, or the question before it, or Stop.
pub(crate) fn toggle(t: &mut ApiTool, cx: &mut ToolContext) {
    let s = cx.services;
    if let Some(live) = &t.mock.live {
        s.jobs.cancel(live.job);
    } else if t.mock.routes.is_empty() {
        cx.toast(ToastLevel::Info, s.t("api-mock-no-routes"));
    } else if t.mock.everyone {
        t.mock.confirm_everyone = true;
    } else {
        start(t, s);
    }
}

fn file_name(p: &Path) -> String {
    let name = p.file_name().unwrap_or(p.as_os_str());
    name.to_string_lossy().into_owned()
}

/// The tab's title: the source's name.
pub(crate) fn title(t: &ApiTool, source: &MockSource) -> String {
    let name = match source {
        MockSource::None => None,
        MockSource::Collection(id) => {
            let found = t.collections.iter().find(|c| &c.id == id);
            found.map(|c| c.name.clone())
        }
        MockSource::File(p) => Some(file_name(p)),
    };
    name.map_or("Mock Server".to_string(), |n| format!("Mock - {n}"))
}

pub(crate) fn show(
    t: &mut ApiTool,
    source: &MockSource,
    ui: &mut egui::Ui,
    cx: &mut ToolContext,
    theme: &Theme,
) {
    poll(t, source, cx.services);
    form::pane(ui, |ui| body(t, source, ui, cx, theme));
    if t.mock.confirm_everyone {
        let s = cx.services;
        let port = t.state.mock_port().to_string();
        match hs_ui::dialog::confirm(
            ui.ctx(),
            theme,
            "api-mock-everyone",
            &s.t("api-mock-everyone-title"),
            &s.i18n.t_args("api-mock-everyone-body", &[("port", &port)]),
            &s.t("api-mock-start"),
            &s.t("cancel"),
            false,
        ) {
            hs_ui::dialog::DialogResult::Ok => {
                t.mock.confirm_everyone = false;
                start(t, s);
            }
            hs_ui::dialog::DialogResult::Cancel => t.mock.confirm_everyone = false,
            hs_ui::dialog::DialogResult::Open => {}
        }
    }
}

fn body(
    t: &mut ApiTool,
    source: &MockSource,
    ui: &mut egui::Ui,
    cx: &mut ToolContext,
    theme: &Theme,
) {
    let s = cx.services;
    form::page_title_marked(
        ui,
        theme,
        form::Mark::glyph(ICON, Some(crate::ACTIVITY_COLOUR)).sized(26.0),
        &s.t("api-mock"),
        Some(&s.t("api-mock-hint")),
    );
    let running = t.mock.live.is_some();
    source_row(t, source, running, ui, s, theme);
    ui.add_space(form::ROW_GAP);
    form::centred_row_wrapped(ui, |ui| {
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
        hs_ui::toolbar::label(ui, s.t("api-mock-port"));
        let mut port = t.state.mock_port();
        let field = hs_ui::scroll::Wheel(egui::DragValue::new(&mut port).range(1..=u16::MAX));
        if ui.add_enabled(!running, field).changed() {
            t.state.mock_port = Some(port);
        }
        ui.add_space(form::OPTION_GAP);
        ui.add_enabled(
            !running,
            egui::Checkbox::new(&mut t.mock.everyone, s.t("api-mock-everyone")),
        )
        .tip(s.t("api-mock-everyone-tip"));
    });
    ui.add_space(form::ROW_GAP);
    let address = t.mock.address();
    let mut press = false;
    form::centred_row_wrapped(ui, |ui| {
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
        if running {
            press = form::button(ui, theme, ph::STOP, &s.t("api-mock-stop")).clicked();
        } else {
            let label = format!("{} {}", ph::PLAY, s.t("api-mock-start"));
            press = ui
                .add_enabled(!t.mock.routes.is_empty(), |ui: &mut egui::Ui| {
                    form::primary_button(ui, theme, &label)
                })
                .clicked();
        }
        ui.add_space(form::BUTTON_GAP);
        // 0.0.0.0 is no address to call; this computer's own is.
        let url = address.map(|a| format!("http://127.0.0.1:{}", a.port()));
        let copy = ui.add_enabled(url.is_some(), |ui: &mut egui::Ui| {
            form::button(ui, theme, ph::COPY, &s.t("api-mock-copy"))
        });
        if let Some(url) = &url {
            if copy.clicked() {
                ui.ctx().copy_text(url.clone());
            }
            ui.add_space(form::BUTTON_GAP);
            let text = if address.is_some_and(|a| a.ip().is_unspecified()) {
                s.i18n.t_args("api-mock-running-everyone", &[("url", url)])
            } else {
                s.i18n.t_args("api-mock-running", &[("url", url)])
            };
            ui.colored_label(theme.success, text);
        } else if !running {
            ui.add_space(form::BUTTON_GAP);
            ui.colored_label(theme.text_muted, s.t("api-mock-stopped"));
        }
    });
    if press {
        toggle(t, cx);
    }
    if let Some(e) = &t.mock.error {
        ui.add_space(form::ROW_GAP);
        ui.add(egui::Label::new(egui::RichText::new(e).color(theme.error)).wrap());
    }
    ui.add_space(form::PANE_GAP);
    ui.separator();
    ui.add_space(form::PANE_GAP);

    let v = &mut t.mock;
    form::centred_row_wrapped(ui, |ui| {
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
        let tab = |icon: &str, label: &str, count: usize| match count {
            0 => format!("{icon} {label}"),
            n => format!("{icon} {label} ({n})"),
        };
        let routes = tab(ph::TREE_STRUCTURE, &s.t("api-mock-routes"), v.routes.len());
        if form::selectable_button(ui, !v.show_log, routes).clicked() {
            v.show_log = false;
        }
        let log = tab(ph::LIST_BULLETS, &s.t("api-mock-log"), v.log_cells.len());
        if form::selectable_button(ui, v.show_log, log).clicked() {
            v.show_log = true;
        }
        if v.show_log {
            ui.add_space(form::BUTTON_GAP);
            if ui
                .add_enabled(!v.log_cells.is_empty(), |ui: &mut egui::Ui| {
                    form::button(ui, theme, ph::BROOM, &s.t("api-mock-clear"))
                })
                .clicked()
            {
                if let Some(live) = &v.live {
                    live.shared.log.lock().clear();
                }
                v.log_cells.clear();
                v.log_status.clear();
                v.log_table.selected = None;
            }
        }
    });
    ui.add_space(form::PANE_GAP);
    if v.show_log {
        log_table(v, ui, s, theme);
    } else {
        route_table(v, source, ui, s, theme);
    }
}

fn source_row(
    t: &mut ApiTool,
    source: &MockSource,
    running: bool,
    ui: &mut egui::Ui,
    s: &Services,
    theme: &Theme,
) {
    let mut picked: Option<MockSource> = None;
    form::centred_row_wrapped(ui, |ui| {
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
        hs_ui::toolbar::label(ui, s.t("api-mock-source"));
        let material = s.settings.read().appearance.material_icons("api");
        let mark = |of_file: bool| {
            let name = if of_file { "yaml" } else { "folder-api" };
            match hs_ui::fileicons::by_name(name).filter(|_| material) {
                Some(src) => form::Mark::image(egui::Image::new(src)),
                None if of_file => form::Mark::glyph(ph::FILE_CODE, Some(crate::ACTIVITY_COLOUR)),
                None => form::Mark::glyph(ph::FOLDER, Some(crate::ACTIVITY_COLOUR)),
            }
        };
        let shown = match source {
            MockSource::None => s.t("api-mock-pick"),
            MockSource::File(p) => file_name(p),
            MockSource::Collection(id) => {
                let found = t.collections.iter().find(|c| &c.id == id);
                found.map_or_else(|| s.t("api-manage-missing"), |c| c.name.clone())
            }
        };
        ui.add_enabled(!running, |ui: &mut egui::Ui| {
            let combo = form::growing_combo(ui, egui::Id::new("api-mock-source")).width(280.0);
            let of_file = matches!(source, MockSource::File(_));
            form::mark_combo(ui, combo, mark(of_file), shown, |ui| {
                for c in &t.collections {
                    let own = MockSource::Collection(c.id.clone());
                    if form::mark_selectable(ui, *source == own, mark(false), &c.name).clicked() {
                        picked = Some(own);
                    }
                }
            })
            .response
        });
        ui.add_space(form::BUTTON_GAP);
        if ui
            .add_enabled(!running, |ui: &mut egui::Ui| {
                form::button(ui, theme, ph::FOLDER_OPEN, &s.t("api-mock-file"))
            })
            .clicked()
        {
            t.file_ask.ask(ApiAsk::MockFile, || {
                hs_core::file_dialog::Dialog::new()
                    .add_filter("OpenAPI", &["yaml", "yml", "json"])
                    .pick_file()
            });
        }
        if matches!(source, MockSource::File(_)) {
            ui.add_space(form::BUTTON_GAP);
            if form::button(ui, theme, ph::ARROWS_CLOCKWISE, &s.t("api-mock-reload")).clicked() {
                t.mock.fresh.set(false);
            }
        }
        if t.mock.reading.is_some() {
            ui.spinner();
        }
    });
    if let Some(to) = picked.filter(|p| p != source) {
        t.mock.clear();
        t.state.mode = TabMode::Mock(to);
    }
}

fn log_row(l: &mock::Logged) -> Vec<String> {
    vec![
        l.at.format("%H:%M:%S%.3f").to_string(),
        l.method.clone(),
        l.target.clone(),
        l.status.to_string(),
        l.by.clone(),
        format!("{:.1} ms", l.micros as f64 / 1000.0),
    ]
}

fn route_table(
    v: &mut MockView,
    source: &MockSource,
    ui: &mut egui::Ui,
    s: &Services,
    theme: &Theme,
) {
    let columns = [
        ColumnSpec::new(s.t("api-mock-col-method"), 90.0),
        ColumnSpec::new(s.t("api-mock-col-path"), 340.0),
        ColumnSpec::new(s.t("api-mock-col-request"), 220.0),
        ColumnSpec::new(s.t("api-mock-col-answer"), 220.0),
        ColumnSpec::new(s.t("api-mock-col-examples"), 100.0).numeric(),
    ];
    let empty = match source {
        MockSource::None => s.t("api-mock-empty-source"),
        _ => s.t("api-mock-no-routes"),
    };
    let routes = &v.routes;
    DataTable {
        theme,
        columns: &columns,
        rows: &v.route_cells,
        row_height: hs_ui::table::row_height(),
        show_filter: false,
        copy_row_label: &s.t("table-copy-row"),
        built_in_menu: true,
        row_icons: None,
        empty_hint: Some(&empty),
    }
    .show_coloured(ui, &mut v.route_table, &|row, col| {
        let r = routes.get(row)?;
        match col {
            0 => crate::ui::method_rgb(&r.method),
            3 => Some(match r.first_example() {
                Some(e) => crate::ui::status_colour(theme, e.status),
                None => theme.error,
            }),
            _ => None,
        }
    });
}

fn log_table(v: &mut MockView, ui: &mut egui::Ui, s: &Services, theme: &Theme) {
    let columns = [
        ColumnSpec::new(s.t("api-mock-col-time"), 120.0),
        ColumnSpec::new(s.t("api-mock-col-method"), 90.0),
        ColumnSpec::new(s.t("api-mock-col-path"), 380.0),
        ColumnSpec::new(s.t("api-mock-col-status"), 80.0),
        ColumnSpec::new(s.t("api-mock-col-by"), 240.0),
        ColumnSpec::new(s.t("api-mock-col-took"), 90.0).numeric(),
    ];
    let empty = s.t("api-mock-log-empty");
    let (rows, status) = (&v.log_cells, &v.log_status);
    DataTable {
        theme,
        columns: &columns,
        rows,
        row_height: hs_ui::table::row_height(),
        show_filter: false,
        copy_row_label: &s.t("table-copy-row"),
        built_in_menu: true,
        row_icons: None,
        empty_hint: Some(&empty),
    }
    .show_coloured(ui, &mut v.log_table, &|row, col| match col {
        1 => crate::ui::method_rgb(rows.get(row)?.get(1)?),
        3 => Some(crate::ui::status_colour(theme, *status.get(row)?)),
        _ => None,
    });
}
