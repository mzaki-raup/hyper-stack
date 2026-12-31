//! Home's Incident Timeline page (docs/04, FEAT-0235): a window of time
//! and what happened in it, on one line of time.
//!
//! What is on this machine is read as soon as the page is seen. Servers are
//! only read when the user asks, each read being a sign-in. The tools
//! answer through what they registered on [`Services::timeline`].

use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Local, NaiveDateTime, TimeZone, Utc};
use hs_core::Services;
use hs_core::jobs::{JobHandle, Progress};
use hs_core::timeline::{self, Goto, Mark, Weight, Window};
use hs_ui::form::{self, Mark as Icon};
use hs_ui::icons::ph;
use hs_ui::table::{ColumnSpec, DataTable, TableState};
use hs_ui::theme::Theme;
use hs_ui::tip::TipExt;
use parking_lot::Mutex;

/// Places read at once, and how long each has to answer.
const AT_ONCE: usize = 4;
const LIMIT: Duration = Duration::from_secs(30);
/// The most lines drawn: the table sorts them on every frame.
const SHOWN: usize = 5_000;
/// How many slices the strip is cut into, and how tall a source's lane is.
const SLICES: usize = 180;
const LANE: f32 = 18.0;
/// Room left of the strip for the sources' names.
const NAMES: f32 = 110.0;
/// The height of the chosen event's text, under the table.
const DETAIL: f32 = 84.0;

const SPANS: [(&str, i64); 6] = [
    ("timeline-15m", 15),
    ("timeline-1h", 60),
    ("timeline-3h", 180),
    ("timeline-12h", 720),
    ("timeline-1d", 1_440),
    ("timeline-7d", 10_080),
];

pub enum Asked {
    Back,
    Go(Goto),
}

/// An event, or a place that did not answer.
struct Line {
    /// Which source, by its place in the registry.
    source: usize,
    what: Result<Mark, (String, String)>,
}

#[derive(Default)]
struct Store {
    lines: Vec<Arc<Line>>,
    /// Places with more than was kept.
    cut: Vec<String>,
    /// Goes up with every answer, so the page knows to look again.
    version: u64,
}

/// What a slice of the strip holds, for one source.
#[derive(Clone, Copy, Default)]
struct Slice {
    n: u32,
    worst: Weight,
}

/// What the view was worked out from: the answers so far, the source, only
/// trouble or all, the slice, and the filter in lower case.
type Of = (u64, Option<usize>, bool, Option<usize>, String);

/// What is drawn, worked out when something it depends on changes.
#[derive(Default)]
struct View {
    of: Option<Of>,
    lines: Vec<Arc<Line>>,
    rows: Vec<Vec<String>>,
    /// Events by source, and how many lines match the filter.
    counts: Vec<usize>,
    strip: Vec<[Slice; SLICES]>,
    found: usize,
}

pub struct Page {
    span: usize,
    /// The middle of the window; `None` for one that ends now.
    around: Option<DateTime<Utc>>,
    /// The middle as it is typed, in local time.
    date: String,
    time: String,
    /// The window that was read.
    window: Option<Window>,
    source: Option<usize>,
    trouble: bool,
    slice: Option<usize>,
    filter: String,
    table: TableState,
    store: Arc<Mutex<Store>>,
    job: Option<JobHandle>,
    /// Whether the servers were asked for this window.
    asked: bool,
    view: View,
}

impl Default for Page {
    fn default() -> Self {
        Self {
            span: 1,
            around: None,
            date: String::new(),
            time: String::new(),
            window: None,
            source: None,
            trouble: false,
            slice: None,
            filter: String::new(),
            table: TableState::default(),
            store: Arc::default(),
            job: None,
            asked: false,
            view: View::default(),
        }
    }
}

impl Drop for Page {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Page {
    /// Show the window around a moment.
    pub fn around(&mut self, at: DateTime<Utc>) {
        let local = at.with_timezone(&Local);
        self.date = local.format("%Y-%m-%d").to_string();
        self.time = local.format("%H:%M:%S").to_string();
        self.around = Some(at);
        self.window = None;
    }

    fn now(&self) -> Window {
        let span = chrono::Duration::minutes(SPANS[self.span].1);
        match self.around {
            Some(at) => Window {
                from: at - span / 2,
                to: at + span / 2,
            },
            None => {
                let to = Utc::now();
                Window {
                    from: to - span,
                    to,
                }
            }
        }
    }

    fn stop(&mut self) {
        if let Some(job) = self.job.take() {
            job.cancel_token().cancel();
        }
    }

    /// How far the read is; the job is let go of when it has ended.
    fn reading(&mut self, s: &Services) -> Option<Progress> {
        let id = self.job.as_ref()?.id();
        let mut jobs = s.jobs.snapshot().into_iter();
        let now = jobs.find(|j| j.id == id && j.finished.is_none());
        if now.is_none() {
            self.job = None;
        }
        now.map(|j| j.progress)
    }

    /// Ask the places on this machine, and the servers too when told to.
    fn read(&mut self, s: &Services, servers: bool) {
        self.stop();
        let w = self.now();
        self.window = Some(w);
        self.asked = servers;
        self.slice = None;
        // A store of its own: what an earlier read still brings goes nowhere.
        self.store = Arc::default();
        self.view = View::default();
        let mut places = Vec::new();
        for (i, source) in s.timeline.all().iter().enumerate() {
            let mut of = source.places(s, w);
            of.retain(|p| servers || !p.signs_in);
            places.extend(of.into_iter().map(|p| (i, p)));
        }
        let store = self.store.clone();
        let waker = s.runtime.waker();
        let redactor = s.audit.redactor().clone();
        let late = s
            .i18n
            .t_args("timeline-late", &[("n", &LIMIT.as_secs().to_string())]);
        self.job = Some(
            s.jobs
                .spawn(s.t("timeline-job"), "home", move |job| async move {
                    let turn = Arc::new(tokio::sync::Semaphore::new(AT_ONCE));
                    let total = places.len();
                    let mut work = tokio::task::JoinSet::new();
                    for (source, p) in places {
                        let (turn, redactor, late) = (turn.clone(), redactor.clone(), late.clone());
                        work.spawn(async move {
                            let answer = async {
                                let read = p.read?;
                                let _turn = turn.acquire().await.map_err(|e| e.to_string())?;
                                let found = tokio::time::timeout(LIMIT, read)
                                    .await
                                    .map_err(|_| late)??;
                                Ok::<_, String>(timeline::fit(found, w, &redactor))
                            };
                            let answer = answer.await.map_err(|e| redactor.apply(&e));
                            (source, p.name, answer)
                        });
                    }
                    let mut done = 0;
                    let stop = job.cancel_token();
                    loop {
                        // Leaving here drops `work`, which ends what is
                        // still being read.
                        let next = tokio::select! {
                            _ = stop.cancelled() => return Err("stopped".into()),
                            next = work.join_next() => next,
                        };
                        let Some(next) = next else {
                            return Ok(());
                        };
                        let (source, name, answer) = next.map_err(|e| e.to_string())?;
                        done += 1;
                        job.set_progress(Progress::Fraction(done as f32 / total as f32));
                        let mut f = store.lock();
                        f.version += 1;
                        match answer {
                            Ok(found) => {
                                if !found.whole {
                                    f.cut.push(name);
                                }
                                f.lines.extend(found.marks.into_iter().map(|m| {
                                    Arc::new(Line {
                                        source,
                                        what: Ok(m),
                                    })
                                }));
                                // The failed places stay first.
                                f.lines.sort_by_key(|l| l.what.as_ref().ok().map(|m| m.at));
                            }
                            Err(why) => f.lines.insert(
                                0,
                                Arc::new(Line {
                                    source,
                                    what: Err((name, why)),
                                }),
                            ),
                        }
                        drop(f);
                        waker.request_repaint();
                    }
                }),
        );
    }

    /// Fill in the view when what it is made of has changed.
    fn look(&mut self, s: &Services, names: &[String]) {
        let Some(w) = self.window else {
            return;
        };
        let store = self.store.lock();
        let of = (
            store.version,
            self.source,
            self.trouble,
            self.slice,
            self.filter.to_lowercase(),
        );
        if self.view.of.as_ref() == Some(&of) {
            return;
        }
        let mut v = View {
            counts: vec![0; names.len()],
            strip: vec![[Slice::default(); SLICES]; names.len()],
            ..View::default()
        };
        // A window within a day says the time alone.
        let format = if w.to - w.from > chrono::Duration::hours(12) {
            "%m-%d %H:%M:%S"
        } else {
            "%H:%M:%S"
        };
        for l in &store.lines {
            let mut at = None;
            let row = match &l.what {
                Ok(m) => {
                    let i = slice_of(m.at, w);
                    let slot = &mut v.strip[l.source][i];
                    slot.n += 1;
                    slot.worst = slot.worst.max(m.weight);
                    v.counts[l.source] += 1;
                    if self.trouble && m.weight == Weight::Info {
                        continue;
                    }
                    at = Some(i);
                    vec![
                        m.at.with_timezone(&Local).format(format).to_string(),
                        names[l.source].clone(),
                        m.title.clone(),
                        m.detail.clone(),
                    ]
                }
                Err((name, why)) => vec![
                    "—".into(),
                    names[l.source].clone(),
                    s.i18n.t_args("timeline-failed", &[("name", name)]),
                    why.clone(),
                ],
            };
            if self.source.is_some_and(|x| x != l.source)
                || self.slice.is_some_and(|x| at.is_some_and(|i| i != x))
                || !(of.4.is_empty() || row.iter().any(|c| c.to_lowercase().contains(&of.4)))
            {
                continue;
            }
            v.found += 1;
            if v.found <= SHOWN {
                v.lines.push(l.clone());
                v.rows.push(row);
            }
        }
        v.of = Some(of);
        drop(store);
        self.view = v;
        self.table.selected = None;
    }
}

/// Where in the window a time is, as one of the strip's slices.
fn slice_of(at: DateTime<Utc>, w: Window) -> usize {
    let whole = (w.to - w.from).num_milliseconds().max(1);
    let part = (at - w.from).num_milliseconds().clamp(0, whole);
    ((part * SLICES as i64 / whole) as usize).min(SLICES - 1)
}

/// The moment typed, `None` while it is not one.
fn typed(date: &str, time: &str) -> Option<DateTime<Utc>> {
    let time = time.trim();
    let time = if time.matches(':').count() == 1 {
        format!("{time}:00")
    } else {
        time.to_string()
    };
    let at = NaiveDateTime::parse_from_str(&format!("{} {time}", date.trim()), "%Y-%m-%d %H:%M:%S")
        .ok()?;
    // An hour the clocks skipped is no time; one they repeat is the first.
    Some(Local.from_local_datetime(&at).earliest()?.to_utc())
}

fn colour(weight: Weight, source: usize, theme: &Theme) -> egui::Color32 {
    match weight {
        Weight::Info => hs_ui::palette8::by_index(source),
        Weight::Warning => theme.warning,
        Weight::Error => theme.error,
    }
}

/// Draw the page. It stays where it was left when Home shows its own.
pub fn show(ui: &mut egui::Ui, theme: &Theme, s: &Services, page: &mut Page) -> Option<Asked> {
    let mut asked = None;
    form::pane(ui, |ui| {
        form::page_title_marked(
            ui,
            theme,
            Icon::glyph(ph::CLOCK_COUNTER_CLOCKWISE, Some(theme.accent)),
            &s.t("timeline-title"),
            Some(&s.t("timeline-sub")),
        );
        let names: Vec<String> = s
            .timeline
            .all()
            .iter()
            .map(|x| s.t(x.label_key()))
            .collect();
        if page.window.is_none() {
            page.read(s, false);
        }
        let running = page.reading(s);
        controls(ui, theme, s, page, running.is_some(), &mut asked);
        page.look(s, &names);

        ui.add_space(form::PANE_GAP);
        form::centred_row_wrapped(ui, |ui| {
            let total: usize = page.view.counts.iter().sum();
            let all = format!("{} · {total}", s.t("timeline-all"));
            if form::selectable_button(ui, page.source.is_none(), &all).clicked() {
                page.source = None;
            }
            for (i, name) in names.iter().enumerate() {
                let text = format!("{name} · {}", page.view.counts.get(i).unwrap_or(&0));
                if form::selectable_button(ui, page.source == Some(i), &text).clicked() {
                    page.source = Some(i);
                }
            }
            ui.add_space(form::BUTTON_GAP);
            ui.checkbox(&mut page.trouble, s.t("timeline-trouble"));
            ui.add_space(form::BUTTON_GAP);
            ui.add(
                form::line_edit(&mut page.filter)
                    .desired_width(200.0)
                    .hint_text(s.t("timeline-filter")),
            );
        });
        ui.add_space(form::PANE_GAP);
        strip(ui, theme, s, page, &names);
        ui.add_space(form::PANE_GAP);
        list(ui, theme, s, page, running.is_some(), &mut asked);
        ui.add_space(form::PANE_GAP);
        ui.colored_label(theme.text_muted, status(page, s, running));
    });
    asked
}

fn controls(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    page: &mut Page,
    busy: bool,
    asked: &mut Option<Asked>,
) {
    let mut again = false;
    form::centred_row_wrapped(ui, |ui| {
        if form::button(ui, theme, ph::ARROW_LEFT, &s.t("timeline-back")).clicked() {
            *asked = Some(Asked::Back);
        }
        ui.add_space(form::BUTTON_GAP);
        hs_ui::toolbar::label(ui, s.t("timeline-window"));
        egui::ComboBox::from_id_salt("timeline-span")
            .width(130.0)
            .selected_text(s.t(SPANS[page.span].0))
            .show_ui(ui, |ui| {
                for (i, (key, _)) in SPANS.iter().enumerate() {
                    again |= form::selectable_value(ui, &mut page.span, i, s.t(key)).changed();
                }
            });
        let now = form::selectable_button(ui, page.around.is_none(), s.t("timeline-until-now"));
        if now.clicked() && page.around.take().is_some() {
            again = true;
        }
        let around = form::selectable_button(ui, page.around.is_some(), s.t("timeline-around"));
        if around.clicked() && page.around.is_none() {
            page.around(Utc::now());
        }
        ui.add_space(form::BUTTON_GAP);
        if busy {
            if form::button(ui, theme, ph::STOP, &s.t("timeline-stop")).clicked() {
                page.stop();
            }
        } else {
            if form::button(ui, theme, ph::ARROWS_CLOCKWISE, &s.t("timeline-refresh")).clicked() {
                page.read(s, page.asked);
            }
            if form::button(ui, theme, ph::HARD_DRIVES, &s.t("timeline-read"))
                .tip(s.t("timeline-read-tip"))
                .clicked()
            {
                page.read(s, true);
            }
        }
    });
    if page.around.is_some() {
        ui.add_space(form::ROW_GAP);
        let months: Vec<_> = (1..=12).map(|m| s.t(&format!("date-month-{m}"))).collect();
        let weekdays: Vec<_> = (1..=7).map(|d| s.t(&format!("date-day-{d}"))).collect();
        let labels = hs_ui::datefield::DateLabels {
            open: &s.t("date-open"),
            today: &s.t("date-today"),
            clear: &s.t("date-clear"),
            months: &months,
            weekdays: &weekdays,
        };
        form::centred_row(ui, |ui| {
            hs_ui::toolbar::label(ui, s.t("timeline-at"));
            let height = form::field_height(ui);
            let mut changed = false;
            ui.allocate_ui_with_layout(
                egui::vec2(form::FIELD_MIN_WIDTH, height),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    changed |= hs_ui::datefield::date_field(
                        ui,
                        theme,
                        "timeline-date",
                        &mut page.date,
                        &labels,
                    )
                    .changed();
                },
            );
            changed |= ui
                .add(
                    form::line_edit(&mut page.time)
                        .desired_width(90.0)
                        .hint_text("HH:MM"),
                )
                .changed();
            match typed(&page.date, &page.time) {
                Some(at) if changed => {
                    page.around = Some(at);
                    again = true;
                }
                Some(_) => {}
                None => {
                    ui.colored_label(theme.text_muted, s.t("timeline-not-a-time"));
                }
            }
        });
    }
    // Another window is another question; the servers wait to be asked.
    if again {
        page.read(s, false);
    }
}

/// One lane for each source, its events in their places.
fn strip(ui: &mut egui::Ui, theme: &Theme, s: &Services, page: &mut Page, names: &[String]) {
    let Some(w) = page.window else {
        return;
    };
    let foot = ui.text_style_height(&egui::TextStyle::Small) + 4.0;
    let lanes = LANE * names.len() as f32;
    let size = egui::vec2(ui.available_width(), lanes + foot);
    let (rect, r) = ui.allocate_exact_size(size, egui::Sense::click());
    r.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Other, true, s.t("timeline-strip"))
    });
    let p = ui.painter_at(rect);
    let left = rect.left() + NAMES;
    let wide = (rect.right() - left).max(1.0) / SLICES as f32;
    let body = egui::Rect::from_min_max(
        egui::pos2(left, rect.top()),
        egui::pos2(rect.right(), rect.top() + lanes),
    );
    let small = egui::TextStyle::Small.resolve(ui.style());
    p.rect_filled(body, 3.0, theme.surface);
    if let Some(i) = page.slice {
        let x = left + i as f32 * wide;
        let on = egui::Rect::from_min_size(egui::pos2(x, body.top()), egui::vec2(wide, lanes));
        p.rect_filled(
            on.expand2(egui::vec2(1.0, 0.0)),
            0.0,
            theme.accent.gamma_multiply(0.35),
        );
    }
    for (lane, name) in names.iter().enumerate() {
        let mid = body.top() + (lane as f32 + 0.5) * LANE;
        let at = egui::pos2(rect.left(), mid);
        let tint = hs_ui::palette8::by_index(lane);
        p.text(at, egui::Align2::LEFT_CENTER, name, small.clone(), tint);
        p.hline(body.x_range(), mid, egui::Stroke::new(1.0, theme.border));
        let Some(slices) = page.view.strip.get(lane) else {
            continue;
        };
        for (i, x) in slices.iter().enumerate().filter(|(_, x)| x.n > 0) {
            let half = (3.0 + (x.n as f32).ln()).min(LANE / 2.0 - 1.0);
            let c = egui::pos2(left + (i as f32 + 0.5) * wide, mid);
            let tick = egui::Rect::from_center_size(c, egui::vec2(wide.max(3.0), 2.0 * half));
            p.rect_filled(tick, 1.0, colour(x.worst, lane, theme));
        }
    }
    let time = |at: DateTime<Utc>| {
        let at = at.with_timezone(&Local);
        at.format("%m-%d %H:%M").to_string()
    };
    for (x, align, at) in [
        (body.left(), egui::Align2::LEFT_BOTTOM, w.from),
        (
            body.center().x,
            egui::Align2::CENTER_BOTTOM,
            w.from + (w.to - w.from) / 2,
        ),
        (body.right(), egui::Align2::RIGHT_BOTTOM, w.to),
    ] {
        let at_foot = egui::pos2(x, rect.bottom());
        p.text(at_foot, align, time(at), small.clone(), theme.text_muted);
    }
    let over = |pos: egui::Pos2| {
        body.contains(pos)
            .then(|| (((pos.x - left) / wide) as usize).min(SLICES - 1))
    };
    if let Some(i) = r.hover_pos().and_then(over) {
        let step = (w.to - w.from) / SLICES as i32;
        let from = (w.from + step * i as i32).with_timezone(&Local);
        let mut text = from.format("%m-%d %H:%M:%S").to_string();
        for (name, slices) in names.iter().zip(&page.view.strip) {
            if slices[i].n > 0 {
                text.push_str(&format!("\n{name}: {}", slices[i].n));
            }
        }
        r.clone().on_hover_text_at_pointer(text);
    }
    if r.clicked()
        && let Some(i) = r.interact_pointer_pos().and_then(over)
    {
        page.slice = (page.slice != Some(i)).then_some(i);
    }
}

fn list(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    page: &mut Page,
    busy: bool,
    asked: &mut Option<Asked>,
) {
    let columns = [
        ColumnSpec::new(s.t("timeline-col-time"), 120.0),
        ColumnSpec::new(s.t("timeline-col-source"), 110.0),
        ColumnSpec::new(s.t("timeline-col-event"), 420.0),
        ColumnSpec::new(s.t("timeline-col-detail"), 400.0),
    ];
    let narrowed =
        page.source.is_some() || page.trouble || page.slice.is_some() || !page.filter.is_empty();
    let hint = s.t(if busy {
        "timeline-working"
    } else if narrowed {
        "timeline-no-match"
    } else if page.asked {
        "timeline-nothing"
    } else {
        "timeline-nothing-here"
    });
    let below = ui.text_style_height(&egui::TextStyle::Body)
        + 2.0 * form::PANE_GAP
        + if page.table.selected.is_some() {
            DETAIL + form::field_height(ui) + 4.0 * form::PANE_GAP
        } else {
            0.0
        };
    let height = (ui.available_height() - below).max(140.0);
    let view = &page.view;
    let open = |i: usize| {
        let mark = view.lines.get(i)?.what.as_ref().ok()?;
        Some(Asked::Go(mark.goto.clone()))
    };
    ui.allocate_ui(egui::vec2(ui.available_width(), height), |ui| {
        ui.set_min_height(height);
        let table = DataTable {
            theme,
            columns: &columns,
            rows: &view.rows,
            row_height: hs_ui::table::row_height(),
            show_filter: false,
            copy_row_label: &s.t("timeline-copy-row"),
            built_in_menu: false,
            row_icons: None,
            empty_hint: Some(&hint),
        };
        let tint = |row: usize, col: usize| {
            let l = view.lines.get(row)?;
            match (&l.what, col) {
                (_, 1) => Some(hs_ui::palette8::by_index(l.source)),
                (Ok(m), 2) if m.weight != Weight::Info => Some(colour(m.weight, l.source, theme)),
                (Err(_), 2) => Some(theme.error),
                _ => None,
            }
        };
        let mut menu = |ui: &mut egui::Ui, row: usize| {
            let to = open(row);
            let entry = form::menu_item(ui, ph::ARROW_SQUARE_OUT, &s.t("timeline-open"));
            if entry.clicked() && to.is_some() {
                *asked = to;
                ui.close();
            }
            if form::menu_item(ui, ph::COPY, &s.t("timeline-copy-row")).clicked() {
                if let Some(r) = view.rows.get(row) {
                    ui.ctx().copy_text(r.join("\t"));
                }
                ui.close();
            }
        };
        let r = table.show_with_menu(ui, &mut page.table, &tint, &mut menu);
        if let Some(to) = r.double_clicked.and_then(open) {
            *asked = Some(to);
        }
    });
    let Some(i) = page.table.selected.filter(|i| *i < view.rows.len()) else {
        return;
    };
    ui.add_space(form::PANE_GAP);
    form::scroll_well(ui, theme, "timeline-detail", Some(DETAIL), |ui| {
        for text in &view.rows[i][2..] {
            ui.add(egui::Label::new(text).wrap());
        }
    });
    ui.add_space(form::PANE_GAP);
    if let Some(to) = open(i)
        && form::button(ui, theme, ph::ARROW_SQUARE_OUT, &s.t("timeline-open")).clicked()
    {
        *asked = Some(to);
    }
}

/// The line under the table.
fn status(page: &Page, s: &Services, running: Option<Progress>) -> String {
    if let Some(p) = running {
        let n = p.percent().unwrap_or(0).to_string();
        return s.i18n.t_args("timeline-reading", &[("n", &n)]);
    }
    let found = page.view.found.to_string();
    let mut out = if page.view.found > page.view.rows.len() {
        let n = page.view.rows.len().to_string();
        s.i18n.t_args("timeline-cut", &[("n", &n), ("of", &found)])
    } else {
        s.i18n.t_args("timeline-lines", &[("n", &found)])
    };
    let cut = page.store.lock().cut.clone();
    if !cut.is_empty() {
        let mut names: Vec<_> = cut.iter().filter(|n| !n.is_empty()).cloned().collect();
        names.sort();
        let more = s
            .i18n
            .t_args("timeline-more", &[("names", &names.join(", "))]);
        out.push_str(&format!(" {more}"));
    }
    if !page.asked {
        out.push_str(&format!(" {}", s.t("timeline-not-asked")));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;
    use hs_core::connections::ConnectionProfile;
    use hs_core::environments::Environment;
    use hs_core::git_repos::RepoEntry;
    use hs_core::paths::DataDir;
    use hs_core::runtime::NoopWaker;
    use hs_core::secrets::KdfParams;

    #[test]
    fn a_time_is_read_as_it_is_typed() {
        let at = typed("2026-12-29", "14:05").unwrap();
        assert_eq!(typed(" 2026-12-29 ", "14:05:00"), Some(at));
        let local = at.with_timezone(&Local);
        assert_eq!(local.format("%F %H:%M").to_string(), "2026-12-29 14:05");
        for (d, t) in [("2026-12-29", ""), ("2026-13-01", "10:00"), ("", "10:00")] {
            assert!(typed(d, t).is_none());
        }
    }

    #[test]
    fn a_time_has_its_place_on_the_strip() {
        let from = DateTime::from_timestamp(1_000_000, 0).unwrap();
        let w = Window {
            from,
            to: from + chrono::Duration::seconds(SLICES as i64),
        };
        let at = |s: i64| slice_of(from + chrono::Duration::seconds(s), w);
        assert_eq!((at(0), at(7), at(SLICES as i64)), (0, 7, SLICES - 1));
    }

    /// What is on this machine is there at once; the servers wait to be
    /// asked, only those of the active environment are, and one that does
    /// not answer is named. No secret is shown.
    #[test]
    fn the_page_shows_what_happened_and_asks_servers_only_when_told() {
        const SECRET: &str = "zq7-made-up-secret";
        let tmp = tempfile::tempdir().unwrap();
        let paths = DataDir::resolve(Some(&tmp.path().join("data"))).unwrap();
        let boot = crate::bootstrap::services(paths, Arc::new(NoopWaker), KdfParams::FAST).unwrap();
        let s = &boot.services;
        s.audit.redactor().add(SECRET);
        for (id, protected) in [("dev", false), ("prod", true)] {
            let e = Environment {
                id: id.into(),
                name: id.into(),
                protected,
                ..Default::default()
            };
            s.environments.write().upsert(e).unwrap();
            // Port 1 on this machine: refused at once.
            let c = ConnectionProfile {
                name: format!("Builds {id}"),
                kind: "jenkins".into(),
                environment: Some(id.into()),
                fields: "automation = { url = 'http://127.0.0.1:1' }"
                    .parse()
                    .unwrap(),
                ..Default::default()
            };
            s.connections.write().upsert(c).unwrap();
        }
        s.environments.write().active = Some("dev".into());
        s.audit_scope("redis", "").done(
            "del",
            &format!("cart:{SECRET}"),
            "",
            &Ok::<(), String>(()),
        );
        let gone = RepoEntry::for_path(tmp.path().join("gone"));
        s.git_repos.write().upsert(gone).unwrap();

        let theme = Theme::dark();
        let mut went = None;
        let mut page = Page::default();
        let mut h = Harness::builder()
            .with_size(egui::vec2(1300.0, 800.0))
            .build_ui(|ui| {
                if let Some(Asked::Go(to)) = show(ui, &theme, s, &mut page) {
                    went = Some(to);
                }
            });
        let until = |h: &mut Harness<'_>, text: &str| {
            for _ in 0..500 {
                h.step();
                if h.query_all_by_label_contains(text).next().is_some() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            panic!("“{text}” never came");
        };
        until(&mut h, "del cart:");
        until(&mut h, "No answer from gone");
        assert!(h.query_all_by_label_contains("zq7").next().is_none());
        until(&mut h, "The servers were not asked.");
        assert!(h.query_all_by_label_contains("Builds dev").next().is_none());

        h.get_by_label_contains(&s.t("timeline-read")).click();
        until(&mut h, "No answer from Builds dev");
        assert!(
            h.query_all_by_label_contains("Builds prod")
                .next()
                .is_none()
        );

        until(&mut h, "del cart:");
        h.get_by_label_contains("del cart:").click_secondary();
        h.run_steps(4);
        h.get_by_label_contains(&s.t("timeline-open")).click();
        h.run_steps(4);
        drop(h);
        assert_eq!(went, Some(Goto::AuditLog));
    }
}
