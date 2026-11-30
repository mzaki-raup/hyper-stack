//! Grafana through its HTTP API (docs/tools/analytics.md §4.12, §5.6),
//! read-only. A service-account token or a username and password sign in;
//! folders and dashboards are the tree, data sources their own section,
//! and a dashboard is its panels on Grafana's 24-column grid, each drawn
//! from the data frames the one query API returns. A panel type this tab
//! does not draw says so and opens the dashboard in the browser. Explore
//! runs an ad-hoc query against a data source.
//!
//! The client is hs_core::grafana, the same one the Logs activity's
//! Grafana source reads through (ADR-034: tools never depend on each
//! other).

use std::collections::HashMap;

use async_trait::async_trait;
use hs_core::grafana::{self as gf, FieldKind, Frame, Window};
use hs_core::service_http::s;
use parking_lot::Mutex;
use serde_json::{Value, json};

use super::{
    BiProvider, Caps, Card, Column, ColumnKind, Content, DashCard, DashParam, Dashboard, Found,
    Kind, Node, ParamKind, Result, SEARCH_PAGE, ServerInfo, Support, Table,
};

/// The newest Grafana this tab has been tried against (the bench runs 11.3).
/// A newer one is tried all the same and its header says so.
pub const NEWEST_TESTED_MAJOR: u32 = 11;

/// The time ranges the picker offers, in order, and how far back each goes
/// in seconds. Grafana's own names, so they read the same in its interface.
pub const RANGES: [(&str, i64); 7] = [
    ("Last 5 minutes", 5 * 60),
    ("Last 15 minutes", 15 * 60),
    ("Last 1 hour", 60 * 60),
    ("Last 6 hours", 6 * 60 * 60),
    ("Last 24 hours", 24 * 60 * 60),
    ("Last 7 days", 7 * 24 * 60 * 60),
    ("Last 30 days", 30 * 24 * 60 * 60),
];

/// The range a dashboard opens on when its own time model is not one of
/// the picker's.
pub const DEFAULT_RANGE: &str = "Last 6 hours";

/// The id of the time range among a dashboard's parameters.
pub const TIME: &str = "time";

/// The type word that marks the time range rather than a template variable.
pub const TIME_TYPE: &str = "grafana/time";

/// The picker's word for an absolute range.
pub const ABSOLUTE: &str = "Absolute";

/// The type word of the two absolute end fields.
pub const ABSOLUTE_TYPE: &str = "grafana/absolute";

/// The ids of the two absolute ends among a dashboard's parameters.
pub const FROM: &str = "time.from";
pub const TO: &str = "time.to";

/// The section node holding the data sources.
const DATASOURCES: &str = "datasources";

/// Grafana's own grid row, in pixels.
const GRAFANA_ROW_PX: f32 = 30.0;

/// The grid row this dashboard draws, in points (`crate::grid::ROW`).
const BOARD_ROW_PX: f32 = 56.0;

/// The collection a data source row shows.
const DIR_DATASOURCES: &str = "Data Sources";

/// A panel type this tab draws, and the chart it is drawn as.
fn display_of(panel_type: &str) -> Option<&'static str> {
    Some(match panel_type {
        "timeseries" | "graph" => "line",
        "barchart" => "bar",
        "bargauge" => "row",
        "stat" => "scalar",
        "gauge" => "progress",
        "table" => "table",
        "piechart" | "pie" => "pie",
        "logs" => "table",
        _ => return None,
    })
}

/// The range a label names, as the two instants it covers.
pub fn range_bounds(label: &str) -> (i64, i64) {
    let seconds = RANGES
        .iter()
        .find(|(name, _)| *name == label)
        .map(|(_, s)| *s)
        .unwrap_or(6 * 60 * 60);
    let now = chrono::Utc::now().timestamp_millis();
    (now - seconds * 1000, now)
}

/// The window a dashboard's parameters name: the two absolute fields when
/// the range is `Absolute` and both parse, else the relative range (a
/// bad or empty absolute pair falls back to it).
pub fn bounds(values: &[(String, String)]) -> (i64, i64) {
    if value_of(values, TIME) == ABSOLUTE
        && let (Some(from), Some(to)) = (
            parse_time(&value_of(values, FROM)),
            parse_time(&value_of(values, TO)),
        )
        && to > from
    {
        return (from, to);
    }
    range_bounds(&value_of(values, TIME))
}

/// An absolute end as epoch milliseconds: RFC 3339, `YYYY-MM-DD HH:MM[:SS]`
/// or a bare date, read as UTC.
pub fn parse_time(text: &str) -> Option<i64> {
    let t = text.trim();
    if t.is_empty() {
        return None;
    }
    if let Ok(d) = chrono::DateTime::parse_from_rfc3339(t) {
        return Some(d.timestamp_millis());
    }
    for fmt in ["%Y-%m-%d %H:%M:%S", "%Y-%m-%d %H:%M"] {
        if let Ok(n) = chrono::NaiveDateTime::parse_from_str(t, fmt) {
            return Some(n.and_utc().timestamp_millis());
        }
    }
    chrono::NaiveDate::parse_from_str(t, "%Y-%m-%d")
        .ok()
        .and_then(|d| d.and_hms_opt(0, 0, 0))
        .map(|n| n.and_utc().timestamp_millis())
}

/// The label a dashboard's own time model asks for, where the picker has it.
pub fn range_of(from: &str) -> &'static str {
    match from.trim() {
        "now-5m" => "Last 5 minutes",
        "now-15m" => "Last 15 minutes",
        "now-1h" => "Last 1 hour",
        "now-6h" => "Last 6 hours",
        "now-24h" => "Last 24 hours",
        "now-7d" => "Last 7 days",
        "now-30d" => "Last 30 days",
        _ => DEFAULT_RANGE,
    }
}

/// Substitute Grafana's template variables in one string, longest name
/// first so $series does not eat $seriesName.
pub fn substitute(text: &str, values: &[(String, String)]) -> String {
    let mut out = text.to_string();
    let mut vars: Vec<&(String, String)> = values
        .iter()
        .filter(|(id, _)| id != TIME && !id.is_empty())
        .collect();
    vars.sort_by_key(|(id, _)| std::cmp::Reverse(id.len()));
    for (name, value) in vars {
        let braced = ["$", "{", name, "}"].concat();
        out = out.replace(&braced, value);
        out = out.replace(&["$", name].concat(), value);
    }
    out
}

/// Every string of a query object substituted, leaving the rest as it is.
pub fn substitute_json(v: &Value, values: &[(String, String)]) -> Value {
    match v {
        Value::String(t) => Value::String(substitute(t, values)),
        Value::Array(a) => Value::Array(a.iter().map(|x| substitute_json(x, values)).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, v)| (k.clone(), substitute_json(v, values)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// The parameter named name as typed, or "".
fn value_of(values: &[(String, String)], name: &str) -> String {
    values
        .iter()
        .find(|(id, _)| id == name)
        .map(|(_, v)| v.clone())
        .unwrap_or_default()
}

/// A cell as a number, where it is one.
fn number(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(t) => t.trim().parse().ok(),
        _ => None,
    }
}

/// A cell as text, however the frame holds it.
fn text(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(t) => t.clone(),
        Value::Number(n) => match n.as_i64() {
            Some(i) => i.to_string(),
            None => n.as_f64().map(|f| format!("{f}")).unwrap_or_default(),
        },
        Value::Bool(b) => b.to_string(),
        other => other.to_string(),
    }
}

/// A frame's time as the table spells it. Grafana sends RFC 3339 strings
/// for Loki and epoch milliseconds for other data sources; a raw epoch on
/// the axis is what the chart drew before this.
fn time_cell(v: &Value) -> Value {
    let Value::Number(n) = v else {
        return v.clone();
    };
    let raw = n.as_i64().unwrap_or(0);
    // Seconds, milliseconds or nanoseconds, by magnitude.
    let ms = if raw > 1_000_000_000_000_000 {
        raw / 1_000_000
    } else if raw > 100_000_000_000 {
        raw
    } else {
        raw * 1000
    };
    chrono::DateTime::<chrono::Utc>::from_timestamp_millis(ms)
        .map(|t| Value::String(t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)))
        .unwrap_or_else(|| v.clone())
}

/// A frame field's name, or the one label value that tells its series
/// apart (a Loki stream, a Prometheus label set).
fn field_title(f: &gf::Field) -> String {
    if !f.name.is_empty() {
        return f.name.clone();
    }
    f.labels
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Whether a field is Loki's metadata rather than a column to show.
fn is_metadata(name: &str) -> bool {
    matches!(name, "labels" | "labelTypes" | "tsNs" | "id")
}

/// The rows of limit at most.
fn cap(rows: Vec<Vec<Value>>, limit: usize) -> Vec<Vec<Value>> {
    rows.into_iter().take(limit.max(1)).collect()
}

/// A logs panel as a table: when, how bad, the line.
pub fn logs_table(frames: &[Frame], limit: usize) -> Table {
    let columns = vec![
        Column {
            name: "Time".into(),
            title: "Time".into(),
            kind: ColumnKind::Time,
        },
        Column {
            name: "Level".into(),
            title: "Level".into(),
            kind: ColumnKind::Text,
        },
        Column {
            name: "Line".into(),
            title: "Line".into(),
            kind: ColumnKind::Text,
        },
    ];
    let mut rows = Vec::new();
    for f in frames {
        let time = f.field(FieldKind::Time);
        let line = f
            .fields
            .iter()
            .position(|x| x.name == "Line")
            .or_else(|| f.fields.iter().position(|x| x.kind == FieldKind::Text));
        let labels = f
            .fields
            .iter()
            .position(|x| x.name == "labels")
            .or_else(|| f.fields.iter().position(|x| x.kind == FieldKind::Other));
        for i in 0..f.rows() {
            let line_text = line
                .and_then(|c| f.cell(c, i))
                .map(text)
                .unwrap_or_default();
            let when = time
                .and_then(|c| f.cell(c, i))
                .map(time_cell)
                .unwrap_or(Value::Null);
            let level = labels
                .and_then(|c| f.cell(c, i))
                .map(|v| gf::labels(Some(v)))
                .and_then(|l| l.get("level").or_else(|| l.get("detected_level")).cloned())
                .unwrap_or_default();
            rows.push(vec![when, Value::String(level), Value::String(line_text)]);
        }
    }
    if rows.is_empty() {
        return Table::default();
    }
    Table {
        columns,
        rows: cap(rows, limit),
        ..Table::default()
    }
}

/// Every frame as one table: the first frame's time (where it has one),
/// then one column per field of every frame. This is the shape the chart
/// code turns into lines, bars and pies.
pub fn wide_table(frames: &[Frame], limit: usize) -> Table {
    let time_col = frames.iter().find_map(|f| f.field(FieldKind::Time));
    let mut columns = Vec::new();
    if time_col.is_some() {
        columns.push(Column {
            name: "Time".into(),
            title: "Time".into(),
            kind: ColumnKind::Time,
        });
    }
    struct Pick {
        frame: usize,
        field: usize,
    }
    let mut picks: Vec<Pick> = Vec::new();
    for (fi, f) in frames.iter().enumerate() {
        for (i, field) in f.fields.iter().enumerate() {
            if Some(i) == time_col || is_metadata(&field.name) {
                continue;
            }
            let kind = match field.kind {
                FieldKind::Time => ColumnKind::Time,
                FieldKind::Number => ColumnKind::Decimal,
                FieldKind::Text => ColumnKind::Text,
                FieldKind::Bool => ColumnKind::Bool,
                FieldKind::Other => ColumnKind::Text,
            };
            columns.push(Column {
                name: field_title(field),
                title: field_title(field),
                kind,
            });
            picks.push(Pick {
                frame: fi,
                field: i,
            });
        }
    }
    let rows_count = frames.iter().map(Frame::rows).max().unwrap_or(0);
    let mut rows = Vec::with_capacity(rows_count);
    for r in 0..rows_count {
        let mut row = Vec::with_capacity(columns.len());
        if let Some(c) = time_col {
            let v = frames
                .first()
                .and_then(|f| f.cell(c, r))
                .map(time_cell)
                .unwrap_or(Value::Null);
            row.push(v);
        }
        for p in &picks {
            row.push(
                frames[p.frame]
                    .cell(p.field, r)
                    .cloned()
                    .unwrap_or(Value::Null),
            );
        }
        rows.push(row);
    }
    Table {
        columns,
        rows: cap(rows, limit),
        ..Table::default()
    }
}

/// A bar gauge: one row per series, its last value. Drawn as lying bars.
pub fn bars_table(frames: &[Frame], limit: usize) -> Table {
    let mut rows = Vec::new();
    for f in frames {
        let time = f.field(FieldKind::Time);
        for (i, field) in f.fields.iter().enumerate() {
            if Some(i) == time || is_metadata(&field.name) {
                continue;
            }
            let last = (0..f.rows())
                .rev()
                .find_map(|r| f.cell(i, r).and_then(number));
            if let Some(v) = last {
                rows.push(vec![Value::String(field_title(field)), json!(v)]);
            }
        }
    }
    if rows.is_empty() {
        return Table::default();
    }
    Table {
        columns: vec![
            Column {
                name: "Series".into(),
                title: "Series".into(),
                kind: ColumnKind::Text,
            },
            Column {
                name: "Value".into(),
                title: "Value".into(),
                kind: ColumnKind::Decimal,
            },
        ],
        rows: cap(rows, limit),
        ..Table::default()
    }
}

/// A stat, a gauge or a number: the last value of the first numeric field.
pub fn single_table(frames: &[Frame]) -> Table {
    for f in frames {
        for (i, field) in f.fields.iter().enumerate() {
            if !field.kind.is_number() {
                continue;
            }
            if let Some(v) = (0..f.rows())
                .rev()
                .find_map(|r| f.cell(i, r).and_then(number))
            {
                return Table {
                    columns: vec![Column {
                        name: field_title(field),
                        title: field_title(field),
                        kind: ColumnKind::Decimal,
                    }],
                    rows: vec![vec![json!(v)]],
                    ..Table::default()
                };
            }
        }
    }
    Table::default()
}

/// A pie: each category and its value, from a frame with a text field and
/// a number, else one slice per series.
pub fn pie_table(frames: &[Frame], limit: usize) -> Table {
    let mut rows = Vec::new();
    for f in frames {
        let dim = f.field(FieldKind::Text);
        let metric = f.field(FieldKind::Number);
        if let (Some(dim), Some(metric)) = (dim, metric) {
            for r in 0..f.rows() {
                let (Some(name), Some(v)) = (f.cell(dim, r), f.cell(metric, r).and_then(number))
                else {
                    continue;
                };
                rows.push(vec![json!(text(name)), json!(v)]);
            }
        } else if let Some(metric) = metric {
            let v = (0..f.rows())
                .rev()
                .find_map(|r| f.cell(metric, r).and_then(number));
            if let Some(v) = v {
                rows.push(vec![json!(field_title(&f.fields[metric])), json!(v)]);
            }
        }
    }
    if rows.is_empty() {
        return Table::default();
    }
    Table {
        columns: vec![
            Column {
                name: "Name".into(),
                title: "Name".into(),
                kind: ColumnKind::Text,
            },
            Column {
                name: "Value".into(),
                title: "Value".into(),
                kind: ColumnKind::Decimal,
            },
        ],
        rows: cap(rows, limit),
        ..Table::default()
    }
}

/// A panel's frames as the table its drawing reads.
pub fn panel_table(frames: &[Frame], panel_type: &str, limit: usize) -> Table {
    match panel_type {
        "logs" => logs_table(frames, limit),
        "bargauge" => bars_table(frames, limit),
        "stat" | "gauge" => single_table(frames),
        "piechart" | "pie" => pie_table(frames, limit),
        _ => wide_table(frames, limit),
    }
}

/// The version support a Grafana major number is.
pub fn support_for(major: Option<u32>) -> Support {
    match major {
        Some(m) if m < gf::OLDEST_MAJOR => Support::TooOld,
        Some(m) if m > NEWEST_TESTED_MAJOR => Support::Newer,
        Some(_) => Support::Supported,
        None => Support::Unknown,
    }
}

pub struct Grafana {
    client: gf::Grafana,
    web: String,
    /// The dashboards read, by uid, for the template variables' choices.
    models: Mutex<HashMap<String, Value>>,
    /// Every data source, read once (a dashboard names its panels' by uid).
    sources: Mutex<Option<Vec<gf::DataSource>>>,
}

impl Grafana {
    pub fn new(cfg: crate::profile::GrafanaConfig) -> Result<Grafana> {
        let web = cfg.url.trim_end_matches('/').to_string();
        let client = gf::Grafana::new(cfg)?;
        Ok(Grafana {
            client,
            web,
            models: Mutex::new(HashMap::new()),
            sources: Mutex::new(None),
        })
    }

    /// The data sources, read once.
    async fn sources(&self) -> Result<Vec<gf::DataSource>> {
        if let Some(list) = self.sources.lock().clone() {
            return Ok(list);
        }
        let list = self.client.datasources().await?;
        *self.sources.lock() = Some(list.clone());
        Ok(list)
    }

    /// Every dashboard, with its folder.
    async fn dashboards(&self) -> Result<Vec<gf::Hit>> {
        self.client.search("", Some("dash-db"), 1000).await
    }

    /// The model read for a dashboard, from the cache or the server.
    async fn model(&self, uid: &str) -> Result<Value> {
        if let Some(m) = self.models.lock().get(uid).cloned() {
            return Ok(m);
        }
        let doc = self.client.dashboard(uid).await?;
        self.models
            .lock()
            .insert(uid.to_string(), doc.dashboard.clone());
        Ok(doc.dashboard)
    }

    /// The dashboard a model describes, on the grid its panels carry.
    fn build(&self, uid: &str, model: &Value, types: &HashMap<String, String>) -> Dashboard {
        let mut params = Vec::new();
        let from = model
            .pointer("/time/from")
            .and_then(Value::as_str)
            .unwrap_or("");
        params.push(DashParam {
            id: TIME.into(),
            name: "Time Range".into(),
            ty: TIME_TYPE.into(),
            kind: ParamKind::Text,
            default: range_of(from).into(),
        });
        // The two ends of an absolute range; the toolbar draws them when
        // the picker says Absolute.
        for (id, name) in [(FROM, "From"), (TO, "To")] {
            params.push(DashParam {
                id: id.into(),
                name: name.into(),
                ty: ABSOLUTE_TYPE.into(),
                kind: ParamKind::Text,
                default: String::new(),
            });
        }
        for v in model
            .pointer("/templating/list")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default()
        {
            let ty = s(v, "type");
            if ty == "constant" || v.get("hide").and_then(Value::as_i64).unwrap_or(0) == 2 {
                continue;
            }
            let id = s(v, "name");
            if id.is_empty() {
                continue;
            }
            let label = s(v, "label");
            let default = v
                .pointer("/current/text")
                .and_then(Value::as_str)
                .filter(|t| !t.is_empty())
                .or_else(|| v.pointer("/current/value").and_then(Value::as_str))
                .unwrap_or("")
                .to_string();
            params.push(DashParam {
                id: id.clone(),
                name: if label.is_empty() { id } else { label },
                ty: format!("grafana/{ty}"),
                kind: ParamKind::Text,
                default,
            });
        }
        let mut cards = Vec::new();
        walk_panels(
            model
                .get("panels")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or_default(),
            uid,
            &self.web,
            types,
            &mut cards,
        );
        Dashboard {
            id: uid.to_string(),
            name: s(model, "title"),
            description: s(model, "description"),
            tabs: Vec::new(),
            params,
            cards,
        }
    }
}

/// Add a dashboard's panels to its grid, opening rows (and their collapsed
/// panels) and turning text panels and undrawn types into their tiles.
fn walk_panels(
    panels: &[Value],
    uid: &str,
    web: &str,
    types: &HashMap<String, String>,
    out: &mut Vec<DashCard>,
) {
    for p in panels {
        let ty = s(p, "type");
        if ty == "row" {
            if let Some(children) = p.get("panels").and_then(Value::as_array) {
                walk_panels(children, uid, web, types, out);
            }
            continue;
        }
        let Some(id) = p.get("id").and_then(Value::as_i64) else {
            continue;
        };
        let title = {
            let t = s(p, "title");
            if t.is_empty() {
                format!("Panel {id}")
            } else {
                t
            }
        };
        let grid = |k: &str| {
            p.pointer(&format!("/gridPos/{k}"))
                .and_then(Value::as_u64)
                .unwrap_or(0) as u32
        };
        let (row, col, size_x, size_y) = (grid("y"), grid("x"), grid("w"), grid("h"));
        // A Grafana grid row is 30 px; this dashboard's grid row is 56 (the
        // board's, docs/tools/analytics.md §4.5). A panel keeps Grafana's
        // proportions, and its row moves up by the same scale so the
        // panels above and below still meet.
        let scale = |rows: u32| (rows as f32 * GRAFANA_ROW_PX / BOARD_ROW_PX).round() as u32;
        let row = scale(row);
        let size_y = scale(size_y).max(1);
        let content = if ty == "text" {
            Content::Text {
                text: p
                    .pointer("/options/content")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                heading: false,
            }
        } else if display_of(&ty).is_none() {
            Content::Link {
                title,
                url: format!("{web}/d/{uid}?viewPanel={id}"),
            }
        } else {
            let (ds_uid, ds_type) = panel_datasource(p, types);
            let targets = p
                .get("targets")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let goal = p
                .pointer("/fieldConfig/defaults/max")
                .and_then(number)
                .or_else(|| p.get("max").and_then(number));
            let display = display_of(&ty).unwrap_or("table");
            let mut viz = json!({ "grafana": {
                "uid": uid, "panel": id, "type": ty,
                "datasource": { "uid": ds_uid, "type": ds_type },
                "targets": targets,
            }});
            if let Some(goal) = goal {
                viz["progress.goal"] = json!(goal);
            }
            Content::Card {
                card: Box::new(Card {
                    id: id.to_string(),
                    // A panel is not a question: its tile title does not open
                    // one (ui::board draws it as plain text for this kind).
                    kind: Kind::Dashboard,
                    name: title,
                    description: String::new(),
                    display: display.to_string(),
                    native_sql: None,
                    database: String::new(),
                    params: Vec::new(),
                    viz,
                }),
                mappings: Vec::new(),
            }
        };
        out.push(DashCard {
            id: format!("p{id}"),
            tab: None,
            row,
            col,
            size_x: size_x.max(1),
            size_y: size_y.max(1),
            content,
        });
    }
}

/// A panel's data source: its own, its first target's, or none.
fn panel_datasource(p: &Value, types: &HashMap<String, String>) -> (String, String) {
    let from = |v: Option<&Value>| -> Option<(String, String)> {
        let v = v?;
        let uid = match v {
            Value::String(t) => t.clone(),
            Value::Object(_) => s(v, "uid"),
            _ => String::new(),
        };
        if uid.is_empty() {
            return None;
        }
        let mut ty = s(v, "type");
        if ty.is_empty() {
            ty = types.get(&uid).cloned().unwrap_or_default();
        }
        Some((uid, ty))
    };
    from(p.get("datasource"))
        .or_else(|| {
            p.get("targets")
                .and_then(Value::as_array)
                .and_then(|a| a.first())
                .and_then(|t| from(t.get("datasource")))
        })
        .unwrap_or_default()
}

#[async_trait]
impl BiProvider for Grafana {
    async fn connect(&self) -> Result<ServerInfo> {
        let health = self.client.health().await?;
        // Folders prove the credential: /api/health is public.
        self.client.folders().await.map_err(|e| {
            super::sign_in_error(
                "Grafana",
                &e,
                "Check the token, or the username and password.",
            )
        })?;
        let signed_in_as = self.client.user().await.unwrap_or_default();
        let major = gf::parse_version(&health.version).map(|v| v[0]);
        Ok(ServerInfo {
            product: "Grafana".into(),
            version_text: health.version.clone(),
            version: None,
            signed_in_as,
            support: support_for(major),
        })
    }

    fn capabilities(&self) -> Caps {
        Caps {
            browse: true,
            native_sql: false,
            views: false,
            extracts: false,
            search_kinds: &[Kind::Dashboard, Kind::Folder],
            tables: false,
            data_section: "",
            jobs: false,
            view_data: false,
            view_files: &[],
            view_filters: false,
            kpis: false,
            explore: true,
            pictures: true,
            extracts_keys: [""; 4],
        }
    }

    async fn children(&self, parent: &str) -> Result<Vec<Node>> {
        match parent {
            "root" => {
                let folders = self.client.folders().await?;
                let mut out: Vec<Node> = gf::folders_under(&folders, "")
                    .into_iter()
                    .map(folder_node)
                    .collect();
                let mut loose: Vec<Node> = self
                    .dashboards()
                    .await?
                    .iter()
                    .filter(|h| h.folder_uid.is_empty())
                    .map(dashboard_node)
                    .collect();
                loose.sort_by_key(|n| n.name.to_lowercase());
                out.extend(loose);
                out.push(Node {
                    kind: Kind::Folder,
                    id: DATASOURCES.into(),
                    name: DIR_DATASOURCES.into(),
                    description: String::new(),
                    collection: String::new(),
                    edited: String::new(),
                    editor: String::new(),
                });
                Ok(out)
            }
            DATASOURCES => Ok(self
                .sources()
                .await?
                .iter()
                .map(|d| Node {
                    kind: Kind::DataSource,
                    id: format!("ds:{}", d.uid),
                    name: d.name.clone(),
                    description: d.ty.clone(),
                    collection: DIR_DATASOURCES.into(),
                    edited: String::new(),
                    editor: String::new(),
                })
                .collect()),
            p if p.starts_with("folder:") => {
                let uid = p.trim_start_matches("folder:");
                let folders = self.client.folders().await?;
                // Nested folders first, then this folder's own dashboards.
                let mut out: Vec<Node> = gf::folders_under(&folders, uid)
                    .into_iter()
                    .map(folder_node)
                    .collect();
                let mut inside: Vec<Node> = self
                    .dashboards()
                    .await?
                    .iter()
                    .filter(|h| h.folder_uid == uid)
                    .map(dashboard_node)
                    .collect();
                inside.sort_by_key(|n| n.name.to_lowercase());
                out.extend(inside);
                Ok(out)
            }
            _ => Ok(Vec::new()),
        }
    }

    async fn search(&self, query: &str, kinds: &[Kind], offset: usize) -> Result<Found> {
        let want = |k: Kind| kinds.is_empty() || kinds.contains(&k);
        let mut nodes = Vec::new();
        if want(Kind::Dashboard) {
            let hits = self
                .client
                .search(query, Some("dash-db"), SEARCH_PAGE + offset)
                .await?;
            nodes.extend(
                hits.iter()
                    .skip(offset)
                    .take(SEARCH_PAGE)
                    .map(dashboard_node),
            );
        }
        if want(Kind::Folder) {
            let hits = self
                .client
                .search(query, Some("dash-folder"), SEARCH_PAGE + offset)
                .await?;
            nodes.extend(hits.iter().skip(offset).take(SEARCH_PAGE).map(|h| Node {
                kind: Kind::Folder,
                id: format!("folder:{}", h.uid),
                name: h.title.clone(),
                description: String::new(),
                collection: String::new(),
                edited: String::new(),
                editor: String::new(),
            }));
        }
        let more = nodes.len() == SEARCH_PAGE;
        Ok(Found {
            total: offset + nodes.len() + usize::from(more),
            nodes,
        })
    }

    fn item_url(&self, kind: Kind, id: &str) -> String {
        match kind {
            Kind::Dashboard => format!("{}/d/{}", self.web, id),
            Kind::Folder if id == DATASOURCES => format!("{}/connections/datasources", self.web),
            Kind::Folder => match id.strip_prefix("folder:") {
                Some(uid) => format!("{}/dashboards/f/{uid}", self.web),
                None => format!("{}/dashboards", self.web),
            },
            Kind::DataSource => format!(
                "{}/connections/datasources/edit/{}",
                self.web,
                id.strip_prefix("ds:").unwrap_or(id)
            ),
            _ => self.web.clone(),
        }
    }

    async fn dashboard(&self, id: &str) -> Result<Dashboard> {
        let model = self.model(id).await?;
        let sources = self.sources().await?;
        let types: HashMap<String, String> = sources.into_iter().map(|d| (d.uid, d.ty)).collect();
        Ok(self.build(id, &model, &types))
    }

    async fn run_dashcard(
        &self,
        _dashboard: &Dashboard,
        card: &DashCard,
        values: &[(String, String)],
        limit: usize,
    ) -> Result<Table> {
        let Content::Card { card, .. } = &card.content else {
            return Err("That tile is not a query.".into());
        };
        let g = card
            .viz
            .get("grafana")
            .ok_or_else(|| "The panel lost its query.".to_string())?;
        let ds_uid = g
            .pointer("/datasource/uid")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let ds_type = g
            .pointer("/datasource/type")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let panel_type = s(g, "type");
        let targets: Vec<Value> = g
            .get("targets")
            .and_then(Value::as_array)
            .map(|a| a.iter().map(|t| substitute_json(t, values)).collect())
            .unwrap_or_default();
        if targets.is_empty() {
            return Err("This panel has no query.".into());
        }
        let (from, to) = bounds(values);
        let interval = ((to - from) / 500).max(1) as u64;
        let frames = self
            .client
            .query(
                &ds_uid,
                &ds_type,
                targets,
                Window {
                    from,
                    to,
                    max_points: 500,
                    interval_ms: interval,
                },
            )
            .await?;
        Ok(panel_table(&frames, &panel_type, limit))
    }

    async fn filter_values(&self, dashboard: &str, param: &str) -> Result<Vec<String>> {
        if param == TIME {
            let mut out: Vec<String> = RANGES.iter().map(|(name, _)| (*name).to_string()).collect();
            out.push(ABSOLUTE.to_string());
            return Ok(out);
        }
        let model = self.model(dashboard).await?;
        let Some(list) = model.pointer("/templating/list").and_then(Value::as_array) else {
            return Ok(Vec::new());
        };
        let Some(v) = list.iter().find(|v| s(v, "name") == param) else {
            return Ok(Vec::new());
        };
        let mut out: Vec<String> = Vec::new();
        if let Some(opts) = v.get("options").and_then(Value::as_array) {
            for o in opts {
                let t = s(o, "text");
                if !t.is_empty() && !out.contains(&t) {
                    out.push(t);
                }
            }
        }
        if out.is_empty() {
            // A custom variable keeps its choices in its query.
            let ty = s(v, "type");
            if ty == "custom" || ty == "interval" {
                let q = s(v, "query");
                for t in q.split(',') {
                    let t = t.trim();
                    if !t.is_empty() && !out.contains(&t.to_string()) {
                        out.push(t.to_string());
                    }
                }
            }
        }
        Ok(out)
    }

    fn web_url(&self) -> String {
        self.web.clone()
    }

    async fn disconnect(&self) {}

    async fn panel_picture(
        &self,
        tile: &DashCard,
        values: &[(String, String)],
        width: u32,
    ) -> Result<Vec<u8>> {
        let Content::Card { card, .. } = &tile.content else {
            return Err("That tile is not a panel.".into());
        };
        let Some(g) = card.viz.get("grafana") else {
            return Err(crate::provider::NOT_OFFERED.into());
        };
        let uid = s(g, "uid");
        let panel = g
            .get("panel")
            .and_then(Value::as_i64)
            .ok_or("That panel has no number.")?;
        let (from, to) = bounds(values);
        self.client
            .render_png(&uid, panel, from, to, width.max(320), values)
            .await
    }

    async fn explore(
        &self,
        datasource: &str,
        query: &str,
        from: i64,
        to: i64,
        limit: usize,
    ) -> Result<Table> {
        let uid = datasource.strip_prefix("ds:").unwrap_or(datasource);
        let ty = self
            .sources()
            .await?
            .into_iter()
            .find(|d| d.uid == uid)
            .map(|d| d.ty)
            .ok_or_else(|| "That data source is no longer on the server.".to_string())?;
        let q = match ty.as_str() {
            "loki" => json!({
                "expr": query, "queryType": "range", "direction": "backward",
                "maxLines": limit.max(1),
            }),
            _ => json!({ "query": query }),
        };
        let frames = self
            .client
            .query(
                uid,
                &ty,
                vec![q],
                Window {
                    from,
                    to,
                    max_points: 500,
                    interval_ms: 1000,
                },
            )
            .await?;
        let logs = frames.iter().any(|f| {
            f.fields
                .iter()
                .any(|x| x.name == "Line" || x.name == "labels")
        });
        Ok(if logs {
            logs_table(&frames, limit)
        } else {
            wide_table(&frames, limit)
        })
    }
}

/// A folder as the tree shows it.
fn folder_node(f: &gf::Folder) -> Node {
    Node {
        kind: Kind::Folder,
        id: format!("folder:{}", f.uid),
        name: f.title.clone(),
        description: String::new(),
        collection: String::new(),
        edited: String::new(),
        editor: String::new(),
    }
}

fn dashboard_node(h: &gf::Hit) -> Node {
    Node {
        kind: Kind::Dashboard,
        id: h.uid.clone(),
        name: h.title.clone(),
        description: if h.tags.is_empty() {
            String::new()
        } else {
            h.tags.join(", ")
        },
        collection: h.folder_title.clone(),
        edited: String::new(),
        editor: String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model() -> Value {
        json!({
            "title": "HyperStack Overview",
            "description": "the bench",
            "time": { "from": "now-1h", "to": "now" },
            "templating": { "list": [
                { "name": "series", "label": "Series", "type": "custom",
                  "current": { "text": "orders" },
                  "options": [{ "text": "orders" }, { "text": "payments" }] },
                { "name": "hidden", "type": "custom", "hide": 2, "current": { "text": "x" } }
            ]},
            "panels": [
                { "id": 1, "type": "row", "title": "row", "gridPos": { "x": 0, "y": 0, "w": 24, "h": 1 },
                  "panels": [
                    { "id": 2, "type": "timeseries", "title": "Requests ($series)",
                      "gridPos": { "x": 0, "y": 1, "w": 12, "h": 8 },
                      "datasource": { "type": "prometheus", "uid": "p1" },
                      "targets": [{ "refId": "A", "expr": "rate($series[5m])" }] },
                    { "id": 3, "type": "gauge", "title": "CPU",
                      "gridPos": { "x": 12, "y": 1, "w": 4, "h": 4 },
                      "datasource": { "type": "testdata", "uid": "testdata" },
                      "fieldConfig": { "defaults": { "max": 100 } },
                      "targets": [{ "refId": "A", "scenarioId": "random_walk" }] }
                  ]},
                { "id": 4, "type": "heatmap", "title": "Latency",
                  "gridPos": { "x": 16, "y": 1, "w": 8, "h": 7 } },
                { "id": 5, "type": "text", "title": "",
                  "gridPos": { "x": 0, "y": 9, "w": 24, "h": 3 },
                  "options": { "content": "**hello**" } }
            ]
        })
    }

    fn provider() -> Grafana {
        Grafana {
            client: gf::Grafana::new(gf::GrafanaConfig {
                url: "http://127.0.0.1:3130".into(),
                auth: hs_core::service_auth::Auth::None,
                org_id: String::new(),
                tls: hs_core::service_http::Tls::default(),
                timeout: std::time::Duration::from_secs(5),
            })
            .expect("client"),
            web: "http://127.0.0.1:3130".into(),
            models: Mutex::new(HashMap::new()),
            sources: Mutex::new(None),
        }
    }

    /// A numeric time cell (epoch milliseconds) reads as a date; a string
    /// one is left as it came.
    #[test]
    fn an_epoch_time_cell_is_read_as_a_date() {
        assert_eq!(
            time_cell(&json!(1_795_860_000_000i64)),
            json!("2026-11-28T10:00:00Z")
        );
        assert_eq!(
            time_cell(&json!("2026-11-28T10:00:00Z")),
            json!("2026-11-28T10:00:00Z")
        );
    }

    #[test]
    fn a_dashboard_is_its_params_and_panels_on_the_grid() {
        let p = provider();
        let d = p.build("hs-overview", &model(), &HashMap::new());
        assert_eq!(d.name, "HyperStack Overview");
        assert_eq!(
            d.params.len(),
            4,
            "the time range, its two absolute ends, the shown variable"
        );
        assert_eq!(
            (d.params[0].id.as_str(), d.params[0].default.as_str()),
            (TIME, "Last 1 hour")
        );
        assert_eq!(d.params[0].ty, TIME_TYPE);
        assert_eq!(
            (d.params[1].id.as_str(), d.params[1].ty.as_str()),
            (FROM, ABSOLUTE_TYPE)
        );
        assert_eq!(
            (d.params[2].id.as_str(), d.params[2].ty.as_str()),
            (TO, ABSOLUTE_TYPE)
        );
        assert_eq!(
            (d.params[3].id.as_str(), d.params[3].name.as_str()),
            ("series", "Series")
        );
        assert_eq!(d.cards.len(), 4, "two panels in the row, a heatmap, a text");
        let first = &d.cards[0];
        // Eight Grafana rows are four of this grid's (30 px against 56).
        assert_eq!(
            (first.row, first.col, first.size_x, first.size_y),
            (1, 0, 12, 4)
        );
        let Content::Card { card, .. } = &first.content else {
            panic!("a card");
        };
        assert_eq!(card.display, "line");
        assert_eq!(card.kind, Kind::Dashboard, "a panel opens no question");
        assert_eq!(
            card.viz
                .pointer("/grafana/datasource/uid")
                .and_then(Value::as_str),
            Some("p1")
        );
        let Content::Card { card: gauge, .. } = &d.cards[1].content else {
            panic!("a gauge");
        };
        assert_eq!(gauge.display, "progress");
        assert_eq!(gauge.viz.get("progress.goal").and_then(number), Some(100.0));
        assert!(matches!(d.cards[2].content, Content::Link { .. }));
        assert!(matches!(
            d.cards[3].content,
            Content::Text { heading: false, .. }
        ));
    }

    #[test]
    fn a_template_variable_is_substituted_in_the_longest_form_first() {
        let values = vec![
            ("series".to_string(), "orders".to_string()),
            ("seriesName".to_string(), "shipping".to_string()),
        ];
        assert_eq!(
            substitute("rate($series[5m]) and $seriesName", &values),
            "rate(orders[5m]) and shipping"
        );
        let braced = ["$", "{", "series", "}"].concat();
        assert_eq!(
            substitute(&format!("{braced} then $series"), &values),
            "orders then orders"
        );
        let q = json!({ "expr": "{app=\"$series\"}", "n": 3 });
        assert_eq!(
            substitute_json(&q, &values)["expr"],
            json!("{app=\"orders\"}")
        );
        assert_eq!(substitute_json(&q, &values)["n"], json!(3));
    }

    #[test]
    fn the_ranges_are_grafanas_own_and_the_default_is_six_hours() {
        assert_eq!(range_of("now-1h"), "Last 1 hour");
        assert_eq!(range_of("now-30d"), "Last 30 days");
        assert_eq!(range_of("now-2h"), DEFAULT_RANGE);
        let (from, to) = range_bounds("Last 1 hour");
        assert_eq!(to - from, 60 * 60 * 1000);
        let (from, to) = range_bounds("nonsense");
        assert_eq!(to - from, 6 * 60 * 60 * 1000);
    }

    #[test]
    fn a_version_major_decides_the_support_chip() {
        assert_eq!(support_for(Some(8)), Support::TooOld);
        assert_eq!(support_for(Some(9)), Support::Supported);
        assert_eq!(support_for(Some(11)), Support::Supported);
        assert_eq!(support_for(Some(12)), Support::Newer);
        assert_eq!(support_for(None), Support::Unknown);
    }

    #[test]
    fn an_absolute_range_is_read_from_its_two_fields() {
        let v = |k: &str, val: &str| (k.to_string(), val.to_string());
        let values = vec![
            v(TIME, ABSOLUTE),
            v(FROM, "2026-11-01T00:00:00Z"),
            v(TO, "2026-11-02"),
        ];
        let (from, to) = bounds(&values);
        assert_eq!(to - from, 86_400_000, "one day");
        assert_eq!(parse_time("2026-11-01T00:00:00Z"), parse_time("2026-11-01"));
        assert_eq!(
            parse_time("2026-11-01 06:30"),
            parse_time("2026-11-01T06:30:00Z")
        );
        assert_eq!(parse_time(""), None);
        assert_eq!(parse_time("yesterday"), None);
        // One end missing: the relative range answers.
        let (a, b) = bounds(&values[..2]);
        assert!(b - a > 3_600_000, "the last 6 hours");
        // Garbage absolute ends fall back too.
        let bad = vec![v(TIME, ABSOLUTE), v(FROM, "x"), v(TO, "y")];
        assert_eq!(bounds(&bad), range_bounds("Last 6 hours"));
    }

    fn frame(fields: Value, values: Value) -> Frame {
        gf::parse_frame(&json!({
            "schema": { "fields": fields },
            "data": { "values": values }
        }))
        .expect("a frame")
    }

    #[test]
    fn a_logs_panel_has_the_time_the_level_and_the_line() {
        let f = frame(
            json!([
                { "name": "labels", "type": "other" },
                { "name": "Time", "type": "time" },
                { "name": "Line", "type": "string" }
            ]),
            json!([
                [{ "level": "error", "app": "orders" }],
                ["2026-11-28T10:00:00Z"],
                ["ERROR order 12 failed"]
            ]),
        );
        let t = panel_table(&[f], "logs", 10);
        assert_eq!(
            t.columns
                .iter()
                .map(|c| c.title.as_str())
                .collect::<Vec<_>>(),
            ["Time", "Level", "Line"]
        );
        assert_eq!(t.rows.len(), 1);
        assert_eq!(t.rows[0][1], json!("error"));
        assert_eq!(t.rows[0][2], json!("ERROR order 12 failed"));
    }

    #[test]
    fn a_time_series_panel_is_a_wide_table_the_chart_code_can_plot() {
        let a = frame(
            json!([
                { "name": "Time", "type": "time" },
                { "name": "value", "type": "number" }
            ]),
            json!([["2026-11-28T10:00:00Z", "2026-11-28T10:01:00Z"], [1, 2]]),
        );
        let b = frame(
            json!([
                { "name": "Time", "type": "time" },
                { "name": "value", "type": "number" }
            ]),
            json!([["2026-11-28T10:00:00Z", "2026-11-28T10:01:00Z"], [3, 4]]),
        );
        let t = panel_table(&[a, b], "timeseries", 10);
        assert_eq!(t.columns.len(), 3, "Time then one column per frame");
        assert_eq!(t.columns[0].kind, ColumnKind::Time);
        assert_eq!(
            t.rows[1],
            vec![json!("2026-11-28T10:01:00Z"), json!(2), json!(4)]
        );
    }

    #[test]
    fn a_barchart_csv_keeps_its_category_and_its_columns() {
        let f = frame(
            json!([
                { "name": "day", "type": "string" },
                { "name": "orders", "type": "number" },
                { "name": "returns", "type": "number" }
            ]),
            json!([["Mon", "Tue"], [120, 98], [8, 5]]),
        );
        let t = panel_table(&[f], "barchart", 10);
        assert_eq!(
            t.columns
                .iter()
                .map(|c| c.title.as_str())
                .collect::<Vec<_>>(),
            ["day", "orders", "returns"]
        );
        assert_eq!(t.rows[0], vec![json!("Mon"), json!(120), json!(8)]);
    }

    #[test]
    fn a_bar_gauge_has_a_row_per_series_and_a_stat_its_last_value() {
        let f = frame(
            json!([
                { "name": "Time", "type": "time" },
                { "name": "orders", "type": "number" },
                { "name": "payments", "type": "number" }
            ]),
            json!([["t0", "t1"], [1, 7], [2, 9]]),
        );
        let bars = panel_table(std::slice::from_ref(&f), "bargauge", 10);
        assert_eq!(bars.rows.len(), 2);
        assert_eq!(bars.rows[0], vec![json!("orders"), json!(7.0)]);
        assert_eq!(bars.rows[1], vec![json!("payments"), json!(9.0)]);
        let stat = panel_table(std::slice::from_ref(&f), "stat", 10);
        assert_eq!(stat.columns.len(), 1);
        assert_eq!(stat.rows, vec![vec![json!(7.0)]]);
    }

    #[test]
    fn a_pie_has_a_slice_per_category() {
        let f = frame(
            json!([
                { "name": "category", "type": "string" },
                { "name": "share", "type": "number" }
            ]),
            json!([["Widget", "Gadget"], [42, 31]]),
        );
        let t = panel_table(&[f], "piechart", 10);
        assert_eq!(t.rows.len(), 2);
        assert_eq!(t.rows[1], vec![json!("Gadget"), json!(31.0)]);
    }

    /// Grafana's 30 px grid row is scaled to this dashboard's 56 px row,
    /// position and height together, so a lower panel still starts where
    /// the one above it ends and a one-row panel is one row.
    #[test]
    fn a_panels_grid_row_is_scaled_to_this_boards() {
        let model = json!({
            "title": "stacked",
            "panels": [
                { "id": 1, "type": "timeseries", "title": "top",
                  "gridPos": { "x": 0, "y": 0, "w": 12, "h": 8 }, "targets": [] },
                { "id": 2, "type": "timeseries", "title": "below",
                  "gridPos": { "x": 0, "y": 8, "w": 12, "h": 4 }, "targets": [] },
                { "id": 3, "type": "stat", "title": "small",
                  "gridPos": { "x": 12, "y": 0, "w": 4, "h": 1 }, "targets": [] }
            ]
        });
        let d = provider().build("stacked", &model, &HashMap::new());
        let (top, below, small) = (&d.cards[0], &d.cards[1], &d.cards[2]);
        assert_eq!((top.row, top.size_y), (0, 4));
        assert_eq!((below.row, below.size_y), (4, 2));
        assert_eq!(top.row + top.size_y, below.row, "the two panels still meet");
        assert_eq!((small.row, small.size_y), (0, 1), "never less than one row");
    }

    #[test]
    fn a_panel_type_this_tab_does_not_draw_has_no_display() {
        assert_eq!(display_of("heatmap"), None);
        assert_eq!(display_of("nodeGraph"), None);
        assert_eq!(display_of("timeseries"), Some("line"));
        assert_eq!(display_of("bargauge"), Some("row"));
    }

    #[test]
    fn the_tree_urls_are_the_servers_own_pages() {
        let p = provider();
        assert_eq!(
            p.item_url(Kind::Dashboard, "hs-overview"),
            "http://127.0.0.1:3130/d/hs-overview"
        );
        assert_eq!(
            p.item_url(Kind::Folder, "folder:ops"),
            "http://127.0.0.1:3130/dashboards/f/ops"
        );
        assert_eq!(
            p.item_url(Kind::Folder, DATASOURCES),
            "http://127.0.0.1:3130/connections/datasources"
        );
        assert_eq!(
            p.item_url(Kind::DataSource, "ds:loki"),
            "http://127.0.0.1:3130/connections/datasources/edit/loki"
        );
    }
}
