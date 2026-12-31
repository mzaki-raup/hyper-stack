//! Charts: turning a result and its settings into what is drawn, and the
//! drawing (docs/tools/analytics.md §4.4). A [`Plan`] is worked out once per
//! result and drawn from every frame. The settings are named as Metabase
//! names them, whose cards this was first written for; Database makes its
//! own from the columns picked.

use egui_plot::{Bar, BarChart, Legend, Line, Plot, Points};
use serde_json::Value;

use crate::form;
use crate::icons::ph;
use crate::palette8;
use crate::theme::Theme;

/// What a column holds, as far as the screens format and align it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColumnKind {
    Integer,
    Decimal,
    Text,
    /// A date or a date and time, as the server wrote it.
    Time,
    Bool,
    Other,
}

impl ColumnKind {
    pub fn is_number(self) -> bool {
        matches!(self, ColumnKind::Integer | ColumnKind::Decimal)
    }
}

/// One column of a result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Column {
    /// The name the query gave it (what a chart's settings refer to).
    pub name: String,
    /// The title the server shows.
    pub title: String,
    pub kind: ColumnKind,
}

/// How a result is to be drawn.
#[derive(Debug, Clone, Copy)]
pub struct Look<'a> {
    /// `bar`, `line`, `pie`, `scalar`, …
    pub display: &'a str,
    pub viz: &'a Value,
}

/// The result: its columns and its rows of cells.
#[derive(Debug, Clone, Copy)]
pub struct Data<'a> {
    pub columns: &'a [Column],
    pub rows: &'a [Vec<Value>],
}

/// A value as the table shows it.
pub fn cell_text(kind: ColumnKind, v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => match kind {
            ColumnKind::Decimal | ColumnKind::Other | ColumnKind::Integer | ColumnKind::Text => {
                match n.as_i64() {
                    Some(i) => i.to_string(),
                    None => decimal(n.as_f64().unwrap_or(f64::NAN)),
                }
            }
            _ => n.to_string(),
        },
        Value::String(t) => match kind {
            ColumnKind::Time => time_text(t),
            _ => t.clone(),
        },
        other => other.to_string(),
    }
}

/// Up to two decimals, none trailing: `3.5`, `2`, `1234.57`. No thousands
/// separator, so a column still sorts as numbers.
fn decimal(f: f64) -> String {
    if !f.is_finite() {
        return String::new();
    }
    let t = format!("{f:.2}");
    t.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// `2026-01-01T00:00:00Z` is a date; a time of day keeps its time.
fn time_text(t: &str) -> String {
    let t = t.trim_end_matches('Z');
    let (date, time) = match t.split_once('T') {
        Some(p) => p,
        None => return t.to_string(),
    };
    let time = time.split(['+', '-']).next().unwrap_or(time);
    let time = time.split('.').next().unwrap_or(time);
    if time == "00:00:00" {
        date.to_string()
    } else {
        format!("{date} {time}")
    }
}

/// A card's own colour for a series (`#RRGGBB`), where it set one.
fn colour_of(look: &Look, name: &str) -> Option<[u8; 3]> {
    let hex = look
        .viz
        .pointer(&format!("/series_settings/{name}/color"))
        .and_then(Value::as_str)?;
    hex_colour(hex)
}

/// `#509EE3` as its three channels.
pub fn hex_colour(hex: &str) -> Option<[u8; 3]> {
    let h = hex.trim().strip_prefix('#')?;
    if h.len() != 6 {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
    Some([byte(0)?, byte(2)?, byte(4)?])
}

/// The card's number settings for one column: `column_settings` is keyed
/// by a JSON array such as `["name","TOTAL"]`.
fn column_settings<'a>(look: &'a Look, name: &str) -> Option<&'a Value> {
    let map = look.viz.get("column_settings")?.as_object()?;
    for (key, settings) in map {
        let Ok(parts) = serde_json::from_str::<Value>(key) else {
            continue;
        };
        let Some(arr) = parts.as_array() else {
            continue;
        };
        if arr.first().and_then(Value::as_str) == Some("name")
            && arr.get(1).and_then(Value::as_str) == Some(name)
        {
            return Some(settings);
        }
    }
    None
}

/// A result cell as the card formats it: a currency, a percentage, or a
/// number with thousands separators, when the column carries settings.
pub fn value_text(look: &Look, column: &Column, v: &Value) -> String {
    let Some(settings) = column_settings(look, &column.name) else {
        return cell_text(column.kind, v);
    };
    let Some(n) = number(v) else {
        return cell_text(column.kind, v);
    };
    let style = settings
        .get("number_style")
        .and_then(Value::as_str)
        .unwrap_or("");
    let decimals = settings
        .get("decimals")
        .and_then(Value::as_u64)
        .map(|d| d as usize);
    match style {
        "currency" => fmt_grouped(n, decimals.unwrap_or(2), currency_symbol(settings)),
        "percent" => {
            let pct = n * 100.0;
            let mut text = fmt_grouped(pct, decimals.unwrap_or(1), "");
            text.push('%');
            text
        }
        "scientific" => format!("{n:e}"),
        _ => fmt_grouped(
            n,
            decimals.unwrap_or(if n.fract() == 0.0 { 0 } else { 2 }),
            "",
        ),
    }
}

/// The sign, the symbol and thousands separators Metabase writes.
fn fmt_grouped(v: f64, decimals: usize, symbol: &str) -> String {
    let text = format!("{:.*}", decimals, v.abs());
    let (int, frac) = text.split_once('.').unwrap_or((&text, ""));
    let mut out = String::new();
    if v < 0.0 {
        out.push('-');
    }
    out.push_str(symbol);
    for (i, c) in int.chars().enumerate() {
        if i > 0 && (int.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if !frac.is_empty() {
        out.push('.');
        out.push_str(frac);
    }
    out
}

/// The currency sign a column setting asks for: its own symbol, a common
/// code, or a dollar.
fn currency_symbol(settings: &Value) -> &'static str {
    let cur = settings
        .get("currency")
        .and_then(Value::as_str)
        .unwrap_or("");
    match cur {
        "$" | "USD" | "" => "$",
        "€" | "EUR" => "€",
        "£" | "GBP" => "£",
        "¥" | "JPY" | "CNY" => "¥",
        _ => "$",
    }
}

/// A cell as a number, where it is one.
pub fn number(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(t) => t.trim().parse().ok(),
        _ => None,
    }
}

/// Why a result is shown as a table instead of a drawing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// The card is a table.
    IsTable,
    /// Metabase draws this kind (a map, a pivot, a funnel); this tab does not.
    NotDrawn,
    NoRows,
    /// The columns hold nothing a chart could plot.
    NoNumbers,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Scalar {
    pub title: String,
    pub value: String,
    /// A smart scalar's change against the period before.
    pub change: Option<Change>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    /// `+12.5%`
    pub text: String,
    pub up: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeriesKind {
    Line,
    Area,
    Bar,
    Scatter,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Series {
    pub name: String,
    pub kind: SeriesKind,
    pub points: Vec<[f64; 2]>,
    /// The card's own colour for this series (series_settings), before
    /// the shared palette.
    pub colour: Option<[u8; 3]>,
    /// Drawn against a right-hand axis because its scale is far from the
    /// biggest series'.
    pub right: bool,
    /// What a right-axis series' values are multiplied by to share the
    /// plot; 1.0 on the left axis.
    pub scale: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SeriesPlan {
    pub series: Vec<Series>,
    /// One label per whole x position, when X is not a number.
    pub x_labels: Option<Vec<String>>,
    pub x_title: String,
    pub stacked: bool,
    /// A row chart: bars lie down.
    pub horizontal: bool,
    /// Draw the right-hand axis, whose series all have this scale. `None`
    /// (each its own scale) leaves it to the hover and the legend.
    pub right_axis: Option<f64>,
}

impl SeriesPlan {
    /// Give the right-hand series one scale, which their biggest value
    /// fits, and draw its axis. It is 1, 2 or 5 of a power of ten, so the
    /// axis has round numbers where the left one does.
    pub fn share_right_axis(&mut self) {
        let right = self.series.iter().filter(|s| s.right);
        self.right_axis = right.map(|s| s.scale).reduce(f64::min).map(|most| {
            let ten = 10f64.powf(most.log10().floor());
            let step = [5.0, 2.0, 1.0].into_iter().find(|n| n * ten <= most);
            step.unwrap_or(1.0) * ten
        });
        if let Some(scale) = self.right_axis {
            for s in self.series.iter_mut().filter(|s| s.right) {
                s.scale = scale;
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Slice {
    pub label: String,
    pub value: f64,
    pub percent: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Plan {
    Scalar(Scalar),
    /// A progress bar or a gauge: the value against its goal.
    Progress {
        title: String,
        value: f64,
        goal: f64,
    },
    Series(SeriesPlan),
    Pie(Vec<Slice>),
    Table(Reason),
}

impl Plan {
    /// Whether the Chart view has a drawing to show.
    pub fn is_chart(&self) -> bool {
        !matches!(self, Plan::Table(_))
    }
}

/// The index of the column called `name`.
fn column_index(columns: &[Column], name: &str) -> Option<usize> {
    columns.iter().position(|c| c.name == name)
}

/// The column names a setting lists (`graph.dimensions`, `graph.metrics`).
fn setting_columns(look: &Look, key: &str, columns: &[Column]) -> Vec<usize> {
    look.viz
        .get(key)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .filter_map(|n| column_index(columns, n))
                .collect()
        })
        .unwrap_or_default()
}

/// What a card's display and a result make: the drawing, or the table with
/// the reason there is none.
pub fn plan(look: &Look, table: &Data) -> Plan {
    let display = look.display;
    if display == "table" {
        return Plan::Table(Reason::IsTable);
    }
    if !matches!(
        display,
        "scalar"
            | "smartscalar"
            | "progress"
            | "gauge"
            | "line"
            | "area"
            | "bar"
            | "row"
            | "combo"
            | "scatter"
            | "waterfall"
            | "pie"
    ) || display == "waterfall"
    {
        return Plan::Table(Reason::NotDrawn);
    }
    if table.rows.is_empty() {
        return Plan::Table(Reason::NoRows);
    }
    match display {
        "scalar" | "smartscalar" | "progress" | "gauge" => single(look, table),
        "pie" => pie(look, table),
        _ => series(look, table),
    }
}

/// The first numeric column, or the first column.
fn value_column(look: &Look, table: &Data) -> usize {
    let named = look
        .viz
        .get("scalar.field")
        .and_then(Value::as_str)
        .and_then(|n| column_index(table.columns, n));
    named
        .or_else(|| table.columns.iter().position(|c| c.kind.is_number()))
        .unwrap_or(0)
}

fn single(look: &Look, table: &Data) -> Plan {
    let col = value_column(look, table);
    let Some(column) = table.columns.get(col) else {
        return Plan::Table(Reason::NoNumbers);
    };
    let last = table.rows.len() - 1;
    let cell = |row: usize| table.rows.get(row).and_then(|r| r.get(col));
    let shown = cell(last)
        .map(|v| value_text(look, column, v))
        .unwrap_or_default();
    match look.display {
        "smartscalar" if last >= 1 => {
            let (now, before) = (cell(last).and_then(number), cell(last - 1).and_then(number));
            let change = match (now, before) {
                (Some(n), Some(b)) if b != 0.0 => {
                    let pct = (n - b) / b.abs() * 100.0;
                    Some(Change {
                        text: format!("{}{}%", if pct >= 0.0 { "+" } else { "" }, decimal(pct)),
                        up: pct >= 0.0,
                    })
                }
                _ => None,
            };
            Plan::Scalar(Scalar {
                title: column.title.clone(),
                value: shown,
                change,
            })
        }
        "progress" | "gauge" => {
            let goal = look.viz.get("progress.goal").and_then(number).or_else(|| {
                look.viz
                    .get("gauge.segments")
                    .and_then(Value::as_array)
                    .and_then(|a| a.last())
                    .and_then(|s| s.get("max"))
                    .and_then(number)
            });
            match (cell(last).and_then(number), goal) {
                (Some(value), Some(goal)) if goal > 0.0 => Plan::Progress {
                    title: column.title.clone(),
                    value,
                    goal,
                },
                _ => Plan::Scalar(Scalar {
                    title: column.title.clone(),
                    value: shown,
                    change: None,
                }),
            }
        }
        _ => Plan::Scalar(Scalar {
            title: column.title.clone(),
            value: shown,
            change: None,
        }),
    }
}

fn pie(look: &Look, table: &Data) -> Plan {
    let dim = look
        .viz
        .get("pie.dimension")
        .and_then(Value::as_str)
        .and_then(|n| column_index(table.columns, n))
        .unwrap_or(0);
    let metric = look
        .viz
        .get("pie.metric")
        .and_then(Value::as_str)
        .and_then(|n| column_index(table.columns, n))
        .or_else(|| {
            table
                .columns
                .iter()
                .enumerate()
                .position(|(i, c)| i != dim && c.kind.is_number())
        });
    let Some(metric) = metric else {
        return Plan::Table(Reason::NoNumbers);
    };
    let kind = table.columns[dim].kind;
    let mut slices: Vec<Slice> = table
        .rows
        .iter()
        .filter_map(|r| {
            let value = r.get(metric).and_then(number)?;
            (value > 0.0).then(|| Slice {
                label: r.get(dim).map(|v| cell_text(kind, v)).unwrap_or_default(),
                value,
                percent: 0.0,
            })
        })
        .collect();
    let total: f64 = slices.iter().map(|s| s.value).sum();
    if slices.is_empty() || total <= 0.0 {
        return Plan::Table(Reason::NoNumbers);
    }
    for s in &mut slices {
        s.percent = s.value / total * 100.0;
    }
    Plan::Pie(slices)
}

fn series(look: &Look, table: &Data) -> Plan {
    let display = look.display;
    let cols = &table.columns;
    let mut dims = setting_columns(look, "graph.dimensions", cols);
    if dims.is_empty() {
        dims.push(0);
    }
    let mut metrics = setting_columns(look, "graph.metrics", cols);
    if metrics.is_empty() {
        metrics = cols
            .iter()
            .enumerate()
            .filter(|(i, c)| !dims.contains(i) && c.kind.is_number())
            .map(|(i, _)| i)
            .collect();
    }
    if metrics.is_empty() {
        return Plan::Table(Reason::NoNumbers);
    }
    let x_col = dims[0];
    let numeric_x = cols[x_col].kind.is_number() && matches!(display, "scatter");
    let x_title = cols[x_col].title.clone();
    // A second dimension with one metric splits it into a series per value.
    let split = (dims.len() >= 2 && metrics.len() == 1).then(|| dims[1]);

    let mut labels: Vec<String> = Vec::new();
    let mut places: std::collections::HashMap<String, usize> = Default::default();
    let mut x_of = |row: &[Value]| -> Option<f64> {
        let cell = row.get(x_col)?;
        if numeric_x {
            return number(cell);
        }
        let label = cell_text(cols[x_col].kind, cell);
        let at = *places.entry(label).or_insert_with_key(|label| {
            labels.push(label.clone());
            labels.len() - 1
        });
        Some(at as f64)
    };
    let kind_of = |name: &str, first: bool| match display {
        "area" => SeriesKind::Area,
        "bar" | "row" => SeriesKind::Bar,
        "scatter" => SeriesKind::Scatter,
        "combo" => match look
            .viz
            .pointer(&format!("/series_settings/{name}/display"))
            .and_then(Value::as_str)
        {
            Some("bar") => SeriesKind::Bar,
            Some("area") => SeriesKind::Area,
            Some("line") => SeriesKind::Line,
            // A combo with no choice made: the first series bars, the rest lines.
            _ if first => SeriesKind::Bar,
            _ => SeriesKind::Line,
        },
        _ => SeriesKind::Line,
    };

    let mut out: Vec<Series> = Vec::new();
    if let Some(split_col) = split {
        let metric = metrics[0];
        for row in table.rows {
            let (Some(x), Some(y)) = (x_of(row), row.get(metric).and_then(number)) else {
                continue;
            };
            let name = row
                .get(split_col)
                .map(|v| cell_text(cols[split_col].kind, v))
                .unwrap_or_default();
            let at = out.iter().position(|s| s.name == name).unwrap_or_else(|| {
                out.push(Series {
                    kind: kind_of(&name, out.is_empty()),
                    colour: colour_of(look, &name),
                    name,
                    points: Vec::new(),
                    right: false,
                    scale: 1.0,
                });
                out.len() - 1
            });
            out[at].points.push([x, y]);
        }
    } else {
        for (n, &metric) in metrics.iter().enumerate() {
            let name = cols[metric].title.clone();
            let mut points = Vec::with_capacity(table.rows.len());
            for row in table.rows {
                if let (Some(x), Some(y)) = (x_of(row), row.get(metric).and_then(number)) {
                    points.push([x, y]);
                }
            }
            out.push(Series {
                kind: kind_of(&cols[metric].name, n == 0),
                colour: colour_of(look, &cols[metric].name),
                name,
                points,
                right: false,
                scale: 1.0,
            });
        }
    }
    out.retain(|s| !s.points.is_empty());
    if out.is_empty() {
        return Plan::Table(Reason::NoNumbers);
    }
    // A series far below the biggest one gets a right-hand axis, scaled
    // into the same plot: a count beside a sum otherwise reads as a flat
    // line at zero. Ten times is the threshold Metabase users describe.
    let big = out
        .iter()
        .map(|s| s.points.iter().map(|p| p[1].abs()).fold(0.0, f64::max))
        .fold(0.0, f64::max);
    if big > 0.0 {
        for s in &mut out {
            let m = s.points.iter().map(|p| p[1].abs()).fold(0.0, f64::max);
            if m > 0.0 && m * 10.0 < big {
                s.right = true;
                s.scale = big / m;
            }
        }
    }
    // A row chart lists the first category at the top, as Metabase does.
    if display == "row" {
        let last = labels.len().saturating_sub(1) as f64;
        for s in &mut out {
            for p in &mut s.points {
                p[0] = last - p[0];
            }
        }
        labels.reverse();
    }
    let stacked = matches!(
        look.viz.get("stackable.stack_type").and_then(Value::as_str),
        Some("stacked" | "normalized")
    );
    Plan::Series(SeriesPlan {
        series: out,
        x_labels: (!numeric_x).then_some(labels),
        x_title,
        stacked,
        horizontal: display == "row",
        right_axis: None,
    })
}

/// Draw a plan in the room there is. [`Plan::Table`] has nothing to draw;
/// its caller says why.
pub fn show(ui: &mut egui::Ui, theme: &Theme, plan: &Plan) {
    match plan {
        Plan::Table(_) => {}
        Plan::Scalar(sc) => scalar(ui, theme, sc),
        Plan::Progress { title, value, goal } => progress(ui, theme, title, *value, *goal),
        Plan::Pie(slices) => pie_chart(ui, theme, slices),
        Plan::Series(p) => series_chart(ui, p),
    }
}

/// A number big enough to read and small enough to fit the tile: a
/// dashboard's tile can be four columns wide (FEAT-0135, screen check).
fn fit_size(ui: &egui::Ui, text: &str, max: f32) -> f32 {
    let chars = text.chars().count().max(1) as f32;
    (ui.available_width().max(40.0) / (chars * 0.58)).clamp(14.0, max)
}

fn scalar(ui: &mut egui::Ui, theme: &Theme, sc: &Scalar) {
    ui.add_space(24.0);
    let size = fit_size(ui, &sc.value, 56.0);
    ui.vertical_centered(|ui| {
        ui.label(egui::RichText::new(&sc.value).size(size).strong());
        ui.label(egui::RichText::new(&sc.title).color(theme.text_muted));
        if let Some(c) = &sc.change {
            let colour = if c.up { theme.success } else { theme.error };
            let arrow = if c.up { ph::ARROW_UP } else { ph::ARROW_DOWN };
            ui.label(egui::RichText::new(format!("{arrow} {}", c.text)).color(colour));
        }
    });
}

fn progress(ui: &mut egui::Ui, theme: &Theme, title: &str, value: f64, goal: f64) {
    ui.add_space(24.0);
    let text = format!("{} / {}", fmt_num(value), fmt_num(goal));
    let size = fit_size(ui, &text, 40.0);
    ui.vertical_centered(|ui| {
        ui.label(egui::RichText::new(&text).size(size).strong());
        ui.label(egui::RichText::new(title).color(theme.text_muted));
        ui.add_space(form::ROW_GAP);
        let (rect, _) = ui.allocate_exact_size(
            egui::vec2(ui.available_width().min(520.0), 22.0),
            egui::Sense::hover(),
        );
        ui.painter().rect_filled(rect, 4.0, theme.surface);
        let frac = (value / goal).clamp(0.0, 1.0) as f32;
        let mut filled = rect;
        filled.set_right(rect.left() + rect.width() * frac);
        ui.painter().rect_filled(
            filled,
            4.0,
            if value >= goal {
                theme.success
            } else {
                theme.accent
            },
        );
    });
}

fn fmt_num(v: f64) -> String {
    if v.fract() == 0.0 {
        format!("{}", v as i64)
    } else {
        format!("{v:.2}")
    }
}

fn pie_chart(ui: &mut egui::Ui, theme: &Theme, slices: &[Slice]) {
    let side = ui.available_height().clamp(90.0, 360.0);
    ui.horizontal_top(|ui| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(side, side), egui::Sense::hover());
        let centre = rect.center();
        let radius = side / 2.0 - 4.0;
        let mut mesh = egui::Mesh::default();
        let mut from = -std::f32::consts::FRAC_PI_2;
        for (i, sl) in slices.iter().enumerate() {
            let sweep = (sl.percent / 100.0) as f32 * std::f32::consts::TAU;
            let steps = ((sweep / 0.08).ceil() as usize).max(1);
            let colour = palette8::by_index(i);
            for k in 0..steps {
                let a0 = from + sweep * k as f32 / steps as f32;
                let a1 = from + sweep * (k + 1) as f32 / steps as f32;
                let base = mesh.vertices.len() as u32;
                for p in [
                    centre,
                    centre + radius * egui::vec2(a0.cos(), a0.sin()),
                    centre + radius * egui::vec2(a1.cos(), a1.sin()),
                ] {
                    mesh.vertices.push(egui::epaint::Vertex {
                        pos: p,
                        uv: egui::epaint::WHITE_UV,
                        color: colour,
                    });
                }
                mesh.indices.extend([base, base + 1, base + 2]);
            }
            from += sweep;
        }
        ui.painter().add(egui::Shape::mesh(mesh));
        ui.add_space(form::ROW_GAP * 2.0);
        ui.vertical(|ui| {
            for (i, sl) in slices.iter().enumerate() {
                form::centred_row(ui, |ui| {
                    let (sw, _) =
                        ui.allocate_exact_size(egui::vec2(12.0, 12.0), egui::Sense::hover());
                    ui.painter().rect_filled(sw, 2.0, palette8::by_index(i));
                    ui.label(format!("{}  {:.1}%", sl.label, sl.percent));
                });
            }
        });
    });
    let _ = theme;
}

fn series_chart(ui: &mut egui::Ui, p: &SeriesPlan) {
    let height = ui.available_height().max(120.0);
    let labels = p.x_labels.clone();
    let at = |v: f64| -> String {
        let r = v.round();
        if (v - r).abs() > 1e-6 || r < 0.0 {
            return String::new();
        }
        match &labels {
            // A tick past the last category has no label.
            Some(l) => l.get(r as usize).cloned().unwrap_or_default(),
            None => fmt_num(v),
        }
    };
    let horizontal = p.horizontal;
    // The right axis is drawn in the left one's plot, so the hover reads
    // the true value back out and says which axis it came from.
    let scales: std::collections::HashMap<String, (f64, bool)> = p
        .series
        .iter()
        .map(|s| {
            (
                if s.right {
                    format!("{} (right)", s.name)
                } else {
                    s.name.clone()
                },
                (s.scale, s.right),
            )
        })
        .collect();
    let mut plot = Plot::new(ui.id().with("chart"))
        .height(height)
        .legend(Legend::default())
        .allow_scroll(false)
        .label_formatter({
            let labels = p.x_labels.clone();
            let horizontal = p.horizontal;
            let scales = scales.clone();
            move |hover| {
                use egui_plot::HoverPosition;
                let (name, x, y) = match hover {
                    HoverPosition::NearDataPoint {
                        plot_name,
                        position,
                        ..
                    } => (Some(*plot_name), position.x, position.y),
                    HoverPosition::Elsewhere { position } => (None, position.x, position.y),
                };
                let (cat, val) = if horizontal { (y, x) } else { (x, y) };
                let cat = match &labels {
                    Some(l) if (cat - cat.round()).abs() < 1e-6 && cat >= 0.0 => {
                        l.get(cat.round() as usize).cloned().unwrap_or_default()
                    }
                    _ => fmt_num(cat),
                };
                let note = name
                    .and_then(|n| scales.get(n))
                    .map(|(scale, right)| (scale, *right))
                    .filter(|(_, right)| *right);
                let shown = note.map(|(scale, _)| val / scale).unwrap_or(val);
                let suffix = if note.is_some() { " (right)" } else { "" };
                Some(match name {
                    Some(n) => format!("{n}\n{cat}: {}{suffix}", fmt_num(shown)),
                    None => format!("{cat}: {}{suffix}", fmt_num(shown)),
                })
            }
        });
    if horizontal {
        plot = plot.y_axis_formatter(move |m, _| at(m.value));
        plot = plot.x_axis_label(egui::RichText::new(""));
    } else {
        plot = plot.x_axis_formatter(move |m, _| at(m.value));
        plot = plot.x_axis_label(p.x_title.clone());
    }
    if let Some(scale) = p.right_axis {
        plot = plot.custom_y_axes(vec![
            egui_plot::AxisHints::new_y(),
            egui_plot::AxisHints::new_y()
                .placement(egui_plot::HPlacement::Right)
                .formatter(move |m, _| fmt_num(m.value / scale)),
        ]);
    }
    let bars: Vec<&Series> = p
        .series
        .iter()
        .filter(|s| s.kind == SeriesKind::Bar)
        .collect();
    let n_bars = bars.len().max(1);
    let group_w = 0.7 / if p.stacked { 1.0 } else { n_bars as f64 };
    plot.show(ui, |plot_ui| {
        // Stacked bars sit on the sum so far at each position.
        let mut totals: std::collections::HashMap<i64, f64> = std::collections::HashMap::new();
        let mut bar_no = 0usize;
        for (i, s) in p.series.iter().enumerate() {
            let colour = s
                .colour
                .map(|[r, g, b]| egui::Color32::from_rgb(r, g, b))
                .unwrap_or_else(|| palette8::by_index(i));
            let plot_name = if s.right {
                format!("{} (right)", s.name)
            } else {
                s.name.clone()
            };
            // A right-axis series is scaled into the left one's range.
            let pts: Vec<[f64; 2]> = s.points.iter().map(|[x, y]| [*x, y * s.scale]).collect();
            match s.kind {
                SeriesKind::Line | SeriesKind::Area => {
                    let mut line = Line::new(plot_name.clone(), pts.clone())
                        .color(colour)
                        .width(2.0);
                    if s.kind == SeriesKind::Area {
                        line = line.fill(0.0).fill_alpha(0.25);
                    }
                    plot_ui.line(line);
                    plot_ui.points(
                        Points::new(plot_name.clone(), pts.clone())
                            .color(colour)
                            .radius(3.0),
                    );
                }
                SeriesKind::Scatter => {
                    plot_ui.points(
                        Points::new(plot_name.clone(), pts.clone())
                            .color(colour)
                            .radius(4.0),
                    );
                }
                SeriesKind::Bar => {
                    let shift = if p.stacked {
                        0.0
                    } else {
                        (bar_no as f64 - (n_bars as f64 - 1.0) / 2.0) * group_w
                    };
                    bar_no += 1;
                    let items: Vec<Bar> = pts
                        .iter()
                        .map(|[x, y]| {
                            let mut b = Bar::new(x + shift, *y).width(group_w).fill(colour);
                            if p.stacked {
                                let key = x.round() as i64;
                                let base = totals.entry(key).or_insert(0.0);
                                b = b.base_offset(*base);
                                *base += *y;
                            }
                            if horizontal {
                                b = b.horizontal();
                            }
                            b
                        })
                        .collect();
                    let mut chart = BarChart::new(plot_name.clone(), items).color(colour);
                    if horizontal {
                        chart = chart.horizontal();
                    }
                    plot_ui.bar_chart(chart);
                }
            }
        }
    });
}
