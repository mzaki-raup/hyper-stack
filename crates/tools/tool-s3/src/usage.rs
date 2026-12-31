//! The storage map (docs/tools/s3.md, FEAT-0244): which folders use the
//! space. A Job walks what is under a prefix once, sizes are added up per
//! folder, and the result is a map of areas over a table.

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::sync::Arc;

use hs_core::Services;
use hs_core::jobs::JobHandle;
use hs_core::objstore::store::ObjectStore;
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::table::{ColumnSpec, DataTable, TableState};
use hs_ui::theme::Theme;
use hs_ui::tip::TipExt;
use parking_lot::Mutex;

use crate::human_size;

/// Where a walk stops, and says so.
pub const MOST_OBJECTS: u64 = 500_000;
/// Folders kept apart; past this, or this deep, one counts in its parent.
const MOST_FOLDERS: usize = 100_000;
const DEEPEST: usize = 64;
/// Areas drawn; the smaller ones share the last.
const AREAS: usize = 40;

/// A folder with everything under it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Folder {
    pub size: u64,
    pub count: u64,
    /// What lies in the folder itself.
    pub own_size: u64,
    pub own_count: u64,
    pub folders: BTreeMap<String, Folder>,
}

#[derive(Debug, Default)]
pub struct Usage {
    pub root: Folder,
    kept: usize,
    /// The walk stopped at its cap, so every figure is a least.
    pub capped: bool,
    /// Some folders are counted in the one above them.
    pub folded: bool,
}

impl Usage {
    /// Count an object, `rel` being its key under the root.
    fn add(&mut self, rel: &str, size: u64) {
        let dirs = rel.rsplit_once('/').map_or("", |(d, _)| d);
        let mut at = &mut self.root;
        at.size += size;
        at.count += 1;
        for (depth, name) in dirs.split('/').filter(|_| !dirs.is_empty()).enumerate() {
            if !at.folders.contains_key(name) {
                if self.kept >= MOST_FOLDERS || depth >= DEEPEST {
                    self.folded = true;
                    break;
                }
                self.kept += 1;
            }
            at = at.folders.entry(name.to_string()).or_default();
            at.size += size;
            at.count += 1;
        }
        at.own_size += size;
        at.own_count += 1;
    }
}

/// Walk everything under `prefix`. A store whose folders are real is walked
/// folder by folder: its flat listing asks for each file on its own.
pub async fn walk(
    store: &dyn ObjectStore,
    bucket: &str,
    prefix: &str,
    most: u64,
    cancel: &tokio_util::sync::CancellationToken,
    seen: &(dyn Fn(u64) + Send + Sync),
) -> Result<Usage, String> {
    let by_folder = store.caps().needs_directories;
    let mut out = Usage::default();
    let mut todo = VecDeque::from([prefix.to_string()]);
    let mut listed = HashSet::from([prefix.to_string()]);
    while let Some(at) = todo.pop_front() {
        let mut token: Option<String> = None;
        loop {
            let page = tokio::select! {
                _ = cancel.cancelled() => return Err("cancelled".into()),
                r = store.list(bucket, &at, by_folder, token.as_deref(), 1000) => {
                    r.map_err(|e| e.to_string())?
                }
            };
            for o in &page.objects {
                if out.root.count >= most {
                    out.capped = true;
                    return Ok(out);
                }
                if let Some(rel) = o.key.strip_prefix(prefix) {
                    out.add(rel, o.size);
                }
            }
            seen(out.root.count);
            for p in page.prefixes {
                // Only what is below, once: a server's answer is not trusted
                // to end.
                if p.len() > at.len() && p.starts_with(&at) && listed.insert(p.clone()) {
                    if listed.len() > MOST_FOLDERS {
                        out.capped = true;
                        return Ok(out);
                    }
                    todo.push_back(p);
                }
            }
            match page.next {
                Some(t) if Some(&t) != token.as_ref() => token = Some(t),
                _ => break,
            }
        }
    }
    Ok(out)
}

/// One line of the table and one area: a folder, or (`None`) the objects in
/// the open folder itself.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Entry {
    name: Option<String>,
    size: u64,
    count: u64,
}

/// What a folder holds, the largest first.
fn entries(f: &Folder) -> Vec<Entry> {
    let mut out: Vec<Entry> = f
        .folders
        .iter()
        .map(|(n, f)| Entry {
            name: Some(n.clone()),
            size: f.size,
            count: f.count,
        })
        .collect();
    if f.own_count > 0 {
        out.push(Entry {
            name: None,
            size: f.own_size,
            count: f.own_count,
        });
    }
    out.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.name.cmp(&b.name)));
    out
}

/// The areas of `sizes` (largest first, none zero) in `area`, each as near
/// to a square as it goes (Bruls, Huizing and van Wijk's squarified map).
fn areas(sizes: &[f64], area: egui::Rect) -> Vec<egui::Rect> {
    let total: f64 = sizes.iter().sum();
    let mut out = Vec::with_capacity(sizes.len());
    if total <= 0.0 || !area.is_positive() {
        return out;
    }
    let scale = f64::from(area.width()) * f64::from(area.height()) / total;
    // The worst side ratio of a strip `side` long holding these.
    let worst = |sum: f64, max: f64, min: f64, side: f64| {
        (side * side * max / (sum * sum)).max(sum * sum / (side * side * min))
    };
    let mut left = area;
    let mut i = 0;
    while i < sizes.len() {
        let side = f64::from(left.width().min(left.height())).max(1e-3);
        let max = sizes[i] * scale;
        let (mut sum, mut end) = (max, i + 1);
        while end < sizes.len() {
            let next = sizes[end] * scale;
            if worst(sum + next, max, next, side) > worst(sum, max, sizes[end - 1] * scale, side) {
                break;
            }
            sum += next;
            end += 1;
        }
        let deep = (sum / side) as f32;
        let across = left.width() >= left.height();
        let mut at = 0.0f32;
        for s in &sizes[i..end] {
            let long = (s * scale / sum * side) as f32;
            out.push(if across {
                egui::Rect::from_min_size(left.min + egui::vec2(0.0, at), egui::vec2(deep, long))
            } else {
                egui::Rect::from_min_size(left.min + egui::vec2(at, 0.0), egui::vec2(long, deep))
            });
            at += long;
        }
        if across {
            left.min.x += deep;
        } else {
            left.min.y += deep;
        }
        i = end;
    }
    out
}

enum Scan {
    Running(u64),
    Ready(Usage),
    Failed(String),
}

/// What the open folder shows, made again when another is opened.
struct Shown {
    at: Vec<String>,
    material: bool,
    entries: Vec<Entry>,
    cells: Vec<Vec<String>>,
    icons: Vec<egui::ImageSource<'static>>,
    size: u64,
    count: u64,
}

/// What the map asks of the tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ask {
    Close,
    ScanAgain,
    /// Show this prefix in the browser.
    Open(String),
}

pub struct Map {
    pub bucket: String,
    pub prefix: String,
    scan: Arc<Mutex<Scan>>,
    job: JobHandle,
    /// The folder open in the map, under `prefix`.
    at: Vec<String>,
    shown: Option<Shown>,
    table: TableState,
}

/// A walk nobody will see is stopped.
impl Drop for Map {
    fn drop(&mut self) {
        self.job.cancel_token().cancel();
    }
}

impl Map {
    pub fn start(s: &Services, store: Arc<dyn ObjectStore>, bucket: String, prefix: String) -> Map {
        let scan = Arc::new(Mutex::new(Scan::Running(0)));
        let title = s
            .i18n
            .t_args("s3-map-job", &[("place", &format!("{bucket}/{prefix}"))]);
        let waker = s.runtime.waker();
        let cancelled = s.t("s3-map-cancelled");
        let (to, b, p) = (scan.clone(), bucket.clone(), prefix.clone());
        let job = s.jobs.spawn(title, "s3", move |h| async move {
            let cancel = h.cancel_token();
            let seen = |n: u64| {
                h.set_message(n.to_string());
                if let Scan::Running(at) = &mut *to.lock() {
                    *at = n;
                }
                waker.request_repaint();
            };
            let r = walk(store.as_ref(), &b, &p, MOST_OBJECTS, &cancel, &seen).await;
            let (state, end) = match r {
                Ok(u) => (Scan::Ready(u), Ok(())),
                Err(_) if cancel.is_cancelled() => {
                    (Scan::Failed(cancelled.clone()), Err(cancelled))
                }
                Err(e) => (Scan::Failed(e.clone()), Err(e)),
            };
            *to.lock() = state;
            waker.request_repaint();
            end
        });
        Map {
            bucket,
            prefix,
            scan,
            job,
            at: Vec::new(),
            shown: None,
            table: TableState::default(),
        }
    }

    /// The prefix of the folder open in the map.
    fn place(&self) -> String {
        let mut p = self.prefix.clone();
        for name in &self.at {
            p.push_str(name);
            p.push('/');
        }
        p
    }

    pub fn show(&mut self, ui: &mut egui::Ui, s: &Services, theme: &Theme) -> Option<Ask> {
        let mut ask = None;
        let material = s.settings.read().appearance.material_icons("s3");
        self.head(ui, s, theme, &mut ask);
        ui.add_space(form::PANE_GAP);
        let scan = self.scan.clone();
        let scan = scan.lock();
        let usage = match &*scan {
            Scan::Running(n) => {
                form::centred_row(ui, |ui| {
                    ui.spinner();
                    ui.label(
                        s.i18n
                            .t_args("s3-map-counting", &[("count", &n.to_string())]),
                    );
                    if form::button(ui, theme, ph::STOP_CIRCLE, &s.t("cancel")).clicked() {
                        self.job.cancel_token().cancel();
                    }
                });
                return ask;
            }
            Scan::Failed(e) => {
                ui.colored_label(theme.error, format!("{} {e}", ph::WARNING));
                return ask;
            }
            Scan::Ready(u) => u,
        };
        if usage.root.count == 0 {
            form::note(ui, theme, ph::INFO, &s.t("s3-empty-prefix"));
            return ask;
        }
        if !self
            .shown
            .as_ref()
            .is_some_and(|x| x.at == self.at && x.material == material)
        {
            self.shown = Some(shown(usage, &self.at, material, s));
            self.table.selected = None;
        }
        let Some(shown) = &self.shown else {
            return ask;
        };
        let sum = s.i18n.t_args(
            "s3-map-sum",
            &[
                ("size", &human_size(shown.size)),
                ("count", &shown.count.to_string()),
            ],
        );
        ui.label(egui::RichText::new(sum).color(theme.text_muted));
        if usage.capped {
            let text = s
                .i18n
                .t_args("s3-map-capped", &[("count", &usage.root.count.to_string())]);
            ui.colored_label(theme.warning, format!("{} {text}", ph::WARNING));
        }
        if usage.folded {
            form::hint(ui, theme, &s.t("s3-map-folded"));
        }
        ui.add_space(form::PANE_GAP);
        let mut into = None;
        let high = (ui.available_height() * 0.5).clamp(120.0, 420.0);
        draw(ui, s, theme, shown, high, &mut into);
        ui.add_space(form::PANE_GAP);
        let columns = [
            ColumnSpec::new(s.t("s3-map-folder"), 340.0),
            ColumnSpec::new(s.t("s3-col-size"), 110.0),
            ColumnSpec::new(s.t("s3-map-share"), 90.0).numeric(),
            ColumnSpec::new(s.t("s3-map-objects"), 110.0).numeric(),
        ];
        // A size is written with its unit, which sorts as text; the share
        // has the same order.
        if let Some((1, up)) = self.table.sort {
            self.table.sort = Some((2, up));
        }
        let r = DataTable {
            theme,
            columns: &columns,
            rows: &shown.cells,
            row_height: hs_ui::table::row_height(),
            show_filter: false,
            copy_row_label: &s.t("table-copy-row"),
            built_in_menu: true,
            row_icons: material.then_some(shown.icons.as_slice()),
            empty_hint: None,
        }
        .show(ui, &mut self.table);
        let row = r.double_clicked.and_then(|i| shown.entries.get(i));
        if let Some(name) = into.or_else(|| row.and_then(|e| e.name.clone())) {
            self.at.push(name);
        }
        ask
    }

    /// Where the map is, each folder a way back, and its actions.
    fn head(&mut self, ui: &mut egui::Ui, s: &Services, theme: &Theme, ask: &mut Option<Ask>) {
        form::centred_row_wrapped(ui, |ui| {
            let root = format!("{}/{}", self.bucket, self.prefix);
            let mut back = None;
            let crumb = |ui: &mut egui::Ui, icon: &str, text: &str| {
                ui.add(egui::Button::new(format!("{icon} {text}")).frame(false))
                    .clicked()
            };
            if crumb(ui, ph::CHART_PIE_SLICE, root.trim_end_matches('/')) {
                back = Some(0);
            }
            for (i, name) in self.at.iter().enumerate() {
                ui.label(egui::RichText::new(ph::CARET_RIGHT).color(theme.text_muted));
                if crumb(ui, ph::FOLDER_SIMPLE, name) {
                    back = Some(i + 1);
                }
            }
            if let Some(n) = back {
                self.at.truncate(n);
            }
            ui.add_space(form::OPTION_GAP);
            if form::button(ui, theme, ph::FOLDER_OPEN, &s.t("s3-map-open"))
                .tip(s.t("s3-map-open-tip"))
                .clicked()
            {
                *ask = Some(Ask::Open(self.place()));
            }
            if form::button(ui, theme, ph::ARROW_CLOCKWISE, &s.t("s3-map-again")).clicked() {
                *ask = Some(Ask::ScanAgain);
            }
            if form::button(ui, theme, ph::X, &s.t("close")).clicked() {
                *ask = Some(Ask::Close);
            }
        });
    }
}

fn shown(usage: &Usage, at: &[String], material: bool, s: &Services) -> Shown {
    let mut f = &usage.root;
    for name in at {
        match f.folders.get(name) {
            Some(x) => f = x,
            None => break,
        }
    }
    let list = entries(f);
    let here = s.t("s3-map-here");
    let cells = list
        .iter()
        .map(|e| {
            let name = e.name.as_deref().unwrap_or(&here);
            let icon = if e.name.is_some() {
                ph::FOLDER_SIMPLE
            } else {
                ph::FILE
            };
            vec![
                if material {
                    name.to_string()
                } else {
                    format!("{icon} {name}")
                },
                human_size(e.size),
                share(e.size, f.size),
                e.count.to_string(),
            ]
        })
        .collect();
    let icons = if material {
        list.iter()
            .map(|e| match &e.name {
                Some(n) => hs_ui::fileicons::for_folder(n),
                None => hs_ui::fileicons::for_file("object"),
            })
            .collect()
    } else {
        Vec::new()
    };
    Shown {
        at: at.to_vec(),
        material,
        cells,
        icons,
        size: f.size,
        count: f.count,
        entries: list,
    }
}

fn share(part: u64, whole: u64) -> String {
    format!("{:.1}%", part as f64 * 100.0 / whole.max(1) as f64)
}

/// The areas, each with its name where there is room, and a click into a
/// folder.
fn draw(
    ui: &mut egui::Ui,
    s: &Services,
    theme: &Theme,
    shown: &Shown,
    high: f32,
    into: &mut Option<String>,
) {
    let (area, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), high), egui::Sense::hover());
    if !ui.is_rect_visible(area) {
        return;
    }
    let sized = shown.entries.iter().take_while(|e| e.size > 0).count();
    let drawn = if sized > AREAS { AREAS - 1 } else { sized };
    let mut sizes: Vec<f64> = shown.entries[..drawn]
        .iter()
        .map(|e| e.size as f64)
        .collect();
    let rest: u64 = shown.entries[drawn..sized].iter().map(|e| e.size).sum();
    if rest > 0 {
        sizes.push(rest as f64);
    }
    let here = s.t("s3-map-here");
    for (i, rect) in areas(&sizes, area).into_iter().enumerate() {
        let entry = shown.entries[..drawn].get(i);
        let name = match entry {
            Some(e) => e.name.clone().unwrap_or_else(|| here.clone()),
            None => s
                .i18n
                .t_args("s3-map-rest", &[("n", &(sized - drawn).to_string())]),
        };
        let size = entry.map_or(rest, |e| e.size);
        let folder = entry.and_then(|e| e.name.as_ref());
        let sense = if folder.is_some() {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        };
        let rect = rect.shrink(1.0);
        let r = ui.interact(rect, ui.id().with(("s3-map", i)), sense);
        let figures = format!("{} · {}", human_size(size), share(size, shown.size));
        r.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("{name} {figures}"))
        });
        let colour = hs_ui::palette8::by_index(i);
        let edge = if r.hovered() { theme.text } else { colour };
        ui.painter().rect(
            rect,
            2.0,
            colour.gamma_multiply(0.3),
            egui::Stroke::new(1.0, edge),
            egui::StrokeKind::Inside,
        );
        let inner = rect.shrink2(egui::vec2(6.0, 4.0));
        if inner.width() > 34.0 && inner.height() > 14.0 {
            let painter = ui.painter().with_clip_rect(inner.intersect(ui.clip_rect()));
            let line = |text: &str, colour| {
                let mut job = egui::text::LayoutJob::simple_singleline(
                    text.into(),
                    egui::FontId::proportional(13.0),
                    colour,
                );
                job.wrap = egui::text::TextWrapping::truncate_at_width(inner.width());
                painter.layout_job(job)
            };
            let first = line(&name, theme.text);
            let below = inner.min + egui::vec2(0.0, first.size().y + 2.0);
            painter.galley(inner.min, first, theme.text);
            if below.y + 14.0 < inner.max.y {
                painter.galley(below, line(&figures, theme.text_muted), theme.text_muted);
            }
        }
        if r.clicked()
            && let Some(f) = folder
        {
            *into = Some(f.clone());
        }
        r.tip(format!("{name}\n{figures}"));
    }
}

#[cfg(test)]
#[path = "usage_tests.rs"]
mod tests;
