//! The collection runner (docs/tools/api-client.md §9): every request of a
//! collection or folder, in order, each through the same path as Send
//! ([`crate::plan`]), with what one request's scripts set carried to the
//! next. A run changes nothing in the workspace but its report.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use hs_core::Services;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
pub use tokio_util::sync::CancellationToken;

use crate::model::{Collection, Globals, Item, PackageLibrary};
use crate::plan::{self, Plan};
use crate::send;

/// How much of a response's body a row keeps for the tab.
const BODY_KEPT: usize = 64 * 1024;

/// The most a run goes through its list.
pub const MAX_ITERATIONS: u32 = 1000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Options {
    pub iterations: u32,
    pub delay_ms: u64,
    pub stop_on_failure: bool,
    /// Send requests that write while the active environment is protected.
    pub allow_protected: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            iterations: 1,
            delay_ms: 0,
            stop_on_failure: false,
            allow_protected: false,
        }
    }
}

/// One iteration's variables, in the data file's column order.
pub type DataRow = Vec<(String, String)>;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Test {
    pub name: String,
    pub passed: bool,
    pub message: String,
}

/// What a row keeps of its response for the tab. Never saved.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Detail {
    pub logs: Vec<String>,
    pub headers: Vec<(String, String)>,
    pub body: String,
    /// The body was longer than what is kept.
    pub body_cut: bool,
}

/// One request of a run.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Row {
    /// Counted from 1.
    pub iteration: u32,
    pub name: String,
    /// The folders above the request, "Orders / Write"; empty at the
    /// collection's top.
    pub folder: String,
    pub method: String,
    pub url: String,
    /// 0 when no response came.
    pub status: u16,
    pub status_text: String,
    pub millis: u64,
    pub size: u64,
    pub tests: Vec<Test>,
    /// Why the request was not sent, or what its script threw.
    pub error: String,
    /// Not sent, because it writes and the environment is protected.
    pub skipped: bool,
    #[serde(skip)]
    pub detail: Detail,
}

impl Row {
    pub fn failed(&self) -> bool {
        !self.skipped && (!self.error.is_empty() || self.tests.iter().any(|t| !t.passed))
    }

    pub fn tests_passed(&self) -> usize {
        self.tests.iter().filter(|t| t.passed).count()
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Totals {
    pub requests: usize,
    pub failed: usize,
    pub skipped: usize,
    pub tests: usize,
    pub tests_failed: usize,
    /// The requests' own times added up.
    pub millis: u64,
}

impl Totals {
    pub fn of(rows: &[Row]) -> Self {
        let mut t = Totals::default();
        for r in rows {
            t.requests += 1;
            t.failed += usize::from(r.failed());
            t.skipped += usize::from(r.skipped);
            t.tests += r.tests.len();
            t.tests_failed += r.tests.iter().filter(|x| !x.passed).count();
            t.millis += r.millis;
        }
        t
    }
}

/// A finished run as it is saved under the workspace's `reports/`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Report {
    pub schema: u32,
    pub collection_id: String,
    pub collection: String,
    /// The folder that ran, by name; empty for the whole collection.
    pub folder: String,
    pub environment: String,
    /// `YYYY-MM-DD HH:MM:SS`, local time.
    pub started: String,
    /// From Run to the last result.
    pub millis: u64,
    pub options: Options,
    /// The data file's name, when one was used.
    pub data_file: String,
    pub cancelled: bool,
    pub rows: Vec<Row>,
}

/// What a run needs, owned, so it runs off the UI thread.
pub struct Input {
    pub collection: Collection,
    /// The folder to run, by id; `None` for the whole collection.
    pub folder: Option<String>,
    pub libraries: Vec<PackageLibrary>,
    pub globals: Globals,
    pub options: Options,
    pub data: Vec<DataRow>,
    pub data_file: String,
}

/// A run as the tab sees it while it is under way.
#[derive(Debug, Default)]
pub struct Live {
    pub rows: Vec<Row>,
    /// Requests the run will make if nothing stops it.
    pub total: usize,
    /// The finished run, and where its report was written or why not.
    pub done: Option<(Report, Result<PathBuf, String>)>,
}

pub type Shared = Arc<Mutex<Live>>;

/// The ids of the requests under `folder` (the whole collection for
/// `None`), in the sidebar's order, a folder's own before what follows it.
pub fn request_ids(c: &Collection, folder: Option<&str>) -> Vec<String> {
    fn walk(items: &[Item], out: &mut Vec<String>) {
        for it in items {
            match it {
                Item::Request(r) => out.push(r.id.clone()),
                Item::Folder(f) => walk(&f.items, out),
            }
        }
    }
    fn folder_items<'a>(items: &'a [Item], id: &str) -> Option<&'a [Item]> {
        items.iter().find_map(|it| match it {
            Item::Folder(f) if f.id == id => Some(f.items.as_slice()),
            Item::Folder(f) => folder_items(&f.items, id),
            Item::Request(_) => None,
        })
    }
    let mut out = Vec::new();
    match folder {
        None => walk(&c.items, &mut out),
        Some(id) => {
            if let Some(items) = folder_items(&c.items, id) {
                walk(items, &mut out);
            }
        }
    }
    out
}

/// The name of the folder with `id`, anywhere in the collection.
pub fn folder_name(c: &Collection, id: &str) -> Option<String> {
    fn find(items: &[Item], id: &str) -> Option<String> {
        items.iter().find_map(|it| match it {
            Item::Folder(f) if f.id == id => Some(f.name.clone()),
            Item::Folder(f) => find(&f.items, id),
            Item::Request(_) => None,
        })
    }
    find(&c.items, id)
}

/// A data file's rows: a CSV with a header row, or a JSON array of
/// objects. Which one is told by the text, not by the file's name.
pub fn parse_data(text: &str) -> Result<Vec<DataRow>, String> {
    let trimmed = text.trim_start_matches('\u{feff}').trim_start();
    if trimmed.starts_with('[') {
        let v: serde_json::Value = serde_json::from_str(trimmed).map_err(|e| e.to_string())?;
        let rows = v.as_array().ok_or("the file is not a JSON array")?;
        return rows
            .iter()
            .enumerate()
            .map(|(i, row)| {
                let o = row
                    .as_object()
                    .ok_or_else(|| format!("row {} is not an object", i + 1))?;
                Ok(o.iter()
                    .map(|(k, v)| {
                        let v = match v {
                            serde_json::Value::String(s) => s.clone(),
                            other => other.to_string(),
                        };
                        (k.clone(), v)
                    })
                    .collect())
            })
            .collect();
    }
    let mut reader = csv::ReaderBuilder::new()
        .flexible(true)
        .trim(csv::Trim::All)
        .from_reader(trimmed.as_bytes());
    let names: Vec<String> = reader
        .headers()
        .map_err(|e| e.to_string())?
        .iter()
        .map(str::to_string)
        .collect();
    let mut rows = Vec::new();
    for rec in reader.records() {
        let rec = rec.map_err(|e| e.to_string())?;
        rows.push(
            names
                .iter()
                .enumerate()
                .filter(|(_, n)| !n.is_empty())
                .map(|(i, n)| (n.clone(), rec.get(i).unwrap_or_default().to_string()))
                .collect(),
        );
    }
    Ok(rows)
}

pub(crate) fn writes(method: &str) -> bool {
    !matches!(
        method.to_ascii_uppercase().as_str(),
        "GET" | "HEAD" | "OPTIONS"
    )
}

/// Run `input` to the end, a cancel or the first failure the options stop
/// at. Each result is pushed to `live` as it arrives and `progress` is told
/// how far the run is, 0 to 1. The report is what ran; saving it is the
/// caller's.
pub async fn run(
    s: &Services,
    input: &Input,
    cancel: &CancellationToken,
    live: &Shared,
    progress: &(dyn Fn(f32) + Send + Sync),
) -> Report {
    let c = &input.collection;
    let opts = &input.options;
    let ids = request_ids(c, input.folder.as_deref());
    let iterations = opts.iterations.clamp(1, MAX_ITERATIONS);
    let total = ids.len() * iterations as usize;
    live.lock().total = total;
    let environment = s
        .environments
        .read()
        .active_env()
        .map(|e| (e.name.clone(), e.protected));
    let protected = environment
        .as_ref()
        .filter(|(_, p)| *p && !opts.allow_protected)
        .map(|(n, _)| n.clone());
    let mut scopes = plan::scopes(&input.globals, Some(c), s);
    let secrets = plan::secret_values(s, c, &scopes);
    let hide = |text: &str| hs_core::secrets::redact(text, &secrets);
    let mut report = Report {
        schema: 1,
        collection_id: c.id.clone(),
        collection: c.name.clone(),
        folder: input
            .folder
            .as_deref()
            .and_then(|id| folder_name(c, id))
            .unwrap_or_default(),
        environment: environment.map(|(n, _)| n).unwrap_or_default(),
        started: chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
        options: opts.clone(),
        data_file: input.data_file.clone(),
        ..Default::default()
    };
    let began = Instant::now();
    let mut done = 0usize;
    'run: for iteration in 0..iterations {
        let data = input
            .data
            .get(iteration as usize)
            .or_else(|| input.data.last());
        for id in &ids {
            if cancel.is_cancelled() {
                report.cancelled = true;
                break 'run;
            }
            if done > 0 && opts.delay_ms > 0 {
                tokio::select! {
                    _ = cancel.cancelled() => {
                        report.cancelled = true;
                        break 'run;
                    }
                    _ = tokio::time::sleep(std::time::Duration::from_millis(opts.delay_ms)) => {}
                }
            }
            let Some((request, folders)) = c.find(id) else {
                continue;
            };
            if let Some(d) = data {
                for (k, v) in d {
                    scopes.local.insert(k.clone(), v.clone());
                }
            }
            let mut row = Row {
                iteration: iteration + 1,
                name: request.name.clone(),
                folder: folders
                    .iter()
                    .map(|f| f.name.as_str())
                    .collect::<Vec<_>>()
                    .join(" / "),
                method: request.method.clone(),
                url: request.url.clone(),
                ..Default::default()
            };
            let plan = Plan {
                request,
                collection: Some(c),
                folders,
                saved: true,
                libraries: &input.libraries,
            };
            let mut logs = Vec::new();
            let mut script_error = None;
            match plan.prepare(s, &mut scopes, &mut logs, &mut script_error) {
                Err(e) => row.error = e,
                Ok((prepared, _)) => {
                    row.method = prepared.method.clone();
                    row.url = prepared.url.clone();
                    if let Some(env) = protected.as_ref().filter(|_| writes(&prepared.method)) {
                        row.skipped = true;
                        row.error = s.i18n.t_args("api-run-skipped", &[("env", env)]);
                    } else {
                        let (post_code, libs) = plan.post_code();
                        let asserts = plan.named_assertions(s, &scopes);
                        let sent = tokio::select! {
                            _ = cancel.cancelled() => {
                                report.cancelled = true;
                                break 'run;
                            }
                            r = send::send_prepared(&prepared, &s.i18n) => r,
                        };
                        match sent {
                            Err(e) => row.error = e,
                            Ok(ex) => {
                                let after = plan::after_response(
                                    &ex,
                                    &prepared,
                                    &request.name,
                                    asserts,
                                    post_code,
                                    libs,
                                    scopes.clone(),
                                )
                                .await;
                                scopes = after.scopes;
                                logs.extend(after.logs);
                                if after.error.is_some() {
                                    script_error = after.error;
                                }
                                row.tests = after
                                    .tests
                                    .into_iter()
                                    .map(|t| Test {
                                        name: hide(&t.name),
                                        passed: t.passed,
                                        message: hide(&t.message),
                                    })
                                    .collect();
                                row.status = ex.status;
                                row.status_text = ex.status_text.clone();
                                row.millis = ex.millis;
                                row.size = ex.body.len() as u64;
                                let kept = &ex.body[..ex.body.len().min(BODY_KEPT)];
                                row.detail.body = hide(&String::from_utf8_lossy(kept));
                                row.detail.body_cut = ex.body.len() > BODY_KEPT;
                                row.detail.headers = ex
                                    .headers
                                    .iter()
                                    .map(|(k, v)| (k.clone(), hide(v)))
                                    .collect();
                            }
                        }
                    }
                }
            }
            if let Some(e) = script_error
                && row.error.is_empty()
            {
                row.error = e;
            }
            row.url = hide(&row.url);
            row.error = hide(&row.error);
            row.detail.logs = logs.iter().map(|l| hide(l)).collect();
            let failed = row.failed();
            live.lock().rows.push(row.clone());
            report.rows.push(row);
            done += 1;
            progress(done as f32 / total.max(1) as f32);
            if failed && opts.stop_on_failure {
                break 'run;
            }
        }
    }
    // The cookies the run was given, stored once for the whole run.
    if let Err(e) = crate::cookies::active(s).0.flush() {
        tracing::warn!("the cookie jar could not be stored: {e}");
    }
    report.millis = began.elapsed().as_millis() as u64;
    report
}

/// Where the reports of a workspace are kept.
pub fn reports_dir(workspace_root: &Path) -> PathBuf {
    workspace_root.join("reports")
}

/// Write `report` under `dir`, named after when it started and its
/// collection, and say where.
pub fn save_report(dir: &Path, report: &Report) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let stamp: String = report
        .started
        .chars()
        .map(|c| if c == ' ' { '-' } else { c })
        .filter(|c| c.is_ascii_digit() || *c == '-')
        .collect();
    let base = format!(
        "api-run-{stamp}-{}",
        hs_core::storage::slug(&report.collection)
    );
    let mut path = dir.join(format!("{base}.json"));
    let mut n = 2;
    while path.exists() {
        path = dir.join(format!("{base}-{n}.json"));
        n += 1;
    }
    hs_core::storage::write_json(&path, report).map_err(|e| e.to_string())?;
    Ok(path)
}

/// A saved report's file and what a list shows of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Past {
    pub path: PathBuf,
    pub started: String,
    pub folder: String,
    pub requests: usize,
    pub failed: usize,
}

/// The saved reports of the collection with `collection_id`, newest first.
/// Reads every report in the folder: call it off the UI thread.
pub fn past_reports(dir: &Path, collection_id: &str) -> Vec<Past> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return out;
    };
    for entry in rd.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with("api-run-") || !name.ends_with(".json") {
            continue;
        }
        if let Ok(r) = hs_core::storage::read_json::<Report>(&path)
            && r.collection_id == collection_id
        {
            let t = Totals::of(&r.rows);
            out.push(Past {
                path,
                started: r.started,
                folder: r.folder,
                requests: t.requests,
                failed: t.failed,
            });
        }
    }
    out.sort_by(|a, b| b.started.cmp(&a.started).then(b.path.cmp(&a.path)));
    out
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The words a report's page is written with, from the locale.
pub struct Words {
    pub title: String,
    pub collection: String,
    pub folder: String,
    pub environment: String,
    pub started: String,
    pub duration: String,
    pub requests: String,
    pub failed: String,
    pub skipped: String,
    pub tests: String,
    pub cancelled: String,
    pub iteration: String,
    pub request: String,
    pub status: String,
    pub time: String,
    pub size: String,
    pub passed: String,
}

impl Report {
    pub fn totals(&self) -> Totals {
        Totals::of(&self.rows)
    }

    /// The report as one self-contained page.
    pub fn html(&self, w: &Words) -> String {
        let t = self.totals();
        let mut h = String::with_capacity(4096 + self.rows.len() * 512);
        h.push_str("<!DOCTYPE html>\n<html><head><meta charset=\"utf-8\">\n<title>");
        h.push_str(&escape(&format!("{} - {}", w.title, self.collection)));
        h.push_str(
            "</title>\n<style>\n\
             body{font:14px/1.45 system-ui,sans-serif;margin:24px;color:#1c1c28}\n\
             h1{font-size:20px;margin:0 0 12px}\n\
             dl{display:grid;grid-template-columns:max-content 1fr;gap:4px 16px;margin:0 0 16px}\n\
             dt{color:#666}dd{margin:0}\n\
             table{border-collapse:collapse;width:100%}\n\
             th,td{text-align:left;padding:6px 10px;border-bottom:1px solid #ddd;vertical-align:top}\n\
             th{background:#efeafc}\n\
             td.n{text-align:right;white-space:nowrap}\n\
             .ok{color:#18794e}.bad{color:#c62828}.skip{color:#8a6d00}\n\
             ul{margin:4px 0 0;padding-left:18px}\n\
             code{font-family:ui-monospace,Consolas,monospace;font-size:12px;word-break:break-all}\n\
             </style></head><body>\n<h1>",
        );
        h.push_str(&escape(&format!("{} - {}", w.title, self.collection)));
        h.push_str("</h1>\n<dl>\n");
        let mut fact = |k: &str, v: String| {
            if !v.is_empty() {
                h.push_str(&format!("<dt>{}</dt><dd>{}</dd>\n", escape(k), escape(&v)));
            }
        };
        fact(&w.collection, self.collection.clone());
        fact(&w.folder, self.folder.clone());
        fact(&w.environment, self.environment.clone());
        fact(&w.started, self.started.clone());
        fact(&w.duration, format!("{} ms", self.millis));
        fact(&w.requests, t.requests.to_string());
        fact(&w.failed, t.failed.to_string());
        fact(&w.skipped, t.skipped.to_string());
        fact(
            &w.tests,
            format!("{} / {}", t.tests - t.tests_failed, t.tests),
        );
        if self.cancelled {
            fact(&w.cancelled, "✓".into());
        }
        h.push_str("</dl>\n<table>\n<tr>");
        for name in [
            &w.iteration,
            &w.request,
            &w.status,
            &w.time,
            &w.size,
            &w.tests,
        ] {
            h.push_str(&format!("<th>{}</th>", escape(name)));
        }
        h.push_str("</tr>\n");
        for r in &self.rows {
            let class = if r.skipped {
                "skip"
            } else if r.failed() {
                "bad"
            } else {
                "ok"
            };
            let status = if r.status == 0 {
                "-".to_string()
            } else {
                format!("{} {}", r.status, r.status_text)
            };
            h.push_str(&format!(
                "<tr><td class=\"n\">{}</td><td><b class=\"{class}\">{} {}</b><br><code>{}</code>",
                r.iteration,
                escape(&r.method),
                escape(&if r.folder.is_empty() {
                    r.name.clone()
                } else {
                    format!("{} / {}", r.folder, r.name)
                }),
                escape(&r.url),
            ));
            if !r.error.is_empty() {
                h.push_str(&format!(
                    "<br><span class=\"{class}\">{}</span>",
                    escape(&r.error)
                ));
            }
            if !r.tests.is_empty() {
                h.push_str("<ul>");
                for x in &r.tests {
                    h.push_str(&format!(
                        "<li class=\"{}\">{}{}</li>",
                        if x.passed { "ok" } else { "bad" },
                        escape(&x.name),
                        if x.message.is_empty() {
                            String::new()
                        } else {
                            format!(" - {}", escape(&x.message))
                        }
                    ));
                }
                h.push_str("</ul>");
            }
            h.push_str(&format!(
                "</td><td class=\"{class}\">{}</td><td class=\"n\">{} ms</td><td class=\"n\">{} B</td><td class=\"n\">{} / {} {}</td></tr>\n",
                escape(&status),
                r.millis,
                r.size,
                r.tests_passed(),
                r.tests.len(),
                escape(&w.passed),
            ));
        }
        h.push_str("</table>\n</body></html>\n");
        h
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Folder, Request};

    fn req(id: &str) -> Item {
        Item::Request(Request {
            id: id.into(),
            name: id.into(),
            ..Default::default()
        })
    }

    fn folder(id: &str, items: Vec<Item>) -> Item {
        Item::Folder(Folder {
            id: id.into(),
            name: format!("Folder {id}"),
            items,
            ..Default::default()
        })
    }

    fn sample() -> Collection {
        Collection {
            id: "c".into(),
            name: "Shop".into(),
            items: vec![
                req("a"),
                folder("f", vec![req("b"), folder("g", vec![req("c")]), req("d")]),
                req("e"),
            ],
            ..Default::default()
        }
    }

    #[test]
    fn requests_run_in_the_sidebars_order_a_folders_own_before_what_follows() {
        let c = sample();
        assert_eq!(request_ids(&c, None), ["a", "b", "c", "d", "e"]);
        assert_eq!(request_ids(&c, Some("f")), ["b", "c", "d"]);
        assert_eq!(request_ids(&c, Some("g")), ["c"]);
        assert!(request_ids(&c, Some("nowhere")).is_empty());
        assert_eq!(folder_name(&c, "g").as_deref(), Some("Folder g"));
    }

    #[test]
    fn a_csv_data_file_gives_each_row_its_header_names() {
        let rows = parse_data("user, city\nada, London\n\"Hopper, G\",\n").unwrap();
        assert_eq!(
            rows,
            vec![
                vec![
                    ("user".into(), "ada".into()),
                    ("city".into(), "London".into())
                ],
                vec![
                    ("user".into(), "Hopper, G".into()),
                    ("city".into(), String::new())
                ],
            ]
        );
    }

    #[test]
    fn a_json_data_file_is_an_array_of_objects() {
        let rows = parse_data(r#"[{"user":"ada","age":36},{"user":"bob","ok":true}]"#).unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows[0].contains(&("age".into(), "36".into())));
        assert!(rows[1].contains(&("ok".into(), "true".into())));
        assert!(parse_data(r#"[1, 2]"#).unwrap_err().contains("row 1"));
        assert!(parse_data(r#"[{"a": }]"#).is_err());
    }

    fn row(status: u16, tests: &[bool], error: &str) -> Row {
        Row {
            iteration: 1,
            name: "Get <Order>".into(),
            method: "GET".into(),
            url: "http://127.0.0.1/o?a=1&b=2".into(),
            status,
            millis: 10,
            size: 5,
            tests: tests
                .iter()
                .map(|p| Test {
                    name: "is ok".into(),
                    passed: *p,
                    message: if *p { String::new() } else { "got 500".into() },
                })
                .collect(),
            error: error.into(),
            ..Default::default()
        }
    }

    #[test]
    fn totals_count_what_failed_and_leave_out_what_was_skipped() {
        let mut skipped = row(0, &[], "the environment is protected");
        skipped.skipped = true;
        let rows = vec![
            row(200, &[true, true], ""),
            row(500, &[true, false], ""),
            row(0, &[], "connection refused"),
            row(200, &[true], "ReferenceError: x is not defined"),
            skipped,
        ];
        let t = Totals::of(&rows);
        assert_eq!(
            (t.requests, t.failed, t.skipped, t.tests, t.tests_failed),
            (5, 3, 1, 5, 1)
        );
        assert_eq!(t.millis, 50);
    }

    #[test]
    fn a_report_is_saved_read_back_and_listed_newest_first() {
        let tmp = tempfile::tempdir().unwrap();
        let mut first = Report {
            schema: 1,
            collection_id: "c".into(),
            collection: "Shop Checks".into(),
            started: "2026-12-26 10:00:00".into(),
            rows: vec![row(200, &[true], ""), row(500, &[false], "")],
            ..Default::default()
        };
        first.rows[0].detail.body = "never saved".into();
        let p1 = save_report(tmp.path(), &first).unwrap();
        assert_eq!(
            p1.file_name().unwrap().to_string_lossy(),
            "api-run-2026-12-26-100000-shop-checks.json"
        );
        // A second run in the same second does not write over the first.
        let p1b = save_report(tmp.path(), &first).unwrap();
        assert_ne!(p1, p1b);
        let mut later = first.clone();
        later.started = "2026-12-26 11:30:00".into();
        save_report(tmp.path(), &later).unwrap();
        let mut other = first.clone();
        other.collection_id = "another".into();
        save_report(tmp.path(), &other).unwrap();

        let text = std::fs::read_to_string(&p1).unwrap();
        assert!(
            !text.contains("never saved"),
            "the body is for the tab only"
        );
        let back: Report = hs_core::storage::read_json(&p1).unwrap();
        assert_eq!(back.rows[1].tests, first.rows[1].tests);

        let past = past_reports(tmp.path(), "c");
        assert_eq!(past.len(), 3);
        assert_eq!(past[0].started, "2026-12-26 11:30:00");
        assert_eq!((past[0].requests, past[0].failed), (2, 1));
    }

    #[test]
    fn the_page_escapes_what_it_is_given() {
        let w = Words {
            title: "Run Report".into(),
            collection: "Collection".into(),
            folder: "Folder".into(),
            environment: "Environment".into(),
            started: "Started".into(),
            duration: "Duration".into(),
            requests: "Requests".into(),
            failed: "Failed".into(),
            skipped: "Skipped".into(),
            tests: "Tests".into(),
            cancelled: "Cancelled".into(),
            iteration: "#".into(),
            request: "Request".into(),
            status: "Status".into(),
            time: "Time".into(),
            size: "Size".into(),
            passed: "passed".into(),
        };
        let r = Report {
            collection: "Shop & <Co>".into(),
            rows: vec![row(500, &[false], "")],
            ..Default::default()
        };
        let page = r.html(&w);
        assert!(page.contains("Shop &amp; &lt;Co&gt;"));
        assert!(page.contains("Get &lt;Order&gt;"));
        assert!(page.contains("o?a=1&amp;b=2"));
        assert!(page.contains("got 500"));
        assert!(!page.contains("<Order>"));
    }
}
