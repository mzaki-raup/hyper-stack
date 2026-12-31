//! The tab (docs/tools/logs.md §3): a sidebar of saved sources and filter
//! presets, a header with the source and its follow state, a row of filter
//! chips, the virtualised record list, a status line and a record detail
//! pane. Everything the list shows comes from [`crate::engine::Shared`].

use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering};

use hs_core::Services;
use hs_core::tool::{
    Accept, Action, CommandDescriptor, OpenRequest, SavedItem, SavedReader, ToastLevel, Tool,
    ToolCategory, ToolContext, ToolDescriptor, ToolFactory,
};
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::loglevel::colour as level_colour;
use hs_ui::theme::Theme;
use hs_ui::tip::TipExt;
use parking_lot::Mutex;
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::engine::{self, Runner, Shared, Status};
use crate::filter::{Chip, ChipKind, Filter, Highlight, Highlights, Preset};
use crate::parse::{Format, Level, Record};
use crate::source::{SavedSource, SourceSpec};

pub static DESCRIPTOR: ToolDescriptor = ToolDescriptor {
    id: "logs",
    title_key: "tool-logs",
    icon: ph::SCROLL,
    category: ToolCategory::Infra,
    accepts: &[Accept::LocalFile, Accept::Text],
};

/// The MIME a source spec travels under between tabs (sidebar → new tab).
pub const SPEC_MIME: &str = "application/x-hyperstack-log-source+json";
/// Ask an **already open** Logs tab to scroll to a record by its line
/// number. The body is that number. A `File` request would reopen the
/// source and lose the place, which is not what jumping from the
/// Problems dock tab means (docs/tools/logs.md §15.2).
pub const GOTO_MIME: &str = "application/x-hyperstack-log-goto";

pub struct LogsFactory;

impl ToolFactory for LogsFactory {
    fn descriptor(&self) -> &ToolDescriptor {
        &DESCRIPTOR
    }
    fn create(&self, services: &Services, restore: Option<serde_json::Value>) -> Box<dyn Tool> {
        let state: State = restore
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        let mut t = LogsTool::new(services, state);
        if t.state.spec.is_some() {
            t.start(services);
        }
        Box::new(t)
    }
    /// The saved sources; one opens as its sidebar row opens it.
    fn saved_items(&self, s: &Services) -> Option<SavedReader> {
        let dir = s.workspace.read().root().join("logs");
        let tool = s.t(DESCRIPTOR.title_key);
        Some(Box::new(move || {
            SavedSource::load_all(&dir)
                .iter()
                .filter_map(|src| {
                    Some(SavedItem {
                        title: src.name.clone(),
                        subtitle: tool.clone(),
                        icon: saved_icon(src),
                        like: "source.log",
                        request: source_request(src)?,
                    })
                })
                .collect()
        }))
    }
}

/// What the workspace restores. Never a secret.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub spec: Option<SourceSpec>,
    pub format: Format,
    pub tail_lines: u32,
    pub chips: Vec<Chip>,
    pub follow: bool,
    /// Columns for structured formats; empty = time, level, message.
    pub pinned: Vec<String>,
    /// Pasted text, for a text source.
    pub text: Option<String>,
    pub highlights: Vec<Highlight>,
    /// (line number, note).
    pub bookmarks: Vec<(u64, String)>,
    pub local_time: bool,
    pub detail_open: bool,
    /// The saved log this tab was opened from, so the strip says the name
    /// the user gave it rather than the file's (owner's request,
    /// 2026-10-23). Empty for a tab opened from a path or a paste.
    #[serde(default)]
    pub saved_name: String,
    /// `saved_name` names a saved investigation rather than a saved
    /// source, so deleting the one does not close the other's tabs
    /// (BUG-0139).
    #[serde(default)]
    pub saved_view: bool,
    /// Mask secrets on the way out of the tab (docs/tools/logs.md §15.4).
    /// On by default, and what is on screen matches what would leave.
    #[serde(default = "yes")]
    pub mask: bool,
    /// Show the time strip above the list (§10, §15.6). On by default:
    /// it is how a large window is navigated, not decoration.
    #[serde(default = "yes")]
    pub chart_open: bool,
    /// Fold consecutive repeats into one row with a count (§15.5). Off by
    /// default: a log read in order is what people expect to see first.
    #[serde(default)]
    pub collapse: bool,
    /// The folder column of an HTTP server source is shown (§22).
    #[serde(default = "yes")]
    pub browse_open: bool,
}

fn yes() -> bool {
    true
}

impl Default for State {
    fn default() -> Self {
        Self {
            spec: None,
            format: Format::Auto,
            tail_lines: 2000,
            chips: Vec::new(),
            follow: true,
            pinned: Vec::new(),
            text: None,
            highlights: default_highlights(),
            bookmarks: Vec::new(),
            local_time: true,
            detail_open: true,
            saved_name: String::new(),
            saved_view: false,
            mask: true,
            chart_open: true,
            collapse: false,
            browse_open: true,
        }
    }
}

fn default_highlights() -> Vec<Highlight> {
    vec![Highlight {
        pattern: r"duration:\s*\d{3,}(?:\.\d+)?\s*ms".into(),
        colour: [0xfb, 0x92, 0x3c],
        bold: true,
        enabled: true,
        ..Default::default()
    }]
}

/// The Add Source form, which doubles as Edit Source: the fields are the
/// same ones, and `editing` carries the name the source had so the old
/// file can be removed when it is renamed (owner's request, 2026-10-23).
struct AddSource {
    kind: usize,
    name: String,
    path: String,
    conn_id: String,
    command: String,
    format: Format,
    tail_lines: u32,
    pasted: String,
    /// journald: the unit (empty for the whole journal).
    unit: String,
    /// Windows Event Log: the log name.
    log_name: String,
    save: bool,
    /// The saved source being edited, by the name it had.
    editing: Option<String>,
    /// Its place in the list, kept across an edit.
    order: u32,
    /// Grafana: the data source's uid and type, the query and Follow.
    datasource: String,
    datasource_type: String,
    query: String,
    follow: bool,
    follow_secs: u32,
    /// The data sources read for the chosen connection.
    grafana: Arc<Mutex<GrafanaForm>>,
    /// HTTP server: the URL as typed, what it is saved as, and what Test
    /// Connection found there.
    url: String,
    http_typed: HttpTyped,
    http_test: Arc<Mutex<HttpTest>>,
    /// Elasticsearch: the index pattern and the time field (the query and
    /// Follow are the fields above), and what was read for the form.
    index: String,
    time_field: String,
    elastic: Arc<Mutex<ElasticForm>>,
}

impl Default for AddSource {
    fn default() -> Self {
        Self {
            kind: 0,
            name: String::new(),
            path: String::new(),
            conn_id: String::new(),
            command: String::new(),
            format: Format::Auto,
            tail_lines: 0,
            pasted: String::new(),
            unit: String::new(),
            log_name: String::new(),
            save: false,
            editing: None,
            order: 0,
            datasource: String::new(),
            datasource_type: String::new(),
            query: String::new(),
            follow: true,
            follow_secs: 5,
            grafana: Arc::new(Mutex::new(GrafanaForm::default())),
            url: String::new(),
            http_typed: HttpTyped::default(),
            http_test: Arc::new(Mutex::new(HttpTest::default())),
            index: String::new(),
            time_field: crate::elastic::DEFAULT_TIME_FIELD.to_string(),
            elastic: Arc::new(Mutex::new(ElasticForm::default())),
        }
    }
}

/// The form's URL read once per change, not once per frame: the folder
/// and file it is saved as (or why it cannot be), and the host and port
/// the name hint shows.
struct HttpTyped {
    for_url: String,
    target: Result<(String, String), crate::http::UrlError>,
    host: String,
}

impl Default for HttpTyped {
    fn default() -> Self {
        Self {
            for_url: String::new(),
            target: Err(crate::http::UrlError::Invalid),
            host: String::new(),
        }
    }
}

/// What Test Connection found at the form's URL.
#[derive(Default)]
struct HttpTest {
    busy: bool,
    answer: Option<Result<crate::http::TestAnswer, String>>,
    /// Which URL the form holds, counted: an answer is kept only when it
    /// was asked of the URL still there.
    asked: u64,
}

/// A Load Older read in flight. Dropping it stops the read: when the tab
/// closes, and when the tab starts reading something else.
struct OlderRead(Arc<AtomicBool>);

impl Drop for OlderRead {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Ask for the URL's headers on the runtime; the form shows the answer.
fn start_http_test(test: &Arc<Mutex<HttpTest>>, s: &Services, target: &(String, String)) {
    let Ok(url) = crate::http::file_url(&target.0, &target.1) else {
        return;
    };
    let asked = {
        let mut t = test.lock();
        t.busy = true;
        t.answer = None;
        t.asked
    };
    let slot = test.clone();
    let waker = s.runtime.waker();
    s.runtime.spawn(async move {
        let out = crate::http::test(&url).await;
        let mut t = slot.lock();
        // The URL was edited while this was on its way: not its answer.
        if t.asked == asked {
            t.busy = false;
            t.answer = Some(out);
        }
        drop(t);
        waker.request_repaint();
    });
}

/// What answered, in a sentence: a page that can be browsed, or a file
/// with its size, when it changed and whether byte ranges are served.
fn http_test_sentence(s: &Services, answer: &Result<crate::http::TestAnswer, String>) -> String {
    use crate::http::TestAnswer;
    match answer {
        Ok(TestAnswer::Page) => s.t("logs-http-test-page"),
        Ok(TestAnswer::File {
            size,
            modified,
            ranges,
        }) => {
            let unknown = s.t("logs-http-unknown");
            let size = size.map(human_bytes).unwrap_or_else(|| unknown.clone());
            let changed = if modified.is_empty() {
                unknown
            } else {
                modified.clone()
            };
            format!(
                "{} {}",
                s.i18n.t_args(
                    "logs-http-test-file",
                    &[("size", &size), ("changed", &changed)]
                ),
                s.t(if *ranges {
                    "logs-http-test-ranges"
                } else {
                    "logs-http-test-no-ranges"
                })
            )
        }
        Ok(TestAnswer::Refused(why)) | Err(why) => hs_core::fmt::sentence(why),
    }
}

/// One Grafana data source as the form lists it: uid, name, type.
type DataSourceRow = (String, String, String);

/// What the Add Source form knows about one Grafana connection's data
/// sources: read once per connection, on the runtime.
#[derive(Default)]
struct GrafanaForm {
    loaded_for: String,
    busy: bool,
    /// Each data source, or why they could not be read.
    state: Option<Result<Vec<DataSourceRow>, String>>,
}

/// Read the chosen connection's data sources once, if they have not been.
fn ensure_grafana_sources(form: &Arc<Mutex<GrafanaForm>>, s: &Services, conn_id: &str) {
    if conn_id.is_empty() {
        return;
    }
    {
        let mut g = form.lock();
        if g.loaded_for == conn_id || g.busy {
            return;
        }
        g.loaded_for = conn_id.to_string();
        g.busy = true;
        g.state = None;
    }
    // The profile and the vault are read here, on the UI thread.
    let client = crate::grafana::client(s, conn_id);
    let f = form.clone();
    let waker = s.runtime.waker();
    s.runtime.spawn(async move {
        let result = match client {
            Ok(c) => c.datasources().await.map(|list| {
                list.into_iter()
                    .map(|d| (d.uid, d.name, d.ty))
                    .collect::<Vec<_>>()
            }),
            Err(e) => Err(e),
        };
        let mut g = f.lock();
        g.busy = false;
        g.state = Some(result);
        drop(g);
        waker.request_repaint();
    });
}

/// What the Add Source form knows about one Elasticsearch connection: its
/// indices, read once per connection; the date fields of the pattern in
/// the form, read once per pattern; and what Test Connection found.
#[derive(Default)]
struct ElasticForm {
    /// The connection the indices were read for.
    loaded_for: String,
    busy: bool,
    /// The open indices' names, or why they could not be read.
    indices: Option<Result<Arc<Vec<String>>, String>>,
    /// The connection and the pattern the date fields were read for.
    fields_for: (String, String),
    fields: Arc<Vec<String>>,
    testing: bool,
    /// What Test Connection counted, or why it could not.
    test: Option<Result<crate::elastic::Count, String>>,
    /// Which source the form holds, counted: a test's answer is kept only
    /// when it was asked of the source still there.
    asked: u64,
}

impl ElasticForm {
    /// The form's source changed: what was tested is another one.
    fn forget_test(&mut self) {
        self.asked += 1;
        self.testing = false;
        self.test = None;
    }
}

/// Read the chosen connection's indices once, if they have not been.
/// `true` when this call started the read: the form has a new connection.
fn ensure_elastic_indices(form: &Arc<Mutex<ElasticForm>>, s: &Services, conn_id: &str) -> bool {
    if conn_id.is_empty() {
        return false;
    }
    {
        let mut e = form.lock();
        if e.loaded_for == conn_id {
            return false;
        }
        *e = ElasticForm {
            loaded_for: conn_id.to_string(),
            busy: true,
            asked: e.asked + 1,
            ..Default::default()
        };
    }
    // The profile and the vault are read here, on the UI thread; the
    // client, whose making reads the CA file, is built on the runtime.
    let config = crate::elastic::config(s, conn_id);
    let (slot, conn, waker) = (form.clone(), conn_id.to_string(), s.runtime.waker());
    s.runtime.spawn(async move {
        let result = match config.and_then(hs_core::elastic::Elastic::new) {
            Ok(c) => c
                .indices()
                .await
                .map(|list| Arc::new(crate::elastic::index_choices(list))),
            Err(e) => Err(e),
        };
        let mut e = slot.lock();
        // Another connection was picked meanwhile: not its answer.
        if e.loaded_for == conn {
            e.busy = false;
            e.indices = Some(result);
        }
        drop(e);
        waker.request_repaint();
    });
    true
}

/// Read the date fields of the form's index pattern once per pattern, for
/// the Time Field's list. A pattern whose mapping cannot be read leaves
/// the field a plain one.
fn ensure_elastic_fields(form: &Arc<Mutex<ElasticForm>>, s: &Services, conn_id: &str, index: &str) {
    if conn_id.is_empty() || index.is_empty() {
        return;
    }
    {
        let mut e = form.lock();
        if e.fields_for.0 == conn_id && e.fields_for.1 == index {
            return;
        }
        e.fields_for = (conn_id.to_string(), index.to_string());
        e.fields = Arc::default();
    }
    let config = crate::elastic::config(s, conn_id);
    let key = (conn_id.to_string(), index.to_string());
    let (slot, waker) = (form.clone(), s.runtime.waker());
    s.runtime.spawn(async move {
        let fields = match config.and_then(hs_core::elastic::Elastic::new) {
            Ok(c) => c
                .mapping(&key.1)
                .await
                .map(|m| crate::elastic::date_fields(&m))
                .unwrap_or_default(),
            Err(_) => Vec::new(),
        };
        let mut e = slot.lock();
        if e.fields_for == key {
            e.fields = Arc::new(fields);
        }
        drop(e);
        waker.request_repaint();
    });
}

/// Run the form's query once on the runtime, counting and reading
/// nothing; the form shows the answer.
fn start_elastic_test(
    form: &Arc<Mutex<ElasticForm>>,
    s: &Services,
    conn_id: &str,
    index: &str,
    query: &str,
    time_field: &str,
) {
    let asked = {
        let mut e = form.lock();
        e.testing = true;
        e.test = None;
        e.asked
    };
    // The profile and the vault are read here, on the UI thread; the
    // client is built on the runtime.
    let ready = crate::elastic::config(s, conn_id).and_then(|config| {
        crate::elastic::Search::new(index, query, time_field, 1)
            .map(|search| (config, search))
            .map_err(|e| e.sentence(s, index))
    });
    let (slot, words, waker) = (form.clone(), s.clone(), s.runtime.waker());
    s.runtime.spawn(async move {
        let built = ready.and_then(|(config, search)| {
            hs_core::elastic::Elastic::new(config).map(|client| (client, search))
        });
        let out = match built {
            Ok((client, search)) => {
                let now = chrono::Utc::now().timestamp_millis();
                crate::elastic::count(&client, &search, now)
                    .await
                    .map_err(|e| e.sentence(&words, &search.index))
            }
            Err(e) => Err(e),
        };
        let mut e = slot.lock();
        // The form was edited while this was on its way: not its answer.
        if e.asked == asked {
            e.testing = false;
            e.test = Some(out);
        }
        drop(e);
        waker.request_repaint();
    });
}

/// What Test Connection found, in a sentence: how many documents the
/// query matches, and how many of them the first read's 24 hours hold.
fn elastic_test_sentence(s: &Services, answer: &Result<crate::elastic::Count, String>) -> String {
    match answer {
        Ok(count) => s.i18n.t_args(
            if count.at_least {
                "logs-elastic-test-at-least"
            } else {
                "logs-elastic-test-hits"
            },
            &[
                ("total", &count.total.to_string()),
                ("recent", &count.recent.to_string()),
            ],
        ),
        Err(why) => hs_core::fmt::sentence(why),
    }
}

impl AddSource {
    /// What the typed URL is saved as, read again only when it changes;
    /// an answer from Test Connection belongs to the URL it was asked of.
    fn http_typed(&mut self) -> &HttpTyped {
        if self.http_typed.for_url != self.url {
            let target = crate::http::split_url(&self.url);
            self.http_typed = HttpTyped {
                for_url: self.url.clone(),
                host: target
                    .as_ref()
                    .map(|(url, _)| crate::http::host_port(url))
                    .unwrap_or_default(),
                target,
            };
            let mut t = self.http_test.lock();
            t.answer = None;
            t.busy = false;
            t.asked += 1;
        }
        &self.http_typed
    }

    /// The kind of saved connection a source kind takes, if it takes one.
    fn conn_kind(kind: usize) -> Option<&'static str> {
        match kind {
            1 | 3 | 5 => Some("ssh"),
            7 => Some("grafana"),
            9 => Some("elasticsearch"),
            _ => None,
        }
    }

    /// The source kind was `was` a moment ago: a connection picked for it
    /// is dropped when this kind takes another kind of connection, or Open
    /// would be on with a connection the form does not show.
    fn kind_changed(&mut self, was: usize) {
        if Self::conn_kind(self.kind) != Self::conn_kind(was) {
            self.conn_id.clear();
        }
    }

    /// Why Open cannot be pressed yet: the Fluent key of a sentence naming
    /// the first thing the source still needs, or `None` when it can open.
    /// `any_connection` is whether a connection of this kind is saved.
    fn missing(&mut self, any_connection: bool) -> Option<&'static str> {
        let no_conn = if any_connection {
            "logs-need-connection"
        } else {
            "logs-need-connection-none"
        };
        let (conn, path, command) = (
            self.conn_id.is_empty(),
            self.path.trim().is_empty(),
            self.command.trim().is_empty(),
        );
        match self.kind {
            0 => path.then_some("logs-need-path"),
            1 if conn => Some(no_conn),
            1 => path.then_some("logs-need-path"),
            2 => command.then_some("logs-need-command"),
            3 if conn => Some(no_conn),
            3 => command.then_some("logs-need-command"),
            5 => None,
            6 => self
                .log_name
                .trim()
                .is_empty()
                .then_some("logs-need-eventlog"),
            7 if conn => Some(no_conn),
            7 if self.datasource.is_empty() => Some("logs-need-datasource"),
            7 => self.query.trim().is_empty().then_some("logs-need-query"),
            8 => self.http_typed().target.is_err().then_some("logs-need-url"),
            9 if conn => Some(no_conn),
            9 => self.index.trim().is_empty().then_some("logs-need-index"),
            _ => self.pasted.trim().is_empty().then_some("logs-need-paste"),
        }
    }

    /// The form filled in from a running service, with its log already
    /// pointed at: a file when the server writes one here, otherwise the
    /// command that follows it (docs/tools/logs.md §16).
    fn from_service(svc: &crate::services::Service, order: u32) -> Self {
        let mut a = Self {
            name: svc.name.clone(),
            // The parser this server's log wants, not a blank Auto.
            format: crate::services::format_for(&svc.kind),
            tail_lines: 2000,
            // A container or a unit is followed, so it starts with the
            // history the runtime still holds; a file is read from disk
            // and does not need as much.
            save: true,
            order,
            ..Default::default()
        };
        match (svc.files.first(), svc.command.as_deref()) {
            // A file on this machine: source type File, path filled in.
            (Some(path), _) => {
                a.kind = 0;
                a.path = path.clone();
                // Every remaining field is still filled in, so switching
                // the source type in the form does not empty the others.
                if let Some(cmd) = &svc.command {
                    a.command = cmd.clone();
                }
            }
            // No file here, but something that follows it: source type
            // Command, run locally (no connection).
            (None, Some(command)) => {
                a.kind = 2;
                a.command = command.to_string();
                a.conn_id.clear();
            }
            // Neither a file here nor a way to follow it. The form
            // opens on a file with the best path we can offer, which the
            // user corrects: a likely path beats an empty field
            // (owner's report, 2026-10-23).
            (None, None) => {
                a.kind = 0;
                // A runtime has no conventional log path of its own - a
                // Node or Python app writes beside *itself*, not beside
                // the interpreter - so the directory taken from its
                // command line is the only useful guess, and leaving it
                // out is why Node always opened an empty field (owner's
                // report, 2026-10-24).
                // The app's own directory, not a made-up file inside it:
                // a path that does not exist would only fail to open,
                // while the directory puts Browse in the right place.
                a.path = crate::services::candidate_paths(&svc.kind)
                    .into_iter()
                    .next()
                    .or_else(|| svc.home.clone())
                    .unwrap_or_default();
            }
        }
        a
    }

    /// The form filled in from a saved source.
    ///
    /// `None` for a source this form cannot express - a pod's log,
    /// which belongs to a cluster, a namespace and a container rather
    /// than to a path or a command. Opening the form on it anyway would
    /// turn it into something else the moment it was saved.
    fn editing(src: &SavedSource) -> Option<Self> {
        if let SourceSpec::Grafana {
            conn_id,
            datasource,
            datasource_type,
            query,
            follow_secs,
        } = &src.spec
        {
            return Some(Self {
                kind: 7,
                name: src.name.clone(),
                conn_id: conn_id.clone(),
                datasource: datasource.clone(),
                datasource_type: datasource_type.clone(),
                query: query.clone(),
                follow: *follow_secs > 0,
                follow_secs: if *follow_secs == 0 { 5 } else { *follow_secs },
                format: src.format,
                tail_lines: src.tail_lines,
                save: true,
                editing: Some(src.name.clone()),
                order: src.order,
                ..Default::default()
            });
        }
        if let SourceSpec::Http {
            url,
            file,
            follow_secs,
        } = &src.spec
        {
            return Some(Self {
                kind: 8,
                name: src.name.clone(),
                url: format!("{url}{file}"),
                follow: *follow_secs > 0,
                follow_secs: if *follow_secs == 0 { 5 } else { *follow_secs },
                format: src.format,
                tail_lines: src.tail_lines,
                save: true,
                editing: Some(src.name.clone()),
                order: src.order,
                ..Default::default()
            });
        }
        if let SourceSpec::Elasticsearch {
            conn_id,
            index,
            query,
            time_field,
            follow_secs,
        } = &src.spec
        {
            return Some(Self {
                kind: 9,
                name: src.name.clone(),
                conn_id: conn_id.clone(),
                index: index.clone(),
                query: query.clone(),
                time_field: time_field.clone(),
                follow: *follow_secs > 0,
                follow_secs: if *follow_secs == 0 { 5 } else { *follow_secs },
                format: src.format,
                tail_lines: src.tail_lines,
                save: true,
                editing: Some(src.name.clone()),
                order: src.order,
                ..Default::default()
            });
        }
        let (kind, path, conn_id, command) = match &src.spec {
            SourceSpec::LocalFile { path } => (0, path.clone(), String::new(), String::new()),
            SourceSpec::SshFile { conn_id, path } => {
                (1, path.clone(), conn_id.clone(), String::new())
            }
            // 2 is a local command, 3 a remote one: the difference is
            // the connection, not another field.
            // A container's log through sudo carries its password, which
            // the form has no field for: it is not edited here, as a
            // pod's log is not (FEAT-0177).
            SourceSpec::Command {
                stdin_secret: Some(_),
                ..
            } => return None,
            SourceSpec::Command {
                conn_id, command, ..
            } => (
                if conn_id.is_some() { 3 } else { 2 },
                String::new(),
                conn_id.clone().unwrap_or_default(),
                command.clone(),
            ),
            SourceSpec::K8sPod { .. } | SourceSpec::Merge { .. } => return None,
            SourceSpec::Text { .. } => (4, String::new(), String::new(), String::new()),
            SourceSpec::Grafana { .. }
            | SourceSpec::Http { .. }
            | SourceSpec::Elasticsearch { .. } => return None,
        };
        Some(Self {
            kind,
            name: src.name.clone(),
            path,
            conn_id,
            command,
            format: src.format,
            tail_lines: src.tail_lines,
            unit: String::new(),
            log_name: String::new(),
            pasted: String::new(),
            save: true,
            editing: Some(src.name.clone()),
            order: src.order,
            ..Default::default()
        })
    }
}

struct NewChip {
    kind: usize,
    text: String,
    field: String,
    level: Level,
    negate: bool,
}

impl Default for NewChip {
    fn default() -> Self {
        Self {
            kind: 0,
            text: String::new(),
            field: String::new(),
            level: Level::Warn,
            negate: false,
        }
    }
}

#[derive(Default)]
struct FindState {
    open: bool,
    text: String,
    hits: Vec<usize>,
    at: usize,
    for_version: u64,
    for_text: String,
}

/// `path:line` tokens in a record, for "open in the editor".
static PATH_LINE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"((?:[A-Za-z]:[\\/]|/|\./|[\w.-]+/)?[\w./\\-]+\.(?:rs|py|js|ts|tsx|jsx|go|java|kt|cs|rb|php|c|cc|cpp|h|hpp|sql|toml|yaml|yml|json))"?(?::|\(|, line )(\d+)"#).unwrap()
});

/// What a thread dump adds up to: how many threads are in each state,
/// and the deadlock cycle if the JVM found one (owner's request,
/// 2026-10-24). A dump of 400 threads is unreadable without this.
#[derive(Debug, Clone, Default, PartialEq)]
struct ThreadSummary {
    /// Threads in the dump.
    total: usize,
    /// `(state, count)`, commonest first, with the states that matter
    /// (BLOCKED) sorted to the front regardless of how many there are.
    states: Vec<(String, usize)>,
    /// Every link of every deadlock cycle the dump reports.
    deadlocks: Vec<crate::parse::DeadlockEdge>,
}

impl ThreadSummary {
    /// Read the tally off the records. Only thread records count: the
    /// snapshot headers and the deadlock section are not threads.
    fn of(records: &[crate::parse::Record]) -> Self {
        let mut counts: Vec<(String, usize)> = Vec::new();
        let mut total = 0;
        let mut deadlocks = Vec::new();
        for r in records {
            match r.field("kind") {
                Some("thread") => {
                    total += 1;
                    // A thread whose dump was cut off mid-record has no
                    // state line; it is still a thread.
                    let state = r.field("state").unwrap_or("UNKNOWN").to_string();
                    match counts.iter_mut().find(|(s, _)| *s == state) {
                        Some((_, n)) => *n += 1,
                        None => counts.push((state, 1)),
                    }
                }
                Some("deadlock") => deadlocks.extend(crate::parse::deadlock_cycle(&r.raw)),
                _ => {}
            }
        }
        // Commonest first, but BLOCKED leads: three blocked threads out
        // of four hundred is the whole reason the dump was taken.
        counts.sort_by(|a, b| {
            let rank = |s: &str| match s {
                "BLOCKED" => 0,
                "UNKNOWN" => 2,
                _ => 1,
            };
            rank(&a.0)
                .cmp(&rank(&b.0))
                .then(b.1.cmp(&a.1))
                .then(a.0.cmp(&b.0))
        });
        Self {
            total,
            states: counts,
            deadlocks,
        }
    }
}

pub struct LogsTool {
    state: State,
    /// The file dialog asked for and what it was for (BUG-0098).
    file_ask: hs_core::file_dialog::FileAsk<LogsAsk>,
    /// Save Filtered, written off the UI thread (BUG-0162): the path
    /// written, or why not.
    saving: Option<hs_core::runtime::Offload<Result<PathBuf, String>>>,
    shared: Arc<Mutex<Shared>>,
    runner: Option<Runner>,
    filter: Filter,
    highlights: Highlights,
    /// Indices into `Shared::records` that pass the chips.
    filtered: Vec<usize>,
    filtered_upto: usize,
    filtered_dropped: u64,
    chips_version: u64,
    chips_seen: u64,
    selected: Option<usize>,
    find: FindState,
    new_chip: Option<NewChip>,
    jump: Option<String>,
    add: Option<AddSource>,
    saved: Vec<SavedSource>,
    presets: Vec<Preset>,
    preset_name: Option<String>,
    paused: bool,
    /// Records that arrived while the view was not at the bottom.
    unseen: usize,
    seen_len: usize,
    at_bottom: bool,
    scroll_to: Option<usize>,
    conn_name: String,
    env_id: Option<String>,
    is_home: bool,
    logs_dir: PathBuf,
    /// Compiled once per change, never per record.
    redactor: crate::redact::Redactor,
    /// The thread-state tally and deadlock cycle of a thread dump, and
    /// the `Shared::version` it was read at. Derived from every record,
    /// so it is computed when the log changes rather than every frame.
    threads: Option<ThreadSummary>,
    threads_at: u64,
    /// `user@host:port` of the SSH host or cluster this tab reads from,
    /// for the header band. Empty for a local file, which has no
    /// session; kept here because `header()` runs every frame with no
    /// services to look a profile up in.
    session_label: String,
    session_user: String,
    /// The `LISTS_VERSION` the saved sources and presets were read at,
    /// so another tab's save is picked up.
    lists_at: u64,
    /// The time histogram of the filtered window, and the
    /// `(records version, chips version)` it was built at. Derived from
    /// every filtered record, so it is built when one of those moves and
    /// never per frame (docs/tools/logs.md §10).
    chart: Option<crate::chart::Histogram>,
    chart_at: (u64, u64),
    /// A drag in progress on the strip, as the press and current
    /// fractions of its width.
    chart_drag: Option<(f32, f32)>,
    /// The range the last drag selected, offered as a filter or as one
    /// side of the window comparison.
    chart_sel: Option<crate::chart::Range>,
    /// A Find Everywhere search: the token, and the answers once the
    /// Job has them (§15.3). `None` when the panel is closed.
    find_everywhere: Option<FindEverywhere>,
    /// The highlight-rule editor is open (§15.2 needs somewhere to
    /// put its Report switch, and the rules had no editor at all).
    highlights_open: bool,
    /// How far `report_problems` has scanned, so each record is
    /// considered once however many frames it survives.
    reported_upto: u64,
    /// Saved investigations (§15.7) and the name being typed for a new
    /// one; `None` when the dialog is closed.
    views: Vec<crate::views::Investigation>,
    new_view: Option<(String, String)>,
    confirm_view_delete: Option<String>,
    /// The two windows being compared (§15.8).
    window_a: Option<crate::chart::Range>,
    window_b: Option<crate::chart::Range>,
    /// The comparison table is open, and how big a move it reports.
    diff_open: bool,
    diff_threshold: u32,
    /// The Patterns panel (§23), while it is open.
    patterns: Option<PatternPanel>,
    /// The monospace glyph width, and the scale it was measured at.
    /// Measuring takes egui's font write lock, so it is done when the
    /// scale changes rather than every frame.
    glyph_w: f32,
    glyph_at: f32,
    /// What is running here, and the scan that finds it. The scan is a
    /// Job: it shells out to docker, systemctl and kubectl, which must
    /// never happen on the UI thread.
    services: Vec<crate::services::Service>,
    services_scan: Option<std::sync::mpsc::Receiver<Vec<crate::services::Service>>>,
    services_scanned: bool,
    /// Review-only assistant (ADR-019, docs/tools/logs.md §15.1). It is
    /// told the selected record and its neighbours, after redaction.
    assistant: hs_ui::ai_assistant::AssistantPanel,
    /// The rows the list draws: one per record, or one per folded run
    /// (§15.5). Rebuilt when the filtered set or the toggle changes.
    rows: Vec<crate::shape::Row>,
    /// How far `rows` was built, so appends extend rather than rebuild.
    rows_upto: usize,
    /// Rows cut at the top since the list was last drawn, and where it was
    /// scrolled to: the lines being read stay where they are.
    rows_cut: usize,
    list_offset: f32,
    rows_collapse: bool,
    /// Runs the user has opened; keyed by the run's first position.
    expanded: std::collections::HashSet<usize>,
    sidebar_filter: String,
    confirm_delete: Option<String>,
    /// A filter preset waiting for its Delete to be confirmed (CR-0067).
    confirm_preset: Option<usize>,
    status_text: String,
    /// The merge picker: saved source names with their ticks (§9).
    merge_pick: Option<Vec<(String, bool)>>,
    /// The Statistics panel (§10) and what it was computed for.
    stats_open: bool,
    stats: Option<Stats>,
    stats_at: (u64, u64),
    alerts: Mutex<AlertScan>,
    /// A "Load Older" read is running, and its answer waits here.
    older_running: bool,
    older: Arc<Mutex<Option<Result<usize, String>>>>,
    /// The read `older` waits for, held so that dropping it stops it.
    older_read: Option<OlderRead>,
    /// The folder column of an HTTP server source (§22).
    browse: crate::browse::Browse,
    /// Open in Kibana for an Elasticsearch source (docs/tools/elk.md §7):
    /// a new slot each start, so an answer for what the tab read before
    /// lands nowhere.
    kibana: Arc<Mutex<crate::elastic::KibanaLink>>,
    /// Open in Kibana's state, whether it acts and its tooltip, as last
    /// worded.
    kibana_tip: Option<((usize, u8), bool, String)>,
}

/// The Patterns panel (docs/tools/logs.md §23): the count so far, the
/// reader that adds to it, and its rows as last worded.
#[derive(Default)]
struct PatternPanel {
    /// The window and the filters it counts; another one starts it over.
    of: Option<(Arc<Mutex<Shared>>, u64, Vec<Chip>)>,
    found: Arc<Mutex<crate::patterns::Patterns>>,
    stop: Arc<std::sync::atomic::AtomicBool>,
    reader: Option<tokio::task::JoinHandle<()>>,
    since: String,
    only_new: bool,
    table: hs_ui::table::TableState,
    /// What `rows` was made for: the count's version, the time and Only
    /// New, and the view's time zone.
    rows_of: Option<(u64, Option<chrono::DateTime<chrono::Utc>>, bool, bool)>,
    rows: Vec<Vec<String>>,
    /// Of each row, its pattern, its level and whether it is new.
    facts: Vec<(String, Option<Level>, bool)>,
    new: usize,
}

impl PatternPanel {
    fn stop(&self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

impl Drop for PatternPanel {
    fn drop(&mut self) {
        self.stop();
    }
}

/// What Open in Kibana's button says, and whether it acts: the Fluent key
/// of its tooltip and that key's arguments.
fn kibana_button(
    link: &crate::elastic::KibanaLink,
    pattern: &str,
) -> (bool, &'static str, Vec<(&'static str, String)>) {
    use crate::elastic::KibanaLink;
    use hs_core::elastic::kibana::Dashboards;
    match link {
        KibanaLink::NoUrl => (false, "logs-kibana-no-url", Vec::new()),
        KibanaLink::Unusable(why) => (false, "logs-kibana-unusable", vec![("error", why.clone())]),
        KibanaLink::Reading => (false, "logs-kibana-reading", Vec::new()),
        KibanaLink::Ready {
            saved: Ok(saved), ..
        } if saved.product == Dashboards::OpenSearch => (false, "logs-kibana-osd", Vec::new()),
        // Kibana was not reached: Discover still opens, and it signs in
        // in the Browser; the reason is inside the tooltip's sentence.
        KibanaLink::Ready { saved: Err(e), .. } => (
            true,
            "logs-kibana-tip-unread",
            vec![("error", hs_core::fmt::in_sentence(e))],
        ),
        KibanaLink::Ready {
            view: Some(view), ..
        } => (true, "logs-kibana-tip", vec![("view", view.clone())]),
        KibanaLink::Ready {
            saved: Ok(saved),
            view: None,
            ..
        } if saved.views_full => (
            true,
            "logs-kibana-tip-many",
            vec![("pattern", pattern.to_string())],
        ),
        KibanaLink::Ready { view: None, .. } => (
            true,
            "logs-kibana-tip-default",
            vec![("pattern", pattern.to_string())],
        ),
    }
}

/// The toolbar's size facet: the bytes read and the lines, or the lines
/// alone for a source that measures no bytes ("551 lines", not
/// "0 B · 551 lines").
fn size_facet(counts_bytes: bool, bytes: u64, lines: u64, lines_word: &str) -> String {
    if counts_bytes {
        format!("{} · {lines} {lines_word}", human_bytes(bytes))
    } else {
        format!("{lines} {lines_word}")
    }
}

/// Which state a source's Kibana link is in, to tell when its button's
/// tooltip is to be worded again: the slot (a new one each start) and the
/// variant (a slot moves from Reading to Ready once).
fn kibana_key(slot: &Arc<Mutex<crate::elastic::KibanaLink>>) -> (usize, u8) {
    use crate::elastic::KibanaLink;
    let tag = match &*slot.lock() {
        KibanaLink::NoUrl => 0,
        KibanaLink::Unusable(_) => 1,
        KibanaLink::Reading => 2,
        KibanaLink::Ready { .. } => 3,
    };
    (Arc::as_ptr(slot) as usize, tag)
}

/// What the Statistics panel shows for the filtered window
/// (docs/tools/logs.md §10): counts by level, the rate, the commonest
/// message shapes and the commonest values of the commonest fields.
#[derive(Debug, Clone, Default, PartialEq)]
struct Stats {
    total: usize,
    /// In `Level::ALL` order.
    levels: [usize; 6],
    none: usize,
    per_minute: f64,
    top_messages: Vec<(String, usize)>,
    top_fields: Vec<(String, Vec<(String, usize)>)>,
}

/// `cut` records left the front of the window: take their rows out of
/// `filtered` and `expanded`, and move the others down. The number of
/// filtered rows that went.
fn cut_front(
    filtered: &mut Vec<usize>,
    expanded: &mut std::collections::HashSet<usize>,
    cut: usize,
) -> usize {
    let rows = filtered.partition_point(|&i| i < cut);
    filtered.drain(..rows);
    for i in filtered.iter_mut() {
        *i -= cut;
    }
    *expanded = expanded
        .iter()
        .filter_map(|p| p.checked_sub(rows))
        .collect();
    rows
}

fn compute_stats(records: &[Record], filtered: &[usize]) -> Stats {
    use std::collections::HashMap;
    let mut st = Stats {
        total: filtered.len(),
        ..Default::default()
    };
    let mut shapes: HashMap<String, usize> = HashMap::new();
    let mut fields: HashMap<&str, HashMap<&str, usize>> = HashMap::new();
    let (mut first, mut last) = (None, None);
    for &i in filtered {
        let Some(r) = records.get(i) else { continue };
        match r.level {
            Some(l) => st.levels[l as usize] += 1,
            None => st.none += 1,
        }
        if let Some(t) = r.ts {
            first = Some(first.map_or(t, |f: chrono::DateTime<chrono::Utc>| f.min(t)));
            last = Some(last.map_or(t, |l: chrono::DateTime<chrono::Utc>| l.max(t)));
        }
        *shapes.entry(crate::shape::key(&r.message)).or_default() += 1;
        for (k, v) in &r.fields {
            *fields
                .entry(k.as_str())
                .or_default()
                .entry(v.as_str())
                .or_default() += 1;
        }
    }
    if let (Some(f), Some(l)) = (first, last) {
        let mins = (l - f).num_seconds().max(1) as f64 / 60.0;
        st.per_minute = st.total as f64 / mins.max(1.0 / 60.0);
    }
    let mut top: Vec<(String, usize)> = shapes.into_iter().collect();
    top.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    top.truncate(10);
    st.top_messages = top;
    let mut names: Vec<(&str, usize)> = fields
        .iter()
        .map(|(k, vals)| (*k, vals.values().sum::<usize>()))
        .collect();
    names.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
    for (name, _) in names.into_iter().take(5) {
        let mut vals: Vec<(String, usize)> = fields[name]
            .iter()
            .map(|(v, n)| (v.to_string(), *n))
            .collect();
        vals.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        vals.truncate(3);
        st.top_fields.push((name.to_string(), vals));
    }
    st
}

/// Alerts seen so far (docs/tools/logs.md §10). Behind a mutex because
/// the scan also runs from `tab_title_prefix`, which the tab strip asks
/// for every frame whether or not the tab is in front: a hidden tab
/// still receives records, and its badge has to climb.
#[derive(Default)]
struct AlertScan {
    upto: u64,
    unseen: usize,
    /// (rule, message shape) → when it last alerted.
    last: std::collections::HashMap<(usize, String), std::time::Instant>,
    /// Toasts waiting for the tab to be drawn.
    toasts: Vec<String>,
}

/// What a native file dialog was asked for.
enum LogsAsk {
    /// A file to open, read as this format.
    Open(Format),
    /// Where the filtered lines go.
    SaveFiltered,
}

impl LogsTool {
    /// Choose a file and open it, in this tab when it is empty and in a
    /// new one otherwise. `format` is what the source is read as:
    /// **Auto** for a log, a named format when the user said which.
    fn pick_and_open(&mut self, format: Format) {
        self.file_ask.ask(LogsAsk::Open(format), || {
            hs_core::file_dialog::Dialog::new()
                .add_filter("Log or thread dump", &["log", "txt", "out", "err", "tdump"])
                .pick_file()
        });
    }

    /// What a native file dialog answered, with what it was asked for
    /// (BUG-0098): taken at the start of a frame.
    fn take_file_answer(&mut self, cx: &mut ToolContext) {
        if let Some(saved) = self.saving.as_ref().and_then(|w| w.take()) {
            self.saving = None;
            match saved {
                Ok(path) => cx.toast(
                    ToastLevel::Success,
                    cx.services
                        .i18n
                        .t_args("logs-saved", &[("path", &path.display().to_string())]),
                ),
                Err(e) => cx.toast(ToastLevel::Info, e),
            }
        }
        let Some((ask, paths)) = self.file_ask.take() else {
            return;
        };
        match (ask, paths.into_iter().next()) {
            (LogsAsk::Open(format), Some(p)) => self.open_picked(cx, p, format),
            (LogsAsk::Open(_), None) => {}
            (LogsAsk::SaveFiltered, Some(path)) => {
                self.saving = Some(self.save_filtered_to(cx.services, path));
            }
            (LogsAsk::SaveFiltered, None) => {
                cx.toast(ToastLevel::Info, cx.services.t("logs-save-cancelled"))
            }
        }
    }

    /// Open the file picked by `pick_and_open`.
    fn open_picked(&mut self, cx: &mut ToolContext, p: PathBuf, format: Format) {
        let spec = SourceSpec::LocalFile {
            path: p.to_string_lossy().to_string(),
        };
        if opens_in_new_tab(self.is_home, self.state.spec.is_some()) {
            cx.open_new_tab(
                "logs",
                Some(OpenRequest::Text {
                    mime: SPEC_MIME.into(),
                    body: serde_json::to_string(&SavedSource {
                        spec,
                        format,
                        ..Default::default()
                    })
                    .unwrap_or_default(),
                }),
            );
        } else {
            self.open_spec(cx.services, spec, format, 2000, None);
        }
    }

    fn new(services: &Services, state: State) -> Self {
        let logs_dir = services.workspace.read().root().join("logs");
        let filter = Filter::compile(&state.chips);
        let highlights = Highlights::compile(&state.highlights);
        let mut t = Self {
            state,
            file_ask: Default::default(),
            saving: None,
            shared: Arc::new(Mutex::new(Shared::default())),
            runner: None,
            filter,
            highlights,
            filtered: Vec::new(),
            filtered_upto: 0,
            filtered_dropped: 0,
            chips_version: 0,
            chips_seen: 0,
            selected: None,
            find: FindState::default(),
            new_chip: None,
            jump: None,
            add: None,
            saved: SavedSource::load_all(&logs_dir),
            presets: load_presets(&logs_dir),
            preset_name: None,
            paused: false,
            unseen: 0,
            seen_len: 0,
            at_bottom: true,
            scroll_to: None,
            conn_name: String::new(),
            env_id: None,
            is_home: false,
            redactor: crate::redact::Redactor::compile(&crate::redact::RuleSet::load(&logs_dir)),
            assistant: hs_ui::ai_assistant::AssistantPanel::default(),
            services: Vec::new(),
            services_scan: None,
            services_scanned: false,
            threads: None,
            threads_at: 0,
            lists_at: lists_version(),
            session_label: String::new(),
            session_user: String::new(),
            find_everywhere: None,
            highlights_open: false,
            reported_upto: 0,
            views: crate::views::Investigation::load_all(&logs_dir),
            new_view: None,
            confirm_view_delete: None,
            chart: None,
            chart_at: (u64::MAX, u64::MAX),
            chart_drag: None,
            chart_sel: None,
            window_a: None,
            window_b: None,
            diff_open: false,
            patterns: None,
            diff_threshold: 1,
            glyph_w: 0.0,
            glyph_at: 0.0,
            rows: Vec::new(),
            rows_upto: 0,
            rows_cut: 0,
            list_offset: 0.0,
            rows_collapse: false,
            expanded: std::collections::HashSet::new(),
            logs_dir,
            sidebar_filter: String::new(),
            confirm_delete: None,
            confirm_preset: None,
            status_text: String::new(),
            merge_pick: None,
            stats_open: false,
            stats: None,
            stats_at: (u64::MAX, u64::MAX),
            alerts: Mutex::new(AlertScan::default()),
            older_running: false,
            older: Arc::new(Mutex::new(None)),
            older_read: None,
            browse: crate::browse::Browse::default(),
            kibana: Arc::new(Mutex::new(crate::elastic::KibanaLink::NoUrl)),
            kibana_tip: None,
        };
        t.bind_connection(services);
        t
    }

    /// The connection a remote source uses: its name and environment.
    fn bind_connection(&mut self, services: &Services) {
        self.conn_name.clear();
        self.env_id = None;
        if let Some(id) = self.state.spec.as_ref().and_then(|s| s.conn_id())
            && let Some(c) = services.connections.read().by_id(id)
        {
            self.conn_name = c.name.clone();
            self.env_id = c.environment.clone();
        }
    }

    fn start(&mut self, services: &Services) {
        let Some(spec) = self.state.spec.clone() else {
            return;
        };
        self.bind_connection(services);
        // Where this source is read from, for the band. A local file
        // has no session at all, and the band leaves that fact out.
        self.session_label.clear();
        self.session_user.clear();
        if let Some(id) = spec.conn_id()
            && let Some(c) = services.connections.read().by_id(id)
        {
            let f = hs_ssh::SshFields::from_table(&c.fields);
            if !f.host.is_empty() {
                self.session_user = f.user.clone();
                self.session_label = if f.user.is_empty() {
                    format!("{}:{}", f.host, f.port)
                } else {
                    format!("{}@{}:{}", f.user, f.host, f.port)
                };
            } else {
                self.session_label = c.name.clone();
            }
        }
        self.runner = None;
        // A Load Older still on its way was for what this tab read before.
        self.older_read = None;
        self.older_running = false;
        self.older = Arc::new(Mutex::new(None));
        self.start_kibana(services, &spec);
        self.filtered.clear();
        self.filtered_upto = 0;
        self.filtered_dropped = 0;
        self.rows.clear();
        self.rows_upto = 0;
        self.expanded.clear();
        self.selected = None;
        self.unseen = 0;
        self.seen_len = 0;
        self.runner = Some(engine::start(
            services,
            &spec,
            self.state.format,
            self.state.tail_lines,
            self.state.text.clone(),
            self.shared.clone(),
        ));
        // Make this tab's records answerable by the other tools
        // (docs/tools/logs.md §15.3). Held weakly there, so closing the
        // tab drops it; registered on every start so the uri it is
        // filed under is the uri it reports.
        let label = if self.state.saved_name.is_empty() {
            spec.label()
        } else {
            self.state.saved_name.clone()
        };
        crate::searcher::register_tab(&spec.uri(), &label, &self.shared);
    }

    fn open_spec(
        &mut self,
        services: &Services,
        spec: SourceSpec,
        format: Format,
        tail: u32,
        text: Option<String>,
    ) {
        self.state.spec = Some(spec);
        self.state.format = format;
        self.state.tail_lines = tail;
        // Opening anything clears the name; the saved-source route sets
        // it again afterwards. Otherwise a tab reused for a file picked
        // by hand would keep the last saved log's name.
        self.state.saved_name.clear();
        self.state.saved_view = false;
        self.state.text = text;
        self.start(services);
    }

    /// Follow on jumps to the tail (as the new-lines badge does); off
    /// leaves the list where it is.
    fn toggle_follow(&mut self) {
        self.state.follow = !self.state.follow;
        if self.state.follow && !self.filtered.is_empty() {
            self.scroll_to = Some(self.filtered.len() - 1);
            self.unseen = 0;
        }
    }

    fn chips_changed(&mut self) {
        self.filter = Filter::compile(&self.state.chips);
        self.chips_version += 1;
    }

    /// Whether "Load Older" applies: a Grafana source and an Elasticsearch
    /// one page backwards and an HTTP server's file is read back by byte
    /// ranges, while a local file, a command and a pod are live streams
    /// with nothing older to ask for.
    fn older_available(&self) -> bool {
        match &self.state.spec {
            Some(SourceSpec::Grafana { .. } | SourceSpec::Elasticsearch { .. }) => true,
            Some(SourceSpec::Http { file, .. }) => !file.is_empty(),
            _ => false,
        }
    }

    /// Whether Load Older can read now, and what its tooltip says - the
    /// reason, when it cannot (§22): the file's start is already held, or
    /// the server has no byte ranges for a file this large. An
    /// Elasticsearch source pages back once its first read has answered.
    fn older_state(&self, s: &Services) -> (bool, String) {
        if matches!(self.state.spec, Some(SourceSpec::Elasticsearch { .. })) {
            return if self.shared.lock().elastic.is_some() {
                (true, s.t("logs-elastic-older-tip"))
            } else {
                (false, s.t("logs-elastic-older-wait"))
            };
        }
        if !matches!(self.state.spec, Some(SourceSpec::Http { .. })) {
            return (true, s.t("logs-load-older-tip"));
        }
        let sh = self.shared.lock();
        match sh.http.as_ref() {
            Some(h) if h.too_big => (false, s.t("logs-http-older-whole")),
            Some(h) if h.oldest == 0 => (false, s.t("logs-http-older-start")),
            Some(_) => (true, s.t("logs-http-older-tip")),
            None => (false, s.t("logs-http-older-tip")),
        }
    }

    /// Read another file of the HTTP server in this tab: the first read
    /// stops, the second starts from its tail. An empty path reads none.
    fn pick_http_file(&mut self, s: &Services, rel: String) {
        let Some(spec) = self.state.spec.as_mut() else {
            return;
        };
        let was = spec.uri();
        let SourceSpec::Http { file, .. } = spec else {
            return;
        };
        if *file == rel {
            return;
        }
        *file = rel;
        crate::searcher::unregister_tab(&was);
        // Bookmarks are line numbers of the file that was being read, and
        // the pause Load Older left belonged to that file too.
        self.state.bookmarks.clear();
        self.paused = false;
        self.start(s);
    }

    /// The browse column of an HTTP server source and the right column's
    /// own states (§22). `true` when the right column is drawn already -
    /// no file picked yet, or a file that could not be read - so the
    /// list is not.
    fn http_column(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext, theme: &Theme) -> bool {
        if !matches!(self.state.spec, Some(SourceSpec::Http { .. })) {
            return false;
        }
        let s = cx.services;
        // A "file" that answered as a page is a folder linked without its
        // slash: it opens in the tree, and nothing is being read.
        let page = self
            .shared
            .lock()
            .http
            .as_mut()
            .and_then(|h| h.folder.take());
        if let Some(page) = page {
            if let Some(SourceSpec::Http { url, file, .. }) = &self.state.spec
                && let Ok(entry) = crate::http::file_url(url, file)
            {
                self.browse.sync(s, url, file);
                self.browse.open_as_folder(s, entry.as_str(), &page);
            }
            self.pick_http_file(s, String::new());
        }
        let Some(SourceSpec::Http { url, file, .. }) = &self.state.spec else {
            return false;
        };
        self.browse.sync(s, url, file);
        let mut picked = None;
        if self.state.browse_open {
            egui::Panel::left(ui.id().with("logs-http-browse"))
                .resizable(true)
                .default_size(crate::browse::DEFAULT_WIDTH)
                .size_range(crate::browse::MIN_WIDTH..=crate::browse::MAX_WIDTH)
                .show(ui, |ui| {
                    picked = self.browse.show(ui, s, theme, file);
                });
        }
        if let Some(url) = picked {
            let rel = self.browse.relative(&url);
            self.pick_http_file(s, rel);
        }
        if matches!(&self.state.spec, Some(SourceSpec::Http { file, .. }) if file.is_empty()) {
            // A server that could not be listed has no file to pick.
            match self.browse.root_error() {
                Some(e) => column_state(ui, theme, ph::WARNING, theme.error, e),
                None => column_state(
                    ui,
                    theme,
                    ph::GLOBE,
                    theme.text_muted,
                    &s.t("logs-http-pick-file"),
                ),
            }
            return true;
        }
        let failed = {
            let sh = self.shared.lock();
            match &sh.status {
                Status::Failed(e) if sh.records.is_empty() => Some(e.clone()),
                _ => None,
            }
        };
        if let Some(e) = failed {
            column_state(
                ui,
                theme,
                ph::WARNING,
                theme.error,
                &hs_core::fmt::sentence(&e),
            );
            return true;
        }
        false
    }

    /// An Elasticsearch source's own states (docs/tools/elk.md §5), drawn
    /// in place of the list while the window holds nothing: a read that
    /// failed, and a first read that found nothing in its 24 hours - which
    /// is not the end of the log, since Load Older reads further back.
    /// `true` when one was drawn.
    fn elastic_state(&self, ui: &mut egui::Ui, s: &Services, theme: &Theme) -> bool {
        if !matches!(self.state.spec, Some(SourceSpec::Elasticsearch { .. })) {
            return false;
        }
        let (status, read) = {
            let sh = self.shared.lock();
            if !sh.records.is_empty() {
                return false;
            }
            (sh.status.clone(), sh.elastic.is_some())
        };
        match status {
            Status::Failed(e) => {
                column_state(
                    ui,
                    theme,
                    ph::WARNING,
                    theme.error,
                    &hs_core::fmt::sentence(&e),
                );
                true
            }
            Status::Following | Status::Done if read => {
                column_state(
                    ui,
                    theme,
                    ph::MAGNIFYING_GLASS,
                    theme.text_muted,
                    &s.t("logs-elastic-nothing-recent"),
                );
                true
            }
            _ => false,
        }
    }

    /// Read one page before the oldest line the window holds (§21). The
    /// read runs on the runtime; `drain_older` takes its answer.
    fn load_older(&mut self, s: &Services) {
        if self.older_running || !self.older_available() || !self.older_state(s).0 {
            return;
        }
        let Some(spec) = self.state.spec.clone() else {
            return;
        };
        self.older_running = true;
        // Its own flag and its own slot, so a read that outlives its file
        // can neither go on nor answer the next one.
        let stop = Arc::new(AtomicBool::new(false));
        self.older_read = Some(OlderRead(stop.clone()));
        self.older = Arc::new(Mutex::new(None));
        let (shared, slot) = (self.shared.clone(), self.older.clone());
        let services = s.clone();
        let waker = s.runtime.waker();
        let max_lines = self.state.tail_lines.max(1) as usize;
        s.runtime.spawn(async move {
            let r = engine::older_page(&services, &spec, shared, max_lines, &stop).await;
            *slot.lock() = Some(r);
            waker.request_repaint();
        });
    }

    /// Read an Elasticsearch source's Kibana URL, and ask Kibana for its
    /// data views on the runtime, so Open in Kibana only builds an address
    /// when it is clicked. Read once a start: a Kibana URL added in
    /// Settings shows here after Reopen.
    fn start_kibana(&mut self, s: &Services, spec: &SourceSpec) {
        use crate::elastic::KibanaLink;
        let link = match spec {
            SourceSpec::Elasticsearch { conn_id, index, .. } => {
                match crate::elastic::kibana_config(s, conn_id) {
                    Ok(None) => KibanaLink::NoUrl,
                    Err(e) => KibanaLink::Unusable(hs_core::fmt::sentence(&e)),
                    Ok(Some(cfg)) => {
                        let slot = Arc::new(Mutex::new(KibanaLink::Reading));
                        self.kibana = slot.clone();
                        let pattern = index.trim().to_string();
                        s.runtime.spawn(async move {
                            let link = crate::elastic::read_kibana(cfg, pattern).await;
                            *slot.lock() = link;
                        });
                        return;
                    }
                }
            }
            _ => KibanaLink::NoUrl,
        };
        self.kibana = Arc::new(Mutex::new(link));
    }

    /// Open Discover in the Browser on this source's pattern, query and
    /// the time range it has read (docs/tools/elk.md §7).
    fn open_kibana(&mut self, cx: &mut ToolContext) {
        let Some(SourceSpec::Elasticsearch { index, query, .. }) = self.state.spec.clone() else {
            return;
        };
        let link = self.kibana.lock().clone();
        let (can, key, args) = kibana_button(&link, &index);
        if !can {
            // The palette's command says what the disabled button's
            // tooltip says, rather than nothing.
            let args: Vec<(&str, &str)> = args.iter().map(|(k, v)| (*k, v.as_str())).collect();
            let why = cx.services.i18n.t_args(key, &args);
            cx.toast(ToastLevel::Info, why);
            return;
        }
        let crate::elastic::KibanaLink::Ready { base, saved, .. } = link else {
            return;
        };
        let time = {
            let sh = self.shared.lock();
            // Late lines are appended where they arrive, so the ends are
            // looked for rather than read off the window's ends.
            let (oldest, newest) = sh.records.iter().filter_map(|r| r.ts).fold(
                (None, None),
                |(lo, hi): (Option<i64>, Option<i64>), t| {
                    let t = t.timestamp_millis();
                    (
                        Some(lo.map_or(t, |l| l.min(t))),
                        Some(hi.map_or(t, |h| h.max(t))),
                    )
                },
            );
            crate::elastic::discover_time(
                sh.elastic.as_ref().map(|e| e.first_from),
                oldest,
                newest,
                self.state.follow,
            )
        };
        let objects = saved.map(|s| s.views).unwrap_or_default();
        match hs_core::elastic::kibana::discover_for(&base, &objects, &index, &query, time) {
            Ok((url, _)) => cx.open("browser", Some(OpenRequest::Url { url })),
            Err(e) => {
                let text = cx.services.i18n.t_args(
                    "logs-kibana-failed",
                    &[("error", &hs_core::fmt::sentence(&e))],
                );
                cx.toast(ToastLevel::Error, text);
            }
        }
    }

    /// Take what a "Load Older" read came back with. The page is already in
    /// front of the window, so the filter rebuilds from scratch, the
    /// bookmarks move to their renumbered lines, and the view goes to the
    /// new oldest line with Follow off, which would otherwise pull to the
    /// tail.
    fn drain_older(&mut self, cx: &mut ToolContext) {
        let Some(answer) = self.older.lock().take() else {
            return;
        };
        self.older_running = false;
        self.older_read = None;
        let renumber = {
            let mut sh = self.shared.lock();
            std::mem::take(&mut sh.renumber)
        };
        for bookmark in &mut self.state.bookmarks {
            if let Some((_, new)) = renumber.iter().find(|(old, _)| *old == bookmark.0) {
                bookmark.0 = *new;
            }
        }
        match answer {
            Ok(0) => cx.toast(ToastLevel::Info, cx.services.t("logs-no-older")),
            Ok(_) => {
                // The window moved under the filtered indices: rebuild it.
                self.filtered_upto = usize::MAX;
                self.paused = true;
                self.scroll_to = Some(0);
                self.unseen = 0;
                // Older lines are not new ones: the next refilter takes
                // the longer list as seen rather than counting it.
                self.seen_len = usize::MAX;
            }
            Err(e) => cx.toast(ToastLevel::Error, e),
        }
    }

    /// Keep `filtered` in step with the records: incremental for appends,
    /// from scratch after a chip change or a window drop.
    fn refilter(&mut self) {
        let sh = self.shared.lock();
        // Records cut at the front move the others down; when some of
        // those looked at are still there, what was made of them stays.
        let cut = sh.dropped.wrapping_sub(self.filtered_dropped) as usize;
        let from_scratch = self.chips_seen != self.chips_version
            || cut > self.filtered_upto
            || self.filtered_upto - cut > sh.records.len();
        if !from_scratch && cut > 0 {
            let rows = cut_front(&mut self.filtered, &mut self.expanded, cut);
            self.filtered_upto -= cut;
            self.filtered_dropped = sh.dropped;
            self.selected = self.selected.and_then(|i| i.checked_sub(cut));
            self.seen_len = self.seen_len.saturating_sub(rows);
            if self.rows_collapse {
                self.rows_upto = usize::MAX;
            } else {
                self.rows.truncate(self.filtered.len());
                self.rows_upto = self.rows.len();
                self.rows_cut += rows;
            }
        }
        if from_scratch {
            self.filtered.clear();
            self.filtered_upto = 0;
            self.rows.clear();
            self.rows_upto = 0;
            self.expanded.clear();
            self.chips_seen = self.chips_version;
            self.filtered_dropped = sh.dropped;
            self.selected = None;
        }
        if self.filter.is_empty() {
            self.filtered.extend(self.filtered_upto..sh.records.len());
        } else {
            for (i, r) in sh.records.iter().enumerate().skip(self.filtered_upto) {
                if self.filter.matches(r) {
                    self.filtered.push(i);
                }
            }
        }
        self.filtered_upto = sh.records.len();
        // The first lines of a followed source land at the tail, as
        // `tail -F` does; `stick_to_bottom` alone only holds a list that is
        // already there.
        if self.seen_len == 0 && !self.filtered.is_empty() && self.state.follow && !self.paused {
            self.scroll_to = Some(self.filtered.len() - 1);
        }
        if self.filtered.len() > self.seen_len {
            if !self.at_bottom || self.paused {
                self.unseen += self.filtered.len() - self.seen_len;
            }
            self.seen_len = self.filtered.len();
        } else {
            self.seen_len = self.filtered.len();
        }
        drop(sh);
        self.rebuild_rows();
    }

    /// The rows the list draws. With Collapse off this is one row per
    /// filtered record and costs nothing; with it on, consecutive records
    /// sharing a level and a shape key fold into one (docs/tools/logs.md
    /// §15.5).
    ///
    /// Folding is a view concern only: `self.filtered` is untouched, so
    /// filters, find, bookmarks and every export still see every record.
    fn rebuild_rows(&mut self) {
        if !self.state.collapse {
            // One row per record. Extend rather than rebuild, because a
            // followed source appends on most frames.
            if self.rows_collapse {
                self.rows.clear();
                self.rows_upto = 0;
                self.rows_collapse = false;
            }
            if self.rows_upto < self.filtered.len() {
                self.rows
                    .extend((self.rows_upto..self.filtered.len()).map(crate::shape::Row::One));
                self.rows_upto = self.filtered.len();
            }
            return;
        }
        // Collapsed: the last run can grow as records arrive, so the rows
        // are rebuilt whenever the filtered set changed at all. The cost is
        // a hash per filtered record, which the shape cache below absorbs.
        if self.rows_collapse && self.rows_upto == self.filtered.len() {
            return;
        }
        self.rows_collapse = true;
        self.rows_upto = self.filtered.len();
        let sh = self.shared.lock();
        let filtered = &self.filtered;
        let rows = crate::shape::fold(filtered.len(), MIN_RUN, |pos| {
            let r = sh.records.get(*filtered.get(pos)?)?;
            let body = if r.message.is_empty() {
                r.raw.as_str()
            } else {
                r.message.as_str()
            };
            Some(format!(
                "{}\u{1}{}",
                r.level.map(|l| l.label()).unwrap_or(""),
                crate::shape::key(body)
            ))
        });
        drop(sh);
        self.rows = rows;
    }

    fn find_hits(&mut self) {
        let version = self.shared.lock().version;
        if self.find.for_version == version && self.find.for_text == self.find.text {
            return;
        }
        self.find.for_version = version;
        self.find.for_text = self.find.text.clone();
        self.find.hits.clear();
        let needle = self.find.text.to_lowercase();
        if needle.is_empty() {
            return;
        }
        let sh = self.shared.lock();
        for (pos, &i) in self.filtered.iter().enumerate() {
            if sh.records[i].raw.to_lowercase().contains(&needle) {
                self.find.hits.push(pos);
            }
        }
        self.find.at = self.find.at.min(self.find.hits.len().saturating_sub(1));
    }

    /// Put `name` where `before` is, and renumber. The order lives on
    /// each source's own file, so a move rewrites the ones that shifted.
    fn reorder_saved(&mut self, name: &str, before: Option<&str>, cx: &mut ToolContext) {
        let Some(from) = self.saved.iter().position(|s| s.name == name) else {
            return;
        };
        let to = match before {
            Some(b) => self
                .saved
                .iter()
                .position(|s| s.name == b)
                .unwrap_or(self.saved.len()),
            None => self.saved.len(),
        };
        let mut list = std::mem::take(&mut self.saved);
        hs_ui::reorder::move_item(&mut list, from, to);
        for (i, src) in list.iter_mut().enumerate() {
            let want = i as u32;
            if src.order != want {
                src.order = want;
                if let Err(e) = src.save(&self.logs_dir) {
                    cx.toast(ToastLevel::Error, e.to_string());
                }
            }
        }
        lists_changed();
        self.saved = list;
        self.lists_at = lists_version();
    }

    /// What is running on this machine, so a log can be opened without
    /// knowing where it lives (docs/tools/logs.md §16). A service that has
    /// already been saved drops off the list: it belongs to Saved Logs
    /// now (owner's request, 2026-10-23).
    fn running_services(
        &mut self,
        ui: &mut egui::Ui,
        cx: &mut ToolContext,
        theme: &Theme,
        height: f32,
    ) {
        let s = cx.services.clone();
        // Collect a finished scan.
        if let Some(rx) = &self.services_scan
            && let Ok(found) = rx.try_recv()
        {
            self.services = found;
            self.services_scan = None;
        }
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(s.t("logs-running-services"))
                    .small()
                    .strong()
                    .color(theme.text_muted),
            );
            hs_ui::toolbar::hard_right(ui, |ui| {
                let busy = self.services_scan.is_some();
                if ui
                    .add_enabled(!busy, egui::Button::new(ph::ARROWS_CLOCKWISE).small())
                    .tip(s.t("logs-rescan-services"))
                    .clicked()
                {
                    // The button means "ask again", so it goes past the
                    // cache the first look is happy with.
                    self.scan_services(true);
                }
            });
        });
        // The first look happens once the tab is drawn, not at start: a
        // workspace that never opens Logs pays nothing for it.
        if !self.services_scanned {
            self.services_scanned = true;
            self.scan_services(false);
        }
        // Anything already saved is not offered again.
        let saved_keys: Vec<String> = self
            .saved
            .iter()
            .map(|x| match &x.spec {
                SourceSpec::LocalFile { path } => path.clone(),
                SourceSpec::Command { command, .. } => command.clone(),
                other => other.uri(),
            })
            .collect();
        let offered: Vec<crate::services::Service> = self
            .services
            .iter()
            .filter(|svc| {
                let mine = svc.key();
                !saved_keys.iter().any(|k| {
                    k == &mine
                        || svc.command.as_deref().is_some_and(|c| k == c)
                        || svc.files.iter().any(|f| k == f)
                })
            })
            .cloned()
            .collect();
        let mut configure: Option<crate::services::Service> = None;
        egui::ScrollArea::vertical()
            .id_salt("logs-services")
            .auto_shrink([false, false])
            .max_height(height)
            .show(ui, |ui| {
                if self.services_scan.is_some() && self.services.is_empty() {
                    // Air between the header row and the status line
                    // (owner, 2026-11-07).
                    ui.add_space(form::ROW_GAP);
                    form::hint(ui, theme, &s.t("logs-services-scanning"));
                } else if offered.is_empty() {
                    form::hint(ui, theme, &s.t("logs-no-services"));
                }
                for svc in &offered {
                    let r = form::conn_list_row(
                        ui,
                        theme,
                        false,
                        tinted(service_icon(svc), SERVICE_GREEN),
                        &svc.name,
                        Some(&svc.describe()),
                    );
                    if r.tip(s.t("logs-configure-service")).clicked() {
                        configure = Some(svc.clone());
                    }
                    ui.add_space(2.0);
                }
            });
        if let Some(svc) = configure {
            self.add = Some(AddSource::from_service(&svc, self.saved.len() as u32));
        }
    }

    /// Start a scan on the runtime. The result arrives through a channel
    /// the next frame reads; the UI thread never waits.
    fn scan_services(&mut self, force: bool) {
        let (tx, rx) = std::sync::mpsc::channel();
        self.services_scan = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(if force {
                crate::services::rescan()
            } else {
                crate::services::detect()
            });
        });
    }

    fn save_source(&mut self, name: &str) -> Result<(), String> {
        let Some(spec) = self.state.spec.clone() else {
            return Err("no source".into());
        };
        let s = SavedSource {
            name: name.to_string(),
            spec,
            format: self.state.format,
            tail_lines: self.state.tail_lines,
            order: self.saved.len() as u32,
            ..Default::default()
        };
        s.save(&self.logs_dir).map_err(|e| e.to_string())?;
        lists_changed();
        self.saved = SavedSource::load_all(&self.logs_dir);
        self.lists_at = lists_version();
        Ok(())
    }

    fn save_filtered(&mut self) {
        self.file_ask.ask(LogsAsk::SaveFiltered, || {
            hs_core::file_dialog::Dialog::new()
                .set_file_name("filtered.log")
                .add_filter("Log", &["log", "txt"])
                .save_file()
        });
    }

    /// Write the filtered lines to `path` off the UI thread (BUG-0162).
    /// Only the lines are copied in the frame (they live under the tab's
    /// lock); masking them and the write happen on the blocking pool.
    fn save_filtered_to(
        &self,
        s: &hs_core::Services,
        path: PathBuf,
    ) -> hs_core::runtime::Offload<Result<PathBuf, String>> {
        let lines: Vec<String> = {
            let sh = self.shared.lock();
            self.filtered
                .iter()
                .map(|&i| sh.records[i].raw.clone())
                .collect()
        };
        let mask = self.state.mask.then(|| self.redactor.clone());
        s.runtime
            .offload(move || write_lines(&path, &lines, mask.as_ref()).map(|()| path))
    }

    /// Text on its way out of the tab: the clipboard, a file, a provider.
    /// Everything that leaves goes through here, so adding an export that
    /// does not mask takes a deliberate detour (docs/tools/logs.md §15.4).
    /// Masking is skipped only when the user has turned **Mask Secrets**
    /// off, which also stops the masking on screen, so what is shown and
    /// what leaves can never disagree.
    fn leaving(&self, text: &str) -> String {
        if self.state.mask {
            self.redactor.apply(text)
        } else {
            text.to_string()
        }
    }
}

/// Home's Incident Timeline around `at`.
fn timeline_at(at: chrono::DateTime<chrono::Utc>) -> Action {
    Action::RunCommand {
        id: format!("home.timeline:{}", at.to_rfc3339()),
    }
}

fn presets_file(dir: &std::path::Path) -> PathBuf {
    dir.join("presets.toml")
}

#[derive(Default, Serialize, Deserialize)]
struct PresetsFile {
    presets: Vec<Preset>,
}

fn load_presets(dir: &std::path::Path) -> Vec<Preset> {
    hs_core::storage::read_toml::<PresetsFile>(&presets_file(dir))
        .map(|f| f.presets)
        .unwrap_or_default()
}

fn save_presets(dir: &std::path::Path, presets: &[Preset]) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    hs_core::storage::write_toml(
        &presets_file(dir),
        &PresetsFile {
            presets: presets.to_vec(),
        },
    )
    .map_err(|e| e.to_string())
}

/// Where a row's message starts: 8 px of margin, then the line number,
/// the time and the level columns (62 + 96 + 52). Pinned columns push it
/// further right and are added on top. Keep in step with `list`.
/// The fixed part of the row before the text: the margin, the time and
/// the level columns; the line-number column comes from
/// [`line_column_width`] and is added at draw time.
const TEXT_COLUMN_X: f32 = 8.0 + 96.0 + 52.0;

/// How wide the line-number column needs to be for a file whose last
/// line is `max_line`: the digits at one monospace glyph each plus a
/// little air, never narrower than two digits. A fixed 62 px left a
/// gulf after a three-digit number and cut a seven-digit one (CR-0033).
pub(crate) fn line_column_width(max_line: u64, glyph: f32) -> f32 {
    let digits = max_line.max(1).ilog10() + 1;
    digits.max(2) as f32 * glyph + 14.0
}

/// A running service's glyph: what kind of host it was found on, since
/// that is what decides how its log is read.
/// A Find Everywhere search in flight or done (docs/tools/logs.md
/// §15.3). The answers arrive from a Job, so the panel can draw while
/// the slower stores are still being asked.
struct FindEverywhere {
    token: String,
    /// Filled by the Job; `None` while it runs.
    answers: Arc<Mutex<Option<Vec<hs_core::search::Answer>>>>,
}

/// Bumped whenever any tab writes the saved sources or the filter
/// presets. Each tab records the value it last read at and reloads when
/// it falls behind, so two Logs tabs can never show different lists -
/// they used to, because each loaded the files once when it was created
/// and nothing told it another tab had saved, renamed, reordered or
/// deleted something (owner's report, 2026-10-24).
///
/// A counter rather than a shared list: the files are the state, loading
/// them is cheap, and every tab already knows how to read them.
static LISTS_VERSION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Say that the saved sources or presets on disk have changed.
fn lists_changed() {
    LISTS_VERSION.fetch_add(1, std::sync::atomic::Ordering::Release);
}

fn lists_version() -> u64 {
    LISTS_VERSION.load(std::sync::atomic::Ordering::Acquire)
}

/// The Windows Event Logs Add Source offers in its channel list; any
/// other log's name can be typed (CR-0112).
const EVENT_LOGS: [&str; 3] = ["Application", "System", "Security"];

/// The key a tab opened from the saved source `name` answers in
/// `saved_item`: the name and where it reads from, as `tab_icon_colour`
/// matches a saved source (BUG-0139).
fn source_item(name: &str, spec: &SourceSpec) -> String {
    format!("logs-source:{name}\u{1f}{}", spec.saved_uri())
}

/// The key of a tab opened from the saved investigation `name`.
fn view_item(name: &str) -> String {
    format!("logs-view:{name}")
}

/// A running service's glyph: what the thing **is** before where it was
/// found, so a row reads "a database" rather than "a container"
/// (owner's request, 2026-10-24). The host's own glyph is the fallback
/// for a kind the table does not know.
/// The sidebar's row colours (CR-0058): one per section, so a running
/// service, an investigation and a preset read apart. Saved sources wear
/// [`source_colour`] instead, one each (CR-0059).
const SERVICE_GREEN: egui::Color32 = egui::Color32::from_rgb(0x22, 0xc5, 0x5e);
const INVESTIGATION_AMBER: egui::Color32 = egui::Color32::from_rgb(0xf5, 0x9e, 0x0b);
const PRESET_PURPLE: egui::Color32 = egui::Color32::from_rgb(0xa8, 0x55, 0xf7);

/// A saved source's colour, from its position in the saved list, so it
/// is the same after a restart and follows the source to its row, its tab
/// and its dashboard card (CR-0059), out of the shared palette of eight
/// (`hs_ui::palette8`, CR-0082).
fn source_colour(position: usize) -> egui::Color32 {
    hs_ui::palette8::by_index(position)
}

/// A glyph in a section's colour, for the shared row.
fn tinted(glyph: &'static str, colour: egui::Color32) -> hs_ui::icons::ConnIcon {
    hs_ui::icons::ConnIcon {
        glyph,
        image: None,
        tint: hs_ui::icons::ConnTint::Brand(colour),
    }
}

fn service_icon(svc: &crate::services::Service) -> &'static str {
    if let Some(icon) = crate::services::icon_for(&svc.kind) {
        return icon;
    }
    host_icon(svc.host)
}

fn host_icon(host: crate::services::Host) -> &'static str {
    use crate::services::Host;
    match host {
        Host::Local => ph::GEAR,
        Host::Container => ph::SHIPPING_CONTAINER,
        Host::Systemd => ph::TREE_STRUCTURE,
        Host::Wsl => ph::LINUX_LOGO,
        Host::Kubernetes => ph::POLYGON,
    }
}

/// A saved log's glyph. A saved source carries no `kind`, so the server
/// is recognised from the text the user gave us - the path or the follow
/// command - through the same `KNOWN` table the Running Service scan
/// uses, which is what makes a saved MySQL log and a running one look
/// alike (owner's request, 2026-10-24). Failing that it falls back to
/// what the source *is*, which is what the spec already answers.
/// What opens the saved source a dashboard card stands for. The card
/// carries the source's address, which only a local file can be opened
/// from: a server, a command or a query needs the whole saved source, as
/// the sidebar sends it. Sent as a file, `logs://http/http://...` was
/// read as a path and failed with "os error 123" (BUG-0117).
fn saved_request(saved: &[SavedSource], uri: &str) -> Option<OpenRequest> {
    source_request(saved.iter().find(|s| s.spec.uri() == uri)?)
}

/// What opens a saved source, whole.
fn source_request(src: &SavedSource) -> Option<OpenRequest> {
    Some(OpenRequest::Text {
        mime: SPEC_MIME.into(),
        body: serde_json::to_string(src).ok()?,
    })
}

fn saved_icon(src: &SavedSource) -> &'static str {
    saved_icon_for(&src.spec)
}

/// Save Filtered's file: one line per record, masked when `mask` is
/// given (the tab's Mask is on), as `leaving` masks text on its way out.
fn write_lines(
    path: &Path,
    lines: &[String],
    mask: Option<&crate::redact::Redactor>,
) -> Result<(), String> {
    let mut out = String::with_capacity(lines.iter().map(|l| l.len() + 1).sum());
    for raw in lines {
        match mask {
            Some(r) => out.push_str(&r.apply(raw)),
            None => out.push_str(raw),
        }
        out.push('\n');
    }
    std::fs::write(path, out).map_err(|e| e.to_string())
}

/// The glyph for a source, from what it points at: a known service gets
/// its own mark, anything else the kind's.
/// Turn the path fragment a log line carries into a file that exists, or
/// `None`.
///
/// Tried in order: as written (an absolute path, or one that happens to
/// resolve from the working directory); beside the log file itself, for a
/// local-file source; then under each saved project root, which is where
/// a build's relative paths belong. Only a path that is a file is
/// returned, so the caller never hands the editor something it cannot
/// open (BUG-0037).
fn resolve_record_path(raw: &str, spec: Option<&SourceSpec>, roots: &[PathBuf]) -> Option<String> {
    let as_given = Path::new(raw);
    if as_given.is_file() {
        return Some(raw.to_string());
    }
    if let Some(SourceSpec::LocalFile { path }) = spec
        && let Some(dir) = Path::new(path).parent()
    {
        let beside = dir.join(as_given);
        if beside.is_file() {
            return Some(beside.to_string_lossy().to_string());
        }
    }
    for root in roots {
        let under = root.join(as_given);
        if under.is_file() {
            return Some(under.to_string_lossy().to_string());
        }
    }
    None
}

/// The connection kind whose product a source is, where its connection is
/// a product's: a Grafana source is a Grafana connection, an
/// Elasticsearch source an Elasticsearch one - whichever of the two
/// products answers (docs/tools/elk.md §3).
fn source_product(spec: &SourceSpec) -> Option<&'static str> {
    match spec {
        SourceSpec::Grafana { .. } => Some("grafana"),
        SourceSpec::Elasticsearch { .. } => Some("elasticsearch"),
        _ => None,
    }
}

/// The product logo a source wears, where its connection is a product's
/// (FEAT-0146, CR-0065).
fn source_mark(spec: &SourceSpec) -> Option<&'static str> {
    hs_ui::icons::product_icon(source_product(spec)?, saved_icon_for(spec)).image
}

/// The icon a saved source's row wears: the product's logo where there is
/// one, else its glyph in the source's rotating colour.
fn source_icon(spec: &SourceSpec, colour: egui::Color32) -> hs_ui::icons::ConnIcon {
    match source_product(spec).filter(|_| source_mark(spec).is_some()) {
        Some(kind) => hs_ui::icons::product_icon(kind, saved_icon_for(spec)),
        None => tinted(saved_icon_for(spec), colour),
    }
}

/// The mark of Add Source's kind at `i` (CR-0114): a product's logo where
/// the kind is a product's (Grafana, Elasticsearch) or a system's
/// (journald on Linux, the Event Log on Windows), else the glyph its saved
/// sources wear, in the rotating colour of its place in the list.
fn add_kind_mark(i: usize, theme: &Theme) -> form::Mark {
    use hs_ui::icons::{conn_icon, os_conn_icon, ph};
    let icon = match i {
        5 => os_conn_icon("linux"),
        6 => os_conn_icon("windows"),
        7 => conn_icon("grafana", ""),
        9 => conn_icon("elasticsearch", ""),
        _ => {
            let glyph = match i {
                0 => ph::FILE_TEXT,
                1 => ph::HARD_DRIVES,
                2 => ph::TERMINAL,
                3 => ph::TERMINAL_WINDOW,
                4 => ph::CLIPBOARD_TEXT,
                _ => ph::GLOBE,
            };
            return form::Mark::glyph(glyph, Some(hs_ui::palette8::by_index(i)));
        }
    };
    form::Mark::conn(icon, theme)
}

/// The mark of Add Filter's kind at `i` (CR-0114): a glyph for what it
/// matches, in the rotating colour of its place in the list.
fn chip_kind_mark(i: usize) -> form::Mark {
    use hs_ui::icons::ph;
    let glyph = match i {
        0 => ph::TEXT_AA,
        1 => ph::ASTERISK,
        2 => ph::WARNING_CIRCLE,
        3 => ph::BRACKETS_CURLY,
        4 => ph::CLOCK_CLOCKWISE,
        _ => ph::CLOCK_COUNTER_CLOCKWISE,
    };
    form::Mark::glyph(glyph, Some(hs_ui::palette8::by_index(i)))
}

fn saved_icon_for(spec: &SourceSpec) -> &'static str {
    // A Grafana source is a source of its own, not a file whose name
    // happens to name a server: its glyph is its own (its labels are
    // searched, not its query). So are an HTTP server's and an
    // Elasticsearch pattern's.
    if matches!(
        spec,
        SourceSpec::Grafana { .. } | SourceSpec::Http { .. } | SourceSpec::Elasticsearch { .. }
    ) {
        return spec.icon();
    }
    let text = match spec {
        SourceSpec::LocalFile { path } | SourceSpec::SshFile { path, .. } => path.as_str(),
        SourceSpec::Command { command, .. } => command.as_str(),
        SourceSpec::K8sPod { pod, .. } => pod.as_str(),
        SourceSpec::Grafana { query, .. } => query.as_str(),
        SourceSpec::Http { url, .. } => url.as_str(),
        SourceSpec::Elasticsearch { index, .. } => index.as_str(),
        SourceSpec::Text { title } => title.as_str(),
        SourceSpec::Merge { .. } => "",
    };
    crate::services::classify(text)
        .and_then(crate::services::icon_for)
        .unwrap_or_else(|| spec.icon())
}

fn status_label(s: &Services, st: &Status) -> String {
    match st {
        Status::Idle => s.t("logs-status-idle"),
        Status::Connecting => s.t("logs-status-connecting"),
        Status::Reading => s.t("logs-status-reading"),
        Status::Following => s.t("logs-status-following"),
        Status::Done => s.t("logs-status-done"),
        Status::Failed(e) => e.clone(),
    }
}

pub(crate) fn human_bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", UNITS[i])
    }
}

/// A column that has nothing to list yet, or could not: a picture and one
/// sentence, in the column it belongs to.
fn column_state(ui: &mut egui::Ui, theme: &Theme, icon: &str, colour: egui::Color32, text: &str) {
    // The same picture and air as the tab's own empty state, inside the
    // pane's margin so a wrapped sentence does not touch the divider.
    form::pane(ui, |ui| {
        ui.add_space(24.0);
        ui.vertical_centered(|ui| {
            ui.label(egui::RichText::new(icon).size(40.0).color(colour));
            ui.add_space(form::PANE_GAP);
            ui.add(egui::Label::new(egui::RichText::new(text).color(theme.text_muted)).wrap());
        });
    });
}

/// A record's time as the list shows it.
fn time_text(r: &Record, local: bool) -> String {
    match r.ts {
        Some(ts) if local => ts
            .with_timezone(&chrono::Local)
            .format("%H:%M:%S%.3f")
            .to_string(),
        Some(ts) => ts.format("%H:%M:%S%.3f").to_string(),
        None => String::new(),
    }
}

/// One line of a record for the list: the first line, cut at 4 k chars,
/// masked when Mask Secrets is on so the list shows what would leave the
/// tab (docs/tools/logs.md §15.4). Masking runs on the one line that is
/// drawn, not on the whole record, so a long stack trace costs nothing.
/// How many consecutive repeats it takes before a run is worth folding.
/// Two is not a pattern; three reads as one.
const MIN_RUN: usize = 3;

fn one_line(r: &Record, red: Option<&crate::redact::Redactor>) -> String {
    let first = r.raw.lines().next().unwrap_or("");
    let mut s: String = first.chars().take(4000).collect();
    if let Some(red) = red {
        s = red.apply(&s);
    }
    let more = r.raw.lines().count().saturating_sub(1);
    if more > 0 {
        s.push_str(&format!("  ⏎ +{more}"));
    }
    s
}

impl Tool for LogsTool {
    fn descriptor(&self) -> &ToolDescriptor {
        &DESCRIPTOR
    }

    fn title(&self) -> Cow<'_, str> {
        if self.is_home {
            return Cow::Borrowed("Logs");
        }
        if !self.state.saved_name.is_empty() {
            return Cow::Borrowed(&self.state.saved_name);
        }
        match &self.state.spec {
            Some(spec) => Cow::Owned(spec.label()),
            None => Cow::Borrowed("Logs"),
        }
    }

    /// Alerts that arrived while the tab was not in front (§10).
    fn tab_title_prefix(&self) -> Option<(String, egui::Color32)> {
        if self.is_home || self.state.spec.is_none() {
            return None;
        }
        self.scan_alerts();
        let n = self.alerts.lock().unseen;
        (n > 0).then(|| {
            (
                format!("{} {n}", ph::BELL_RINGING),
                egui::Color32::from_rgb(235, 170, 60),
            )
        })
    }

    /// A tab showing a saved source wears that source's colour, as its
    /// sidebar row and dashboard card do (CR-0059).
    fn tab_icon_colour(&self) -> Option<egui::Color32> {
        if self.is_home || self.state.saved_name.is_empty() {
            return None;
        }
        let uri = self.state.spec.as_ref().map(SourceSpec::saved_uri)?;
        self.saved
            .iter()
            .position(|src| src.name == self.state.saved_name && src.spec.saved_uri() == uri)
            .map(source_colour)
    }

    /// A source's own glyph - the one its sidebar row, dashboard card and
    /// header band wear - rather than the activity's scroll.
    fn tab_icon(&self) -> Option<&'static str> {
        if self.is_home {
            return None;
        }
        self.state.spec.as_ref().map(saved_icon_for)
    }

    /// A product's source tab wears that product's logo (FEAT-0146).
    fn tab_icon_uri(&self) -> Option<String> {
        if self.is_home {
            return None;
        }
        self.state
            .spec
            .as_ref()
            .and_then(source_mark)
            .map(String::from)
    }

    fn subtitle(&self) -> Option<String> {
        self.state.spec.as_ref().map(|s| {
            if self.conn_name.is_empty() {
                s.describe()
            } else {
                format!("{} · {}", self.conn_name, s.describe())
            }
        })
    }

    fn current_uri(&self) -> Option<String> {
        if self.is_home {
            return None;
        }
        self.state.spec.as_ref().map(SourceSpec::uri)
    }

    /// A tab opened from a saved source or investigation, so deleting
    /// it closes the tab (BUG-0139). A tab opened by hand on the same
    /// file has no saved name and stays.
    fn saved_item(&self) -> Option<String> {
        if self.is_home || self.state.saved_name.is_empty() {
            return None;
        }
        if self.state.saved_view {
            return Some(view_item(&self.state.saved_name));
        }
        let spec = self.state.spec.as_ref()?;
        Some(source_item(&self.state.saved_name, spec))
    }

    fn uri_affinity(&self, _uri: &str) -> Option<u8> {
        // An empty tab takes any source; a tab with one leaves it to a
        // new tab. The dashboard takes nothing: a home tab that answers
        // here swallows every request for the activity.
        (!self.is_home && self.state.spec.is_none()).then_some(1)
    }

    fn wants_home_tab(&self) -> bool {
        true
    }

    fn home_is_dashboard(&self) -> bool {
        true
    }

    fn set_home_tab(&mut self, home: bool, _services: &Services) {
        self.is_home = home;
    }

    fn save_state(&self) -> serde_json::Value {
        serde_json::to_value(&self.state).unwrap_or(serde_json::Value::Null)
    }

    /// A closing tab stops being searchable. The registry holds its
    /// records weakly, so this is not strictly required - but doing it
    /// here means the entry goes at the moment the tab does rather than
    /// whenever something next sweeps the list.
    ///
    /// `on_close` has no `Services`, so the Problems this tab posted are
    /// cleared by the shell's own tab bookkeeping instead; see
    /// `Problems::clear_from`.
    fn on_close(&mut self) -> hs_core::tool::CloseDecision {
        if let Some(spec) = &self.state.spec {
            crate::searcher::unregister_tab(&spec.uri());
        }
        hs_core::tool::CloseDecision::Close
    }

    fn open(&mut self, item: OpenRequest, cx: &mut ToolContext) -> bool {
        match item {
            OpenRequest::File { uri, .. } => {
                let path = uri.strip_prefix("file://").unwrap_or(&uri).to_string();
                self.open_spec(
                    cx.services,
                    SourceSpec::LocalFile { path },
                    Format::Auto,
                    2000,
                    None,
                );
                true
            }
            OpenRequest::Text { mime, body } if mime == GOTO_MIME => {
                // By line number, not by position: the window drops its
                // oldest records, so a position means a different record
                // ten minutes later.
                let Ok(line) = body.trim().parse::<u64>() else {
                    return false;
                };
                let sh = self.shared.lock();
                let found = self
                    .filtered
                    .iter()
                    .position(|&i| sh.records.get(i).is_some_and(|r| r.line == line));
                drop(sh);
                match found {
                    Some(pos) => {
                        self.scroll_to = Some(pos);
                        self.selected = self.filtered.get(pos).copied();
                        // Following would scroll straight back to the
                        // newest line and undo the jump.
                        self.state.follow = false;
                        true
                    }
                    // The record has been filtered out or has aged out of
                    // the window; saying so beats silently doing nothing.
                    None => {
                        cx.toast(ToastLevel::Info, cx.services.t("logs-not-listed"));
                        false
                    }
                }
            }
            OpenRequest::Text { mime, body } if mime == SPEC_MIME => {
                match serde_json::from_str::<SavedSource>(&body) {
                    Ok(s) => {
                        let name = s.name.clone();
                        self.open_spec(cx.services, s.spec, s.format, s.tail_lines, None);
                        // After, because opening clears it: the tab takes
                        // the name the user gave the saved log, not the
                        // file's own.
                        self.state.saved_name = name;
                        true
                    }
                    Err(_) => false,
                }
            }
            OpenRequest::Text { body, .. } => {
                let title = body
                    .lines()
                    .next()
                    .unwrap_or("Pasted")
                    .chars()
                    .take(32)
                    .collect::<String>();
                self.open_spec(
                    cx.services,
                    SourceSpec::Text { title },
                    Format::Auto,
                    2000,
                    Some(body),
                );
                true
            }
            _ => false,
        }
    }

    fn commands(&self) -> Vec<CommandDescriptor> {
        let c = |id: &str, title: &str| CommandDescriptor {
            id: id.into(),
            title: title.into(),
            shortcut_action: None,
        };
        vec![
            c("logs.open_file", "Logs: Open File…"),
            c("logs.open_dump", "Logs: Open Thread Dump…"),
            c("logs.add_source", "Logs: Add Source…"),
            c("logs.merge", "Logs: Merge Saved Sources…"),
            c("logs.statistics", "Logs: Toggle Statistics"),
            CommandDescriptor {
                shortcut_action: Some("logs.patterns".into()),
                ..c("logs.patterns", "Logs: Toggle Patterns")
            },
            c("logs.paste", "Logs: Paste Text…"),
            c("logs.follow", "Logs: Toggle Follow"),
            c("logs.pause", "Logs: Pause / Resume"),
            c("logs.find", "Logs: Find"),
            c("logs.chip", "Logs: Add Filter"),
            c("logs.bookmark", "Logs: Bookmark Record"),
            c("logs.jump", "Logs: Jump to Time"),
            c("logs.ai", "Logs: AI Assistant"),
            c("logs.save_filtered", "Logs: Save Filtered Output…"),
            c("logs.save_investigation", "Logs: Save Investigation…"),
            c("logs.highlights", "Logs: Highlight Rules…"),
            c("logs.find_everywhere", "Logs: Find Everywhere"),
            c("logs.timeline", "Logs: Open Timeline Here"),
            c("logs.clear_chips", "Logs: Clear Filters"),
            c("logs.load_older", "Logs: Load Older"),
            c("logs.open_kibana", "Logs: Open in Kibana"),
            c("logs.toggle_folders", "Logs: Toggle Folder Column"),
            c("logs.refresh_folders", "Logs: Refresh Folders"),
        ]
    }

    fn run_command(&mut self, id: &str, cx: &mut ToolContext) -> bool {
        match id {
            "logs.open_file" => {
                self.pick_and_open(Format::Auto);
                true
            }
            // A dump is read as a dump even when the file is called
            // `.txt` and detection would have to guess (owner's request,
            // 2026-10-24).
            "logs.open_dump" => {
                self.pick_and_open(Format::ThreadDump);
                true
            }
            "logs.find_everywhere" => {
                match self.id_token() {
                    Some(token) => self.find_everywhere(&token, cx.services),
                    // Nothing that looks like a correlation id: saying
                    // so beats an empty panel.
                    None => cx.toast(ToastLevel::Info, cx.services.t("logs-no-id-token")),
                }
                true
            }
            "logs.timeline" => {
                let at = self
                    .selected
                    .and_then(|i| self.shared.lock().records.get(i)?.ts);
                match at {
                    Some(at) => cx.actions.push(timeline_at(at)),
                    None => cx.toast(ToastLevel::Info, cx.services.t("logs-no-time")),
                }
                true
            }
            "logs.highlights" => {
                self.highlights_open = true;
                true
            }
            "logs.merge" => {
                self.sync_lists();
                self.merge_pick =
                    Some(self.saved.iter().map(|s| (s.name.clone(), false)).collect());
                true
            }
            "logs.statistics" => {
                self.stats_open = !self.stats_open;
                true
            }
            "logs.patterns" => {
                self.patterns = match self.patterns {
                    Some(_) => None,
                    None => Some(PatternPanel::default()),
                };
                true
            }
            "logs.save_investigation" => {
                if self.state.spec.is_some() {
                    let suggested = if self.state.saved_name.is_empty() {
                        self.state
                            .spec
                            .as_ref()
                            .map(|sp| sp.label())
                            .unwrap_or_default()
                    } else {
                        self.state.saved_name.clone()
                    };
                    self.new_view = Some((suggested, String::new()));
                }
                true
            }
            "logs.add_source" => {
                self.add = Some(AddSource {
                    tail_lines: 2000,
                    ..Default::default()
                });
                true
            }
            "logs.paste" => {
                self.add = Some(AddSource {
                    kind: 4,
                    tail_lines: 2000,
                    ..Default::default()
                });
                true
            }
            "logs.follow" => {
                self.toggle_follow();
                true
            }
            "logs.load_older" => {
                self.load_older(cx.services);
                true
            }
            "logs.open_kibana" => {
                self.open_kibana(cx);
                true
            }
            "logs.toggle_folders" => {
                self.state.browse_open = !self.state.browse_open;
                true
            }
            "logs.refresh_folders" => {
                self.browse.refresh(cx.services);
                true
            }
            "logs.pause" => {
                self.paused = !self.paused;
                true
            }
            "logs.find" => {
                self.find.open = true;
                true
            }
            "logs.chip" => {
                self.new_chip = Some(NewChip {
                    level: Level::Warn,
                    ..Default::default()
                });
                true
            }
            "logs.bookmark" => {
                self.toggle_bookmark();
                true
            }
            "logs.jump" => {
                self.jump = Some(String::new());
                true
            }
            "logs.ai" => {
                self.assistant.toggle("Logs");
                true
            }
            "logs.save_filtered" => {
                self.save_filtered();
                true
            }
            "logs.clear_chips" => {
                self.state.chips.clear();
                self.chips_changed();
                true
            }
            _ => false,
        }
    }

    /// What this tab is following: the source, the command behind it,
    /// the file it reads and the host it reads from.
    ///
    /// Each kind of source answers a different subset - a local file has
    /// a path and no session, a command has a command and maybe a host,
    /// a pod has neither - and the band leaves out whatever is empty.
    fn header(&self) -> Option<hs_core::tool::ToolHeader> {
        let spec = self.state.spec.as_ref()?;
        let mut command = String::new();
        let mut path = String::new();
        match spec {
            SourceSpec::LocalFile { path: p } => path = p.clone(),
            SourceSpec::SshFile { path: p, .. } => path = p.clone(),
            SourceSpec::Command { command: c, .. } => command = c.clone(),
            SourceSpec::K8sPod {
                namespace,
                pod,
                container,
                ..
            } => {
                command = if container.is_empty() {
                    format!("{namespace}/{pod}")
                } else {
                    format!("{namespace}/{pod}/{container}")
                };
            }
            SourceSpec::Grafana {
                datasource, query, ..
            } => {
                command = datasource.clone();
                path = query.clone();
            }
            SourceSpec::Http { url, file, .. } => {
                command = url.clone();
                path = crate::http::percent_decode(file);
            }
            SourceSpec::Elasticsearch { index, query, .. } => {
                command = index.clone();
                path = query.clone();
            }
            SourceSpec::Text { .. } => {}
            SourceSpec::Merge { parts } => {
                command = parts
                    .iter()
                    .map(|p| p.label.clone())
                    .collect::<Vec<_>>()
                    .join(" + ");
            }
        }
        // The source's glyph in its rotating colour, as its tab and
        // sidebar row wear it (CR-0059).
        let mut head = hs_core::tool::ToolHeader::new(saved_icon_for(spec), spec.label());
        // A product's source leads with its logo (CR-0036).
        if let Some(uri) = source_mark(spec) {
            head = head.icon_image(uri);
        }
        if let Some(c) = self.tab_icon_colour() {
            head = head.icon_hex(hs_ui::theme::to_hex(c));
        }
        let (first, second) = match spec {
            SourceSpec::Grafana { .. } => ("Data Source", "Query"),
            SourceSpec::Http { .. } => ("Server", "File"),
            SourceSpec::Elasticsearch { .. } => ("Index Pattern", "Query"),
            _ => ("Command", "Path"),
        };
        // An HTTP server's file says how large it is (§22).
        let size = match spec {
            SourceSpec::Http { .. } => self
                .shared
                .lock()
                .http
                .as_ref()
                .filter(|h| !h.url.is_empty())
                .map(|h| human_bytes(h.size))
                .unwrap_or_default(),
            _ => String::new(),
        };
        Some(
            head.fact(first, command)
                .fact(second, path)
                .fact(
                    if self.session_user.is_empty() {
                        "Host"
                    } else {
                        "Session"
                    },
                    self.session_label.clone(),
                )
                .fact("Size", size),
        )
    }

    fn sidebar(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) -> bool {
        let s = cx.services.clone();
        let theme = Theme::from_settings(&s.settings.read().appearance);
        self.sync_lists();
        form::header_bar(ui, &theme, |ui| {
            ui.label(egui::RichText::new(s.t("tool-logs")).strong().size(15.0));
        });
        ui.horizontal_wrapped(|ui| {
            if form::icon_button(ui, &theme, ph::FOLDER_OPEN, 16.0, false)
                .tip(s.t("logs-open-file"))
                .clicked()
            {
                self.run_command("logs.open_file", cx);
            }
            if form::icon_button(ui, &theme, ph::TREE_STRUCTURE, 16.0, false)
                .tip(s.t("logs-open-dump"))
                .clicked()
            {
                self.run_command("logs.open_dump", cx);
            }
            if form::icon_button(ui, &theme, ph::PLUS, 16.0, false)
                .tip(s.t("logs-add-source"))
                .clicked()
            {
                self.run_command("logs.add_source", cx);
            }
            if form::icon_button(ui, &theme, ph::ROWS, 16.0, false)
                .tip(s.t("logs-merge"))
                .clicked()
            {
                self.run_command("logs.merge", cx);
            }
            if form::icon_button(ui, &theme, ph::CLIPBOARD_TEXT, 16.0, false)
                .tip(s.t("logs-paste"))
                .clicked()
            {
                self.run_command("logs.paste", cx);
            }
            // Never wider than what is left, so the panel is not pushed
            // out by its own filter box.
            let room = (ui.available_width() - 8.0).max(60.0);
            ui.add(
                hs_ui::form::line_edit(&mut self.sidebar_filter)
                    .hint_text(s.t("logs-filter-sources"))
                    .desired_width(room),
            );
        });
        ui.add_space(4.0);
        // The column is four stacked sections, each taking a fixed share
        // of it and scrolling on its own, so a long list never pushes the
        // others off the bottom: saved logs 30%, Running Services 30%,
        // Investigations 20%, Filter Presets 20% (owner's requirement,
        // 2026-10-26). The floors keep each section usable in a short
        // window even when that costs the percentages.
        let col_h = ui.available_height();
        let saved_height = (col_h * 0.30).max(90.0);
        let services_height = (col_h * 0.30).max(90.0);
        let views_height = (col_h * 0.20).max(70.0);
        let presets_height = (col_h * 0.20).max(70.0);
        // A flat list the user arranges themselves. It used to be grouped
        // by the environment of each source's connection, which said the
        // same thing twice: the environment is chosen in the title bar and
        // every tab already follows it (owner's request, 2026-10-23).
        let needle = self.sidebar_filter.to_lowercase();
        // Each with its colour from its place in the whole list, not the
        // filtered one, so filtering does not repaint it (CR-0059).
        let (shown, colours): (Vec<SavedSource>, Vec<egui::Color32>) = self
            .saved
            .iter()
            .enumerate()
            .filter(|(_, src)| needle.is_empty() || src.name.to_lowercase().contains(&needle))
            .map(|(i, src)| (src.clone(), source_colour(i)))
            .unzip();
        let current_uri = self.state.spec.as_ref().map(SourceSpec::uri);
        let mut open: Option<SavedSource> = None;
        let mut edit: Option<SavedSource> = None;
        let mut delete: Option<String> = None;
        let mut moved: Option<(usize, usize)> = None;
        egui::ScrollArea::vertical()
            .id_salt("logs-sources")
            .auto_shrink([false, false])
            .max_height(saved_height)
            .show(ui, |ui| {
                if self.saved.is_empty() {
                    form::note(ui, &theme, hs_ui::icons::INFO, &s.t("logs-no-sources"));
                }
                // The grip is the drag source, as in every other activity's
                // list; the row itself stays clickable.
                let mut reorder = hs_ui::reorder::Reorder::new("logs-sources");
                for (i, src) in shown.iter().enumerate() {
                    reorder.row(ui, i, |ui| {
                        let live = current_uri.as_deref() == Some(src.spec.uri().as_str());
                        let r = form::conn_list_row(
                            ui,
                            &theme,
                            live,
                            source_icon(&src.spec, colours[i]),
                            &src.name,
                            Some(&src.spec.describe()),
                        );
                        if r.clicked() {
                            open = Some(src.clone());
                        }
                        let del = s.t("logs-delete-source");
                        let open_label = s.t("logs-open-source");
                        let edit_label = s.t("logs-edit-source");
                        r.context_menu(|ui| {
                            if ui
                                .button(format!("{} {open_label}", ph::ARROW_SQUARE_OUT))
                                .clicked()
                            {
                                open = Some(src.clone());
                                ui.close();
                            }
                            if ui
                                .button(format!("{} {edit_label}", ph::PENCIL_SIMPLE))
                                .clicked()
                            {
                                edit = Some(src.clone());
                                ui.close();
                            }
                            if ui.button(format!("{} {del}", ph::TRASH)).clicked() {
                                delete = Some(src.name.clone());
                                ui.close();
                            }
                        });
                    });
                    ui.add_space(2.0);
                }
                moved = reorder.finish(ui, theme.accent);
            });
        if let Some((from, to)) = moved
            && from < shown.len()
        {
            // The order is the whole saved list's, not the filtered view's,
            // so a move made while filtering still means what it looks like.
            let name = shown[from].name.clone();
            let before = shown.get(to).map(|s| s.name.clone());
            self.reorder_saved(&name, before.as_deref(), cx);
        }
        if let Some(src) = edit {
            self.add = AddSource::editing(&src);
        }
        if let Some(src) = open {
            // One tab per saved log (owner's request, 2026-10-23): a log
            // that is already open is focused rather than opened twice.
            let want = src.spec.uri();
            let existing = s
                .open_tabs
                .of("logs")
                .into_iter()
                .find(|t| t.uri.as_deref() == Some(want.as_str()))
                .map(|t| t.id);
            match existing {
                Some(id) => cx
                    .actions
                    .push(hs_core::tool::Action::FocusTab { tab_id: id }),
                None => cx.open_new_tab(
                    "logs",
                    Some(OpenRequest::Text {
                        mime: SPEC_MIME.into(),
                        body: serde_json::to_string(&src).unwrap_or_default(),
                    }),
                ),
            }
        }

        if let Some(name) = delete {
            self.confirm_delete = Some(name);
        }
        ui.separator();
        self.running_services(ui, cx, &theme, services_height);
        ui.separator();
        egui::ScrollArea::vertical()
            .id_salt("logs-investigations")
            .auto_shrink([false, false])
            .max_height(views_height)
            .show(ui, |ui| {
                self.investigations_section(ui, cx, &theme);
            });
        ui.separator();
        ui.label(
            egui::RichText::new(s.t("logs-presets"))
                .small()
                .strong()
                .color(theme.text_muted),
        );
        let mut apply: Option<Vec<Chip>> = None;
        let mut remove: Option<usize> = None;
        egui::ScrollArea::vertical()
            .id_salt("logs-presets")
            .auto_shrink([false, false])
            .max_height(presets_height)
            .show(ui, |ui| {
                if self.presets.is_empty() {
                    form::hint(ui, &theme, &s.t("logs-no-presets"));
                }
                for (i, p) in self.presets.iter().enumerate() {
                    let r = form::conn_list_row(
                        ui,
                        &theme,
                        false,
                        tinted(ph::FUNNEL, PRESET_PURPLE),
                        &p.name,
                        None,
                    );
                    if r.clicked() {
                        apply = Some(p.chips.clone());
                    }
                    let del = s.t("logs-delete-preset");
                    r.context_menu(|ui| {
                        if ui.button(format!("{} {del}", ph::TRASH)).clicked() {
                            remove = Some(i);
                            ui.close();
                        }
                    });
                }
            });
        if let Some(chips) = apply {
            self.state.chips = chips;
            self.chips_changed();
        }
        if remove.is_some() {
            self.confirm_preset = remove;
        }
        let mut remove = None;
        if let Some(i) = self.confirm_preset
            && let Some(p) = self.presets.get(i)
        {
            match hs_ui::dialog::confirm(
                ui.ctx(),
                &theme,
                "logs-delete-preset",
                &s.t("logs-delete-preset"),
                &s.i18n
                    .t_args("logs-delete-preset-confirm", &[("name", &p.name)]),
                &format!("{} {}", ph::TRASH, s.t("logs-delete-preset")),
                &s.t("cancel"),
                true,
            ) {
                hs_ui::dialog::DialogResult::Ok => {
                    remove = Some(i);
                    self.confirm_preset = None;
                }
                hs_ui::dialog::DialogResult::Cancel => self.confirm_preset = None,
                hs_ui::dialog::DialogResult::Open => {}
            }
        } else {
            self.confirm_preset = None;
        }
        if let Some(i) = remove {
            self.presets.remove(i);
            lists_changed();
            self.lists_at = lists_version();
            if let Err(e) = save_presets(&self.logs_dir, &self.presets) {
                cx.toast(ToastLevel::Error, e);
            }
        }
        if let Some(name) = self.confirm_delete.clone() {
            match hs_ui::dialog::confirm(
                ui.ctx(),
                &theme,
                "logs-delete-source",
                &s.t("logs-delete-source"),
                &s.i18n
                    .t_args("logs-delete-source-confirm", &[("name", &name)]),
                &format!("{} {}", ph::TRASH, s.t("logs-delete-source")),
                &s.t("cancel"),
                true,
            ) {
                hs_ui::dialog::DialogResult::Ok => {
                    self.confirm_delete = None;
                    if let Some(src) = self.saved.iter().find(|x| x.name == name).cloned() {
                        match src.delete(&self.logs_dir) {
                            // Its tabs go with it (BUG-0139).
                            Ok(()) => cx.actions.push(Action::CloseTabsShowing {
                                item: source_item(&src.name, &src.spec),
                            }),
                            Err(e) => cx.toast(ToastLevel::Error, e.to_string()),
                        }
                        lists_changed();
                        self.saved = SavedSource::load_all(&self.logs_dir);
                        self.lists_at = lists_version();
                    }
                }
                hs_ui::dialog::DialogResult::Cancel => self.confirm_delete = None,
                hs_ui::dialog::DialogResult::Open => {}
            }
        }
        true
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        let s = cx.services;
        let theme = Theme::from_settings(&s.settings.read().appearance);
        let (status, bytes, lines, format) = {
            let sh = self.shared.lock();
            (sh.status.clone(), sh.bytes, sh.lines, sh.format)
        };
        let dot = match status {
            Status::Following => theme.success,
            Status::Reading | Status::Connecting => theme.warning,
            Status::Failed(_) => theme.error,
            Status::Done | Status::Idle => theme.text_muted,
        };
        // A browse column's toggle is the toolbar's first item (CR-0073).
        if matches!(self.state.spec, Some(SourceSpec::Http { .. })) {
            hs_ui::toolbar::toggle(
                ui,
                &theme,
                &mut self.state.browse_open,
                ph::SIDEBAR_SIMPLE,
                &s.t("logs-http-folders"),
            )
            .tip(s.t("logs-http-folders-tip"));
        }
        // An HTTP server's tab says what went wrong in its right column,
        // and an Elasticsearch one in its pane, so the chip names the
        // state and keeps the sentence for a hover; and before a file is
        // picked an HTTP server has a source, only no file yet.
        match (&self.state.spec, &status) {
            (
                Some(SourceSpec::Http { .. } | SourceSpec::Elasticsearch { .. }),
                Status::Failed(e),
            ) => {
                hs_ui::toolbar::status(ui, &theme, dot, "●", &s.t("logs-status-failed"))
                    .tip(hs_core::fmt::sentence(e));
            }
            (Some(SourceSpec::Http { file, .. }), Status::Idle) if file.is_empty() => {
                hs_ui::toolbar::status(ui, &theme, dot, "●", &s.t("logs-status-no-file"));
            }
            _ => {
                hs_ui::toolbar::status(ui, &theme, dot, "●", &status_label(s, &status));
            }
        }
        if self.state.spec.is_some() {
            ui.separator();
            let counts_bytes = self
                .state
                .spec
                .as_ref()
                .is_some_and(SourceSpec::counts_bytes);
            hs_ui::toolbar::label(
                ui,
                egui::RichText::new(size_facet(counts_bytes, bytes, lines, &s.t("logs-lines")))
                    .small()
                    .color(theme.text_muted),
            );
            ui.separator();
            if hs_ui::toolbar::tab(
                ui,
                &theme,
                self.state.follow,
                ph::ARROW_LINE_DOWN,
                &s.t("logs-follow"),
            )
            .tip(s.t("logs-follow-tip"))
            .clicked()
            {
                self.toggle_follow();
            }
            if hs_ui::toolbar::tab(
                ui,
                &theme,
                self.paused,
                if self.paused { ph::PLAY } else { ph::PAUSE },
                &s.t("logs-pause"),
            )
            .tip(s.t("logs-pause-tip"))
            .clicked()
            {
                self.paused = !self.paused;
            }
            if self.older_available() {
                let label = if self.older_running {
                    s.t("logs-loading-older")
                } else {
                    s.t("logs-load-older")
                };
                let (can, why) = self.older_state(s);
                if hs_ui::toolbar::btn_enabled(
                    ui,
                    &theme,
                    can && !self.older_running,
                    ph::ARROW_UP,
                    &label,
                )
                .tip(why.clone())
                .tip_disabled(why)
                .clicked()
                {
                    self.load_older(s);
                }
            }
            ui.separator();
            hs_ui::toolbar::label(ui, s.t("logs-format"));
            let mut chosen = self.state.format;
            egui::ComboBox::from_id_salt("logs-format")
                .selected_text(if chosen == Format::Auto {
                    format!(
                        "{} ({})",
                        s.t(Format::Auto.label_key()),
                        s.t(format.label_key())
                    )
                } else {
                    s.t(chosen.label_key())
                })
                .show_ui(ui, |ui| {
                    for f in Format::ALL {
                        hs_ui::form::selectable_value(ui, &mut chosen, f, s.t(f.label_key()));
                    }
                });
            if chosen != self.state.format {
                self.state.format = chosen;
                self.start(s);
            }
            // Second row: what the list shows, rather than what it is
            // following (owner's requirement, 2026-10-27).
            hs_ui::toolbar::row_break(ui, &theme);
            if hs_ui::toolbar::tab(
                ui,
                &theme,
                self.state.local_time,
                ph::CLOCK,
                &s.t("logs-local-time"),
            )
            .tip(s.t("logs-local-time-tip"))
            .clicked()
            {
                self.state.local_time = !self.state.local_time;
            }
            // Mask Secrets governs the view and every export at once, so
            // what is on screen is what would leave the tab.
            if hs_ui::toolbar::tab(
                ui,
                &theme,
                self.state.mask,
                ph::EYE_SLASH,
                &s.t("logs-mask"),
            )
            .tip(s.t("logs-mask-tip"))
            .clicked()
            {
                self.state.mask = !self.state.mask;
            }
            if hs_ui::toolbar::btn_enabled(
                ui,
                &theme,
                self.selected.is_some(),
                ph::MAGNIFYING_GLASS_PLUS,
                &s.t("logs-find-everywhere"),
            )
            .tip(s.t("logs-find-everywhere-tip"))
            .clicked()
            {
                self.run_command("logs.find_everywhere", cx);
            }
            if hs_ui::toolbar::btn(ui, &theme, ph::HIGHLIGHTER, &s.t("logs-highlights"))
                .tip(s.t("logs-highlights-hint"))
                .clicked()
            {
                self.highlights_open = true;
            }
            if hs_ui::toolbar::tab(
                ui,
                &theme,
                self.state.chart_open,
                ph::CHART_BAR,
                &s.t("logs-chart"),
            )
            .tip(s.t("logs-chart-tip"))
            .clicked()
            {
                self.state.chart_open = !self.state.chart_open;
            }
            if hs_ui::toolbar::tab(
                ui,
                &theme,
                self.stats_open,
                ph::CHART_PIE,
                &s.t("logs-statistics"),
            )
            .tip(s.t("logs-statistics-tip"))
            .clicked()
            {
                self.stats_open = !self.stats_open;
            }
            if hs_ui::toolbar::tab(
                ui,
                &theme,
                self.patterns.is_some(),
                ph::STACK,
                &s.t("logs-patterns"),
            )
            .tip(s.t("logs-patterns-tip"))
            .clicked()
            {
                self.run_command("logs.patterns", cx);
            }
            if hs_ui::toolbar::tab(
                ui,
                &theme,
                self.state.collapse,
                ph::ARROWS_IN_LINE_VERTICAL,
                &s.t("logs-collapse"),
            )
            .tip(s.t("logs-collapse-tip"))
            .clicked()
            {
                self.state.collapse = !self.state.collapse;
                self.expanded.clear();
                self.rows.clear();
                self.rows_upto = 0;
                self.rows_collapse = !self.state.collapse;
                self.rebuild_rows();
            }
            // Third row: what leaves the tab.
            hs_ui::toolbar::row_break(ui, &theme);
            if hs_ui::toolbar::btn(ui, &theme, ph::FLOPPY_DISK, &s.t("logs-save-source"))
                .tip(s.t("logs-save-source-tip"))
                .clicked()
            {
                let name = self
                    .state
                    .spec
                    .as_ref()
                    .map(|x| x.label())
                    .unwrap_or_default();
                match self.save_source(&name) {
                    Ok(()) => cx.toast(ToastLevel::Success, s.t("logs-source-saved")),
                    Err(e) => cx.toast(ToastLevel::Error, e),
                }
            }
            if hs_ui::toolbar::btn(ui, &theme, ph::DOWNLOAD_SIMPLE, &s.t("logs-save-filtered"))
                .clicked()
            {
                self.run_command("logs.save_filtered", cx);
            }
            if hs_ui::toolbar::btn(ui, &theme, ph::ARROWS_CLOCKWISE, &s.t("logs-reopen"))
                .tip(s.t("logs-reopen-tip"))
                .clicked()
            {
                self.start(s);
            }
            // Open in Kibana leaves the tab too: an Elasticsearch source's,
            // drawn disabled with its reason when it cannot act (§7).
            // Worded when the link's state changes, not every frame.
            if let Some(SourceSpec::Elasticsearch { index, .. }) = &self.state.spec {
                let key = kibana_key(&self.kibana);
                if self.kibana_tip.as_ref().is_none_or(|(k, _, _)| *k != key) {
                    let (can, tip, args) = kibana_button(&self.kibana.lock(), index);
                    let args: Vec<(&str, &str)> =
                        args.iter().map(|(k, v)| (*k, v.as_str())).collect();
                    self.kibana_tip = Some((key, can, s.i18n.t_args(tip, &args)));
                }
            } else {
                self.kibana_tip = None;
            }
            if let Some((_, can, why)) = self.kibana_tip.clone()
                && hs_ui::toolbar::btn_enabled(
                    ui,
                    &theme,
                    can,
                    ph::ARROW_SQUARE_OUT,
                    &s.t("logs-open-kibana"),
                )
                .tip(why.clone())
                .tip_disabled(why)
                .clicked()
            {
                self.run_command("logs.open_kibana", cx);
            }
        }
        // The assistant is the same control in every tool, so it sits in
        // the same place: hard right of the toolbar. Not on the dashboard,
        // which has no record to discuss and draws no column, so the
        // control there would be a toggle that does nothing.
        if !cx.is_home {
            hs_ui::toolbar::hard_right(ui, |ui| {
                if hs_ui::toolbar::btn(ui, &theme, ph::SPARKLE, &s.t("ai-assistant"))
                    .tip(s.t("ai-shared-button-tip"))
                    .clicked()
                {
                    self.assistant.toggle("Logs");
                }
            });
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        let s = cx.services.clone();
        let theme = Theme::from_settings(&s.settings.read().appearance);
        self.is_home = cx.is_home;
        self.take_file_answer(cx);
        self.dialogs(ui, cx, &theme);
        self.drain_older(cx);
        if cx.is_home {
            self.dashboard(ui, cx);
            return;
        }
        if self.state.spec.is_none() {
            self.empty_state(ui, cx, &theme);
            return;
        }
        self.keys(ui, cx);
        self.sync_lists();
        self.refilter();
        self.report_problems(&s);
        // In front: alerts are toasts, and the badge count is spent.
        self.scan_alerts();
        let toasts = {
            let mut a = self.alerts.lock();
            a.unseen = 0;
            std::mem::take(&mut a.toasts)
        };
        for t in toasts {
            cx.toast(
                ToastLevel::Warning,
                s.i18n.t_args("logs-alert-toast", &[("text", &t)]),
            );
        }
        // The column's rectangle is taken out of the tab first, so the
        // list lays out in what is left; it is drawn last, as every other
        // tool draws it, so nothing of the tool paints over it.
        let (mut content, assistant_rect) =
            hs_ui::ai_assistant::split_for_assistant(ui, self.assistant.open);
        let outer = ui;
        let ui = &mut content;
        if self.http_column(ui, cx, &theme) || self.elastic_state(ui, &s, &theme) {
            self.assistant_column(outer, assistant_rect, cx);
            return;
        }
        self.chip_row(ui, &s, &theme);
        self.thread_summary(ui, &s, &theme);
        self.time_strip(ui, &s, &theme);
        self.statistics_panel(ui, &s, &theme);
        self.highlights_editor(ui, cx, &theme);
        self.find_everywhere_panel(ui, cx, &theme);
        self.diff_panel(ui, &s, &theme);
        self.patterns_panel(ui, &s, &theme);
        // In a low window the list, a record's detail and Patterns do not all
        // fit; the detail then waits until Patterns is closed.
        let room = self.patterns.is_none() || ui.available_height() >= 240.0;
        if self.state.detail_open && self.selected.is_some() && room {
            egui::Panel::bottom("logs-detail")
                .default_size(200.0)
                .size_range(100.0..=(ui.available_height() * 0.6).max(100.0))
                .resizable(true)
                .show(ui, |ui| self.detail(ui, cx, &theme));
        }
        self.status_line(ui, &s, &theme);
        self.list(ui, &s, &theme);
        self.assistant_column(outer, assistant_rect, cx);
    }
}

impl LogsTool {
    /// How many records either side of the selection the assistant is
    /// given. Enough to show what led to an error, short enough that a
    /// provider's context is not spent on a log tail.
    const AI_CONTEXT: usize = 40;

    /// Everything the assistant is told about this tab, and the column it
    /// is drawn in (docs/tools/logs.md §15.1).
    ///
    /// The context is built from `leaving`, the same funnel Copy and Save
    /// use, so a bearer token in a log line never reaches a provider.
    fn assistant_column(
        &mut self,
        outer: &mut egui::Ui,
        panel: Option<egui::Rect>,
        cx: &mut ToolContext,
    ) {
        if !self.assistant.open {
            return;
        }
        let s = cx.services;
        let theme = Theme::from_settings(&s.settings.read().appearance);
        self.assistant.set_context("Logs", self.ai_context());
        if self.assistant.quick_actions.is_empty() {
            self.assistant.quick_actions =
                hs_ui::ai_assistant::QuickAction::for_activity(s, "logs");
        }
        let Some(panel) = panel else {
            // Too narrow to split: the toggle stays on and the column
            // returns when there is room for it.
            return;
        };
        let mut child = outer.new_child(
            egui::UiBuilder::new()
                .max_rect(panel)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        child.set_clip_rect(panel.intersect(outer.clip_rect()));
        egui::Frame::new()
            .fill(theme.panel_bg)
            .stroke(egui::Stroke::new(1.0, theme.border))
            .show(&mut child, |ui| {
                ui.set_min_width(370.0);
                // Review only (ADR-019), and narrower than that here: a
                // log is read, never written, so there is nothing an
                // answer could be inserted *into*. Only a `filter` block
                // is actionable, and it gets **Apply**; everything else
                // the assistant writes can be copied and nothing more
                // (owner's request, 2026-10-23).
                self.assistant.can_insert = false;
                self.assistant.can_run = false;
                self.assistant.action_lang = Some("filter".into());
                let out = self.assistant.ui(ui, s, &theme, "Logs");
                if let Some(code) = out.use_block
                    && out.use_block_lang.eq_ignore_ascii_case("filter")
                {
                    self.insert_ai_filter(&code, cx);
                }
            });
    }

    /// The selected record, its neighbours, the filters in force and what
    /// the source is. What is on screen, nothing more, and redacted.
    fn ai_context(&self) -> String {
        let sh = self.shared.lock();
        let source = match &self.state.spec {
            Some(spec) => spec.label(),
            None => "(none)".to_string(),
        };
        let chips = if self.state.chips.is_empty() {
            "(none)".to_string()
        } else {
            self.state
                .chips
                .iter()
                .map(|c| c.label_with(&sh.aliases))
                .collect::<Vec<_>>()
                .join(", ")
        };
        // The window around the selection, in the order it was logged.
        let here = self
            .selected
            .and_then(|idx| self.filtered.iter().position(|&i| i == idx))
            .unwrap_or_else(|| self.filtered.len().saturating_sub(1));
        let from = here.saturating_sub(Self::AI_CONTEXT);
        let to = (here + Self::AI_CONTEXT).min(self.filtered.len().saturating_sub(1));
        let mut lines = String::new();
        for pos in from..=to {
            let Some(&idx) = self.filtered.get(pos) else {
                continue;
            };
            let Some(r) = sh.records.get(idx) else {
                continue;
            };
            if pos == here {
                lines.push_str(">> ");
            }
            lines.push_str(&self.leaving(&r.raw));
            lines.push('\n');
        }
        let selected = match self.selected.and_then(|i| sh.records.get(i)) {
            Some(r) => self.leaving(&r.raw),
            None => "(no record selected)".to_string(),
        };
        format!(
            "Source: {source}\nParser: {:?}\nRecords loaded: {}\nShown after filters: {}\nFilters: {chips}\n\n\
             Selected record (also marked >> below):\n{selected}\n\n\
             Surrounding records, oldest first:\n{lines}",
            sh.format,
            sh.records.len(),
            self.filtered.len(),
        )
    }

    /// A `filter` block the assistant wrote, turned into real chips. The
    /// body is a JSON array of chips in the shape `filter::Chip`
    /// serialises to; anything else is reported rather than guessed at.
    fn insert_ai_filter(&mut self, code: &str, cx: &mut ToolContext) {
        let body = code
            .trim()
            .trim_start_matches("```filter")
            .trim_start_matches("```json")
            .trim_start_matches("```")
            .trim_end_matches("```")
            .trim();
        match serde_json::from_str::<Vec<Chip>>(body) {
            Ok(chips) if !chips.is_empty() => {
                let n = chips.len();
                self.state.chips.extend(chips);
                self.chips_version += 1;
                self.filter = Filter::compile(&self.state.chips);
                cx.toast(
                    ToastLevel::Success,
                    cx.services
                        .i18n
                        .t_args("logs-ai-chips-added", &[("count", &n.to_string())]),
                );
            }
            _ => cx.toast(ToastLevel::Error, cx.services.t("logs-ai-chips-bad")),
        }
    }

    /// What the activity has open and what it could open, in the shape
    /// every other activity's dashboard uses (owner's request,
    /// 2026-10-23).
    fn dashboard(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        self.sync_lists();
        let s = cx.services;
        let theme = Theme::from_settings(&s.settings.read().appearance);
        let tabs = s.open_tabs.of("logs");
        // What each source is: a command, a file, or the session it is
        // followed over - `describe` is the same answer the sidebar
        // gives, so the two cannot drift.
        let saved: Vec<hs_ui::dashboard::Entry> = self
            .saved
            .iter()
            .enumerate()
            .map(|(i, src)| hs_ui::dashboard::Entry {
                id: src.spec.uri(),
                name: src.name.clone(),
                detail: src.spec.describe(),
                // The sidebar's own icon and colour for a saved source
                // (CR-0058), so the card matches its row (CR-0065), in
                // the source's own colour (CR-0059).
                icon: saved_icon(src).to_string(),
                image: source_mark(&src.spec).map(String::from),
                tint: Some(source_colour(i)),
            })
            .collect();
        let labels = hs_ui::dashboard::DashboardLabels {
            open_heading: &s.t("dash-open"),
            nothing_open: &s.t("dash-nothing-open"),
            no_preview: &s.t("dash-no-preview"),
        };
        let page = hs_ui::dashboard::Page {
            icon: DESCRIPTOR.icon,
            title: &s.t("tool-logs"),
            subtitle: &s.t("logs-dashboard-sub"),
            saved: &s.t("logs-dash-saved"),
            empty: &s.t("logs-dash-no-saved"),
            start_here: Some(&s.t("logs-dash-start")),
            salt: "logs-dashboard",
            tabs: &tabs,
            labels: &labels,
            extra: None,
            entry_menu: None,
        };
        let pick = hs_ui::dashboard::saved_dashboard(
            ui,
            &theme,
            &page,
            &[
                hs_ui::dashboard::Stat {
                    icon: ph::SCROLL,
                    value: &saved.len().to_string(),
                    label: &s.t("logs-dash-sources"),
                    picture: None,
                },
                hs_ui::dashboard::Stat {
                    icon: ph::MAGNIFYING_GLASS,
                    value: &self.views.len().to_string(),
                    label: &s.t("logs-dash-investigations"),
                    picture: None,
                },
                hs_ui::dashboard::Stat {
                    icon: ph::FUNNEL,
                    value: &self.presets.len().to_string(),
                    label: &s.t("logs-dash-presets"),
                    picture: None,
                },
                hs_ui::dashboard::Stat {
                    icon: ph::COLUMNS,
                    value: &tabs.len().to_string(),
                    label: &s.t("dash-open-tabs"),
                    picture: None,
                },
            ],
            &[
                format!("{} {}", ph::FOLDER_OPEN, s.t("logs-open-file")),
                format!("{} {}", ph::TREE_STRUCTURE, s.t("logs-open-dump")),
                format!("{} {}", ph::PLUS, s.t("logs-add-source")),
                format!("{} {}", ph::CLIPBOARD_TEXT, s.t("logs-paste")),
            ],
            &saved,
        );
        match pick {
            Some(hs_ui::dashboard::Pick::Action(i)) => {
                let id = match i {
                    0 => "logs.open_file",
                    1 => "logs.open_dump",
                    2 => "logs.add_source",
                    _ => "logs.paste",
                };
                self.run_command(id, cx);
            }
            Some(hs_ui::dashboard::Pick::Open(uri)) => {
                // One tab per saved log, as in the sidebar: a source
                // that is already open is focused.
                let existing = tabs
                    .iter()
                    .find(|t| t.uri.as_deref() == Some(uri.as_str()))
                    .map(|t| t.id);
                match existing {
                    Some(tab_id) => cx.actions.push(hs_core::tool::Action::FocusTab { tab_id }),
                    None => {
                        if let Some(request) = saved_request(&self.saved, &uri) {
                            cx.open("logs", Some(request));
                        }
                    }
                }
            }
            // No second grid on this dashboard (CR-0056).
            Some(hs_ui::dashboard::Pick::OpenExtra(_)) => {}
            Some(hs_ui::dashboard::Pick::Menu(_)) => {}
            Some(hs_ui::dashboard::Pick::Focus(tab_id)) => {
                cx.actions.push(hs_core::tool::Action::FocusTab { tab_id });
            }
            None => {}
        }
    }

    fn keys(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        if ui.ctx().egui_wants_keyboard_input() {
            return;
        }
        let (f, space, ctrl_f, f3, shift_f3, ctrl_l, ctrl_b, ctrl_g, end, home) = ui.input(|i| {
            (
                i.key_pressed(egui::Key::F) && !i.modifiers.any(),
                (i.key_pressed(egui::Key::Space) || i.key_pressed(egui::Key::P))
                    && !i.modifiers.any(),
                i.modifiers.command && i.key_pressed(egui::Key::F),
                i.key_pressed(egui::Key::F3) && !i.modifiers.shift,
                i.key_pressed(egui::Key::F3) && i.modifiers.shift,
                i.modifiers.command && i.key_pressed(egui::Key::L),
                i.modifiers.command && i.key_pressed(egui::Key::B),
                i.modifiers.command && i.key_pressed(egui::Key::G),
                i.key_pressed(egui::Key::End),
                i.key_pressed(egui::Key::Home),
            )
        });
        if f {
            self.toggle_follow();
        }
        if space {
            self.paused = !self.paused;
        }
        if ctrl_f {
            self.find.open = true;
        }
        if f3 || shift_f3 {
            self.find_step(!shift_f3);
        }
        if ctrl_l {
            self.run_command("logs.chip", cx);
        }
        if ctrl_b {
            self.toggle_bookmark();
        }
        if ctrl_g {
            self.jump = Some(String::new());
        }
        if end && !self.filtered.is_empty() {
            self.scroll_to = Some(self.filtered.len() - 1);
        }
        if home {
            self.scroll_to = Some(0);
            self.state.follow = false;
        }
    }

    fn find_step(&mut self, forward: bool) {
        self.find_hits();
        if self.find.hits.is_empty() {
            return;
        }
        if forward {
            self.find.at = (self.find.at + 1) % self.find.hits.len();
        } else {
            self.find.at = (self.find.at + self.find.hits.len() - 1) % self.find.hits.len();
        }
        let pos = self.find.hits[self.find.at];
        self.scroll_to = Some(pos);
        self.selected = self.filtered.get(pos).copied();
        self.state.follow = false;
    }

    fn toggle_bookmark(&mut self) {
        let Some(i) = self.selected else { return };
        let line = {
            let sh = self.shared.lock();
            sh.records.get(i).map(|r| r.line)
        };
        let Some(line) = line else { return };
        if let Some(pos) = self.state.bookmarks.iter().position(|(l, _)| *l == line) {
            self.state.bookmarks.remove(pos);
        } else {
            self.state.bookmarks.push((line, String::new()));
            self.state.bookmarks.sort();
        }
    }

    fn empty_state(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext, theme: &Theme) {
        let s = cx.services;
        ui.add_space(24.0);
        ui.vertical_centered(|ui| {
            ui.label(
                egui::RichText::new(ph::SCROLL)
                    .size(40.0)
                    .color(theme.text_muted),
            );
            ui.label(
                egui::RichText::new(s.t("logs-empty-title"))
                    .size(18.0)
                    .strong(),
            );
            form::hint(ui, theme, &s.t("logs-empty-hint"));
            ui.add_space(12.0);
            ui.horizontal_wrapped(|ui| {
                if form::primary_button(
                    ui,
                    theme,
                    &format!("{} {}", ph::FOLDER_OPEN, s.t("logs-open-file")),
                )
                .clicked()
                {
                    self.run_command("logs.open_file", cx);
                }
                if ui
                    .button(format!("{} {}", ph::TREE_STRUCTURE, s.t("logs-open-dump")))
                    .clicked()
                {
                    self.run_command("logs.open_dump", cx);
                }
                if ui
                    .button(format!("{} {}", ph::PLUS, s.t("logs-add-source")))
                    .clicked()
                {
                    self.run_command("logs.add_source", cx);
                }
                if ui
                    .button(format!("{} {}", ph::CLIPBOARD_TEXT, s.t("logs-paste")))
                    .clicked()
                {
                    self.run_command("logs.paste", cx);
                }
            });
        });
    }

    /// A thread dump's own summary, above the list: how many threads are
    /// in each state, and the deadlock cycle if there is one (owner's
    /// request, 2026-10-24). Every count is a filter - clicking
    /// **BLOCKED 3** shows those three threads - and so is every thread
    /// named in a cycle, because the next question after "there is a
    /// deadlock" is always "show me those two threads".
    ///
    /// Only for a thread dump: nothing is drawn for any other format.
    fn thread_summary(&mut self, ui: &mut egui::Ui, s: &Services, theme: &Theme) {
        // `Shared::format` is the *effective* format, which is what the
        // detector settled on; `state.format` is still Auto for a dump
        // that was recognised rather than chosen, which is the usual
        // case for an opened or pasted one.
        {
            let sh = self.shared.lock();
            if sh.format != Format::ThreadDump {
                return;
            }
            // Derived from every record, so it is read when the log
            // changes rather than every frame.
            if self.threads.is_none() || self.threads_at != sh.version {
                self.threads_at = sh.version;
                self.threads = Some(ThreadSummary::of(&sh.records));
            }
        }
        let Some(summary) = self.threads.clone() else {
            return;
        };
        if summary.total == 0 {
            return;
        }
        let mut add: Option<Chip> = None;
        ui.horizontal_wrapped(|ui| {
            ui.label(
                egui::RichText::new(s.i18n.t_args(
                    "logs-threads-total",
                    &[("count", &summary.total.to_string())],
                ))
                .color(theme.text_muted)
                .small(),
            );
            for (state, n) in &summary.states {
                // BLOCKED is the one state that is a problem rather than
                // a fact, so it is the one that is coloured.
                let tint = if state == "BLOCKED" {
                    theme.error
                } else {
                    theme.text_muted
                };
                if ui
                    .small_button(egui::RichText::new(format!("{state} {n}")).color(tint))
                    .tip(s.t("logs-threads-filter-tip"))
                    .clicked()
                {
                    add = Some(Chip::new(ChipKind::Field("state".into(), state.clone())));
                }
            }
        });
        if !summary.deadlocks.is_empty() {
            egui::Frame::new()
                .fill(theme.error.linear_multiply(0.18))
                .stroke(egui::Stroke::new(1.0, theme.error))
                .corner_radius(egui::CornerRadius::same(4))
                .inner_margin(egui::Margin::symmetric(8, 4))
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            egui::RichText::new(format!(
                                "{} {}",
                                ph::WARNING,
                                s.t("logs-deadlock")
                            ))
                            .color(theme.error)
                            .strong()
                            .small(),
                        );
                        for edge in &summary.deadlocks {
                            // Each link reads as it does in the dump, and
                            // both ends open the thread they name.
                            if ui
                                .small_button(&edge.waiter)
                                .tip(s.t("logs-deadlock-thread-tip"))
                                .clicked()
                            {
                                add = Some(Chip::new(ChipKind::Field(
                                    "thread".into(),
                                    edge.waiter.clone(),
                                )));
                            }
                            ui.label(
                                egui::RichText::new(s.t("logs-deadlock-waits-for"))
                                    .color(theme.text_muted)
                                    .small(),
                            );
                            if ui
                                .small_button(&edge.holder)
                                .tip(s.t("logs-deadlock-thread-tip"))
                                .clicked()
                            {
                                add = Some(Chip::new(ChipKind::Field(
                                    "thread".into(),
                                    edge.holder.clone(),
                                )));
                            }
                            if !edge.monitor.is_empty() {
                                ui.label(
                                    egui::RichText::new(&edge.monitor)
                                        .color(theme.text_muted)
                                        .small(),
                                );
                            }
                        }
                    });
                });
        }
        if let Some(chip) = add {
            self.state.chips.push(chip);
            self.chips_changed();
        }
        ui.add_space(2.0);
    }

    /// Pick up another tab's save, rename, reorder or delete. Each tab
    /// loaded these files once when it was created, so two tabs showed
    /// different Saved Logs and different Running Service lists - a
    /// service saved in one tab stayed on the other's running list,
    /// because that list is the scan minus what is saved (owner's
    /// report, 2026-10-24).
    fn sync_lists(&mut self) {
        let now = lists_version();
        if self.lists_at == now {
            return;
        }
        self.lists_at = now;
        self.saved = SavedSource::load_all(&self.logs_dir);
        self.presets = load_presets(&self.logs_dir);
        self.views = crate::views::Investigation::load_all(&self.logs_dir);
    }

    /// Did the deploy change anything (docs/tools/logs.md §15.8)? Two
    /// ranges dragged on the strip, counted per shape key, shown as what
    /// appeared, what went away and what moved.
    ///
    /// A count table, not a text diff: the question is "how many of
    /// this kind", which a Myers diff cannot answer.
    fn diff_panel(&mut self, ui: &mut egui::Ui, s: &Services, theme: &Theme) {
        if !self.diff_open {
            return;
        }
        let (Some(a), Some(b)) = (self.window_a, self.window_b) else {
            return;
        };
        let rows = {
            let sh = self.shared.lock();
            crate::chart::diff_windows(&sh.records, &self.filtered, a, b, self.diff_threshold)
        };
        let mut close = false;
        let mut pick: Option<(String, crate::chart::Range)> = None;
        egui::Panel::bottom("logs-diff")
            .default_size(220.0)
            .size_range(120.0..=(ui.available_height() * 0.7).max(120.0))
            .resizable(true)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(s.t("logs-diff-title")).strong());
                    ui.label(
                        egui::RichText::new(format!(
                            "A {} - {}   B {} - {}",
                            self.stamp(a.from),
                            self.stamp(a.to),
                            self.stamp(b.from),
                            self.stamp(b.to)
                        ))
                        .small()
                        .color(theme.text_muted),
                    );
                    hs_ui::toolbar::hard_right(ui, |ui| {
                        if ui
                            .small_button(format!("{} {}", ph::X, s.t("close")))
                            .clicked()
                        {
                            close = true;
                        }
                        ui.label(
                            egui::RichText::new(s.t("logs-diff-threshold"))
                                .small()
                                .color(theme.text_muted),
                        );
                        ui.add(hs_ui::scroll::Wheel(
                            egui::DragValue::new(&mut self.diff_threshold)
                                .range(1..=10_000)
                                .speed(0.25),
                        ));
                    });
                });
                if rows.is_empty() {
                    form::hint(ui, theme, &s.t("logs-diff-same"));
                    return;
                }
                egui::ScrollArea::vertical()
                    .id_salt("logs-diff-rows")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        egui::Grid::new("logs-diff-grid")
                            .striped(true)
                            .num_columns(4)
                            .spacing([12.0, 3.0])
                            .show(ui, |ui| {
                                ui.label(
                                    egui::RichText::new(s.t("logs-diff-change"))
                                        .small()
                                        .strong(),
                                );
                                ui.label(egui::RichText::new("A").small().strong());
                                ui.label(egui::RichText::new("B").small().strong());
                                ui.label(
                                    egui::RichText::new(s.t("logs-diff-shape")).small().strong(),
                                );
                                ui.end_row();
                                for d in &rows {
                                    let change = d.change();
                                    // More of something is the alarming
                                    // direction; less of it is usually
                                    // the fix working.
                                    let colour = if change > 0 {
                                        theme.error
                                    } else {
                                        theme.accent
                                    };
                                    let mark = if d.only_in_b() {
                                        s.t("logs-diff-new")
                                    } else if d.only_in_a() {
                                        s.t("logs-diff-gone")
                                    } else {
                                        format!("{change:+}")
                                    };
                                    ui.label(egui::RichText::new(mark).color(colour).monospace());
                                    ui.label(egui::RichText::new(d.a.to_string()).monospace());
                                    ui.label(egui::RichText::new(d.b.to_string()).monospace());
                                    // Truncated, never wrapped: a grid
                                    // keeps the tallest height a row
                                    // ever had, so one wrapped shape
                                    // would leave every row tall.
                                    let r = ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(&d.shape).monospace().size(11.5),
                                        )
                                        .selectable(false)
                                        .truncate()
                                        .sense(egui::Sense::click()),
                                    );
                                    if r.tip(s.t("logs-diff-row-tip")).clicked() {
                                        // Filter to this shape in the
                                        // window it is interesting in.
                                        let range = if d.only_in_a() { a } else { b };
                                        pick = Some((d.shape.clone(), range));
                                    }
                                    ui.end_row();
                                }
                            });
                    });
            });
        if let Some((shape, range)) = pick {
            self.filter_to_shape(&shape, range);
        }
        if close {
            self.diff_open = false;
        }
    }

    /// Read on where the Patterns panel's count left off, off this thread.
    fn count_patterns(&self, p: &mut PatternPanel, s: &Services) {
        let (epoch, read_upto) = {
            let sh = self.shared.lock();
            (sh.epoch, sh.read_upto())
        };
        let others = |c: &&Chip| !matches!(c.kind, ChipKind::Pattern(_));
        let same = p.of.as_ref().is_some_and(|(shared, e, chips)| {
            Arc::ptr_eq(shared, &self.shared)
                && *e == epoch
                && self.state.chips.iter().filter(others).eq(chips)
        });
        if !same {
            p.stop();
            p.stop = Default::default();
            p.found = Default::default();
            p.reader = None;
            p.rows_of = None;
            let chips = self.state.chips.iter().filter(others).cloned().collect();
            p.of = Some((self.shared.clone(), epoch, chips));
        }
        let busy = p.reader.as_ref().is_some_and(|r| !r.is_finished());
        if busy || p.found.lock().upto >= read_upto {
            return;
        }
        let Some((shared, _, chips)) = p.of.clone() else {
            return;
        };
        let (found, stop) = (p.found.clone(), p.stop.clone());
        let (red, waker) = (self.redactor.clone(), s.runtime.waker());
        p.reader = Some(s.runtime.spawn_blocking(move || {
            let filter = Filter::compile(&chips);
            crate::patterns::read(&shared, epoch, &filter, &red, &found, &stop, || {
                waker.request_repaint();
            });
        }));
    }

    /// The Patterns panel's rows, made again when the count or what is
    /// asked of it changed.
    fn word_patterns(&self, p: &mut PatternPanel, s: &Services) {
        let since = self.time_typed(&p.since);
        let found = p.found.lock();
        let of = (found.version, since, p.only_new, self.state.local_time);
        if p.rows_of == Some(of) {
            return;
        }
        p.rows_of = Some(of);
        let is_new = |x: &crate::patterns::Pattern| match (since, x.first) {
            (Some(since), Some(first)) => first >= since,
            _ => false,
        };
        p.new = found.list.iter().filter(|x| is_new(x)).count();
        let only_new = p.only_new && since.is_some();
        let mut shown: Vec<_> = found
            .list
            .iter()
            .filter(|x| !only_new || is_new(x))
            .collect();
        shown.sort_by(|a, b| {
            (b.level, b.count)
                .cmp(&(a.level, a.count))
                .then_with(|| a.key.cmp(&b.key))
        });
        let time = |t: Option<chrono::DateTime<chrono::Utc>>| match t {
            Some(t) if self.state.local_time => t
                .with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M:%S")
                .to_string(),
            Some(t) => t.format("%Y-%m-%d %H:%M:%S").to_string(),
            None => String::new(),
        };
        let new = s.t("logs-patterns-new");
        p.rows = shown
            .iter()
            .map(|x| {
                vec![
                    x.count.to_string(),
                    x.level.map(|l| l.label().to_string()).unwrap_or_default(),
                    if is_new(x) {
                        new.clone()
                    } else {
                        String::new()
                    },
                    time(x.first),
                    time(x.last),
                    x.key.clone(),
                ]
            })
            .collect();
        p.facts = shown
            .iter()
            .map(|x| (x.key.clone(), x.level, is_new(x)))
            .collect();
    }

    /// One row for every kind of message (docs/tools/logs.md §23).
    fn patterns_panel(&mut self, ui: &mut egui::Ui, s: &Services, theme: &Theme) {
        let Some(mut p) = self.patterns.take() else {
            return;
        };
        self.count_patterns(&mut p, s);
        self.word_patterns(&mut p, s);
        let selected_time = self
            .selected
            .and_then(|i| self.shared.lock().records.get(i)?.ts);
        let on = self.state.chips.iter().find_map(|c| match &c.kind {
            ChipKind::Pattern(k) if !c.negate => Some(k.clone()),
            _ => None,
        });
        let (mut close, mut pick) = (false, None);
        egui::Panel::bottom("logs-patterns")
            .default_size(260.0)
            .size_range(140.0..=(ui.available_height() * 0.7).max(140.0))
            .resizable(true)
            .show(ui, |ui| {
                ui.add_space(form::PANE_GAP);
                form::centred_row_wrapped(ui, |ui| {
                    ui.label(egui::RichText::new(s.t("logs-patterns")).strong());
                    hs_ui::toolbar::label(ui, s.t("logs-patterns-since"));
                    ui.add(
                        form::line_edit(&mut p.since)
                            .hint_text(s.t("logs-patterns-since-hint"))
                            .desired_width(190.0),
                    )
                    .tip(s.t("logs-jump-hint"));
                    let take = ui
                        .add_enabled(selected_time.is_some(), |ui: &mut egui::Ui| {
                            form::button(ui, theme, ph::CLOCK, &s.t("logs-patterns-from-record"))
                        })
                        .tip_disabled(s.t("logs-patterns-from-record-off"));
                    if let Some(t) = selected_time.filter(|_| take.clicked()) {
                        p.since = t.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
                    }
                    let since = self.time_typed(&p.since).is_some();
                    ui.add_enabled(
                        since,
                        egui::Checkbox::new(&mut p.only_new, s.t("logs-patterns-only-new")),
                    )
                    .tip_disabled(s.t("logs-patterns-only-new-off"));
                    if form::button(ui, theme, ph::X, &s.t("close")).clicked() {
                        close = true;
                    }
                });
                ui.add_space(form::ROW_GAP);
                let (all, left_out) = {
                    let f = p.found.lock();
                    (f.list.len(), f.left_out)
                };
                let reading = p.reader.as_ref().is_some_and(|r| !r.is_finished());
                ui.horizontal_wrapped(|ui| {
                    if reading {
                        ui.spinner();
                    }
                    let mut line = s
                        .i18n
                        .t_args("logs-patterns-count", &[("count", &all.to_string())]);
                    if self.time_typed(&p.since).is_some() {
                        line.push_str(" · ");
                        line.push_str(
                            &s.i18n
                                .t_args("logs-patterns-new-count", &[("n", &p.new.to_string())]),
                        );
                    } else if !p.since.trim().is_empty() {
                        line.push_str(" · ");
                        line.push_str(&s.t("logs-patterns-since-bad"));
                    }
                    if left_out > 0 {
                        line.push_str(" · ");
                        line.push_str(
                            &s.i18n
                                .t_args("logs-patterns-left-out", &[("n", &left_out.to_string())]),
                        );
                    }
                    ui.label(egui::RichText::new(line).color(theme.text_muted));
                });
                ui.add_space(form::PANE_GAP);
                // The others take 540; the message has what is left.
                let wide = (ui.available_width() - 620.0).max(420.0);
                let columns = [
                    hs_ui::table::ColumnSpec::new(s.t("logs-patterns-col-count"), 80.0).numeric(),
                    hs_ui::table::ColumnSpec::new(s.t("logs-patterns-col-level"), 80.0),
                    hs_ui::table::ColumnSpec::new(s.t("logs-patterns-new"), 60.0),
                    hs_ui::table::ColumnSpec::new(s.t("logs-patterns-first"), 160.0),
                    hs_ui::table::ColumnSpec::new(s.t("logs-patterns-last"), 160.0),
                    hs_ui::table::ColumnSpec::new(s.t("logs-patterns-pattern"), wide),
                ];
                p.table.selected = on
                    .as_ref()
                    .and_then(|k| p.facts.iter().position(|(key, ..)| key == k));
                let copy = s.t("table-copy-row");
                let empty = s.t(if p.only_new && self.time_typed(&p.since).is_some() {
                    "logs-patterns-none-new"
                } else {
                    "logs-patterns-none"
                });
                let table = hs_ui::table::DataTable {
                    theme,
                    columns: &columns,
                    rows: &p.rows,
                    row_height: hs_ui::table::row_height(),
                    show_filter: false,
                    copy_row_label: &copy,
                    built_in_menu: true,
                    row_icons: None,
                    empty_hint: (!reading).then_some(empty.as_str()),
                };
                let facts = &p.facts;
                let colour = |row: usize, col: usize| match (col, facts.get(row)?) {
                    (1, (_, Some(l), _)) => Some(level_colour(theme, *l)),
                    (2, (_, _, true)) => Some(theme.warning),
                    _ => None,
                };
                let r = table.show_coloured(ui, &mut p.table, &colour);
                pick = r.clicked.and_then(|i| facts.get(i)).map(|f| f.0.clone());
            });
        if let Some(key) = pick {
            self.state
                .chips
                .retain(|c| !matches!(c.kind, ChipKind::Pattern(_)));
            if on.as_ref() != Some(&key) {
                self.state.chips.push(Chip::new(ChipKind::Pattern(key)));
            }
            self.chips_changed();
        }
        if !close {
            self.patterns = Some(p);
        }
    }

    /// Show one shape inside one window. The shape key is a normalised
    /// message, not a literal, so it cannot be matched as text: the
    /// longest run of it that survived normalisation is used as a
    /// contains chip, which is what a reader would have typed.
    fn filter_to_shape(&mut self, shape: &str, range: crate::chart::Range) {
        let literal = shape
            .split(['<', '>'])
            .filter(|part| !part.trim().is_empty())
            .max_by_key(|part| part.trim().len())
            .map(|part| part.trim().to_string())
            .unwrap_or_default();
        self.state
            .chips
            .retain(|c| !matches!(c.kind, ChipKind::After(_) | ChipKind::Before(_)));
        if !literal.is_empty() {
            self.state
                .chips
                .push(Chip::new(ChipKind::Contains(literal)));
        }
        self.state
            .chips
            .push(Chip::new(ChipKind::After(range.from)));
        self.state.chips.push(Chip::new(ChipKind::Before(range.to)));
        self.chips_changed();
    }

    /// Saved investigations (docs/tools/logs.md §15.7): a whole tab
    /// worth reopening after an incident. Clicking one restores it.
    fn investigations_section(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext, theme: &Theme) {
        let s = cx.services.clone();
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(s.t("logs-investigations"))
                    .small()
                    .strong()
                    .color(theme.text_muted),
            );
            hs_ui::toolbar::hard_right(ui, |ui| {
                // Only offered for a tab that is reading something:
                // there is nothing to save about an empty tab.
                if ui
                    .add_enabled(
                        self.state.spec.is_some(),
                        egui::Button::new(ph::FLOPPY_DISK).small().frame(false),
                    )
                    .tip(s.t("logs-save-investigation-tip"))
                    .clicked()
                {
                    let suggested = if self.state.saved_name.is_empty() {
                        self.state
                            .spec
                            .as_ref()
                            .map(|sp| sp.label())
                            .unwrap_or_default()
                    } else {
                        self.state.saved_name.clone()
                    };
                    self.new_view = Some((suggested, String::new()));
                }
            });
        });
        if self.views.is_empty() {
            form::hint(ui, theme, &s.t("logs-no-investigations"));
        }
        let mut open: Option<crate::views::Investigation> = None;
        let mut delete: Option<String> = None;
        for v in &self.views {
            let r = form::conn_list_row(
                ui,
                theme,
                false,
                tinted(ph::MAGNIFYING_GLASS, INVESTIGATION_AMBER),
                &v.name,
                Some(&v.describe()),
            );
            if r.clicked() {
                open = Some(v.clone());
            }
            let label = s.t("logs-delete-investigation");
            r.context_menu(|ui| {
                if ui.button(format!("{} {label}", ph::TRASH)).clicked() {
                    delete = Some(v.name.clone());
                    ui.close();
                }
            });
            ui.add_space(2.0);
        }
        if let Some(v) = open {
            self.open_investigation(&v, cx);
        }
        if let Some(name) = delete {
            self.confirm_view_delete = Some(name);
        }
        self.investigation_dialogs(ui, cx, theme);
    }

    /// Naming a new investigation, and confirming the deletion of one.
    fn investigation_dialogs(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext, theme: &Theme) {
        let s = cx.services.clone();
        if let Some((name, note)) = &mut self.new_view {
            let mut name = name.clone();
            let mut note = note.clone();
            let mut save = false;
            let mut cancel = false;
            egui::Modal::new(egui::Id::new("logs-new-investigation")).show(ui.ctx(), |ui| {
                ui.set_width(360.0);
                ui.label(egui::RichText::new(s.t("logs-save-investigation")).strong());
                form::hint(ui, theme, &s.t("logs-save-investigation-hint"));
                ui.add_space(6.0);
                form::field_grid(ui, "logs-new-view-grid", |ui| {
                    form::label(ui, &s.t("logs-investigation-name"));
                    form::text_field(ui, &mut name, "");
                    ui.end_row();
                    form::label(ui, &s.t("logs-investigation-note"));
                    form::text_field(ui, &mut note, "");
                    ui.end_row();
                });
                ui.add_space(8.0);
                hs_ui::dialog::button_row(ui, |ui| {
                    if ui
                        .add_enabled(
                            !name.trim().is_empty(),
                            egui::Button::new(format!(
                                "{} {}",
                                ph::FLOPPY_DISK,
                                s.t("logs-save-investigation")
                            )),
                        )
                        .clicked()
                    {
                        save = true;
                    }
                    if ui.button(format!("{} {}", ph::X, s.t("cancel"))).clicked() {
                        cancel = true;
                    }
                });
            });
            if save {
                if let Some(v) = self.as_investigation(&name, &note) {
                    match v.save(&self.logs_dir) {
                        Ok(()) => {
                            lists_changed();
                            self.views = crate::views::Investigation::load_all(&self.logs_dir);
                            self.lists_at = lists_version();
                            self.state.saved_name = v.name.clone();
                            self.state.saved_view = true;
                        }
                        Err(e) => cx.toast(ToastLevel::Error, e.to_string()),
                    }
                }
                self.new_view = None;
            } else if cancel {
                self.new_view = None;
            } else {
                self.new_view = Some((name, note));
            }
        }
        if let Some(name) = self.confirm_view_delete.clone() {
            match hs_ui::dialog::confirm(
                ui.ctx(),
                theme,
                "logs-delete-investigation",
                &s.t("logs-delete-investigation"),
                &s.i18n
                    .t_args("logs-delete-investigation-confirm", &[("name", &name)]),
                &format!("{} {}", ph::TRASH, s.t("logs-delete-investigation")),
                &s.t("cancel"),
                true,
            ) {
                hs_ui::dialog::DialogResult::Ok => {
                    self.confirm_view_delete = None;
                    if let Some(v) = self.views.iter().find(|x| x.name == name).cloned() {
                        match v.delete(&self.logs_dir) {
                            // Its tabs go with it (BUG-0139).
                            Ok(()) => cx.actions.push(Action::CloseTabsShowing {
                                item: view_item(&v.name),
                            }),
                            Err(e) => cx.toast(ToastLevel::Error, e.to_string()),
                        }
                        lists_changed();
                        self.views = crate::views::Investigation::load_all(&self.logs_dir);
                        self.lists_at = lists_version();
                    }
                }
                hs_ui::dialog::DialogResult::Cancel => self.confirm_view_delete = None,
                hs_ui::dialog::DialogResult::Open => {}
            }
        }
    }

    /// A bar or range boundary as a clock reading, in the tab's own
    /// time zone so it matches the list's time column. Seconds are
    /// enough: a bucket is never finer than a second.
    fn stamp(&self, at: chrono::DateTime<chrono::Utc>) -> String {
        if self.state.local_time {
            at.with_timezone(&chrono::Local)
                .format("%H:%M:%S")
                .to_string()
        } else {
            at.format("%H:%M:%S").to_string()
        }
    }

    /// Ask every other tool whether it has seen this token
    /// (docs/tools/logs.md §15.3). A request id in a log line is a join
    /// key into the rest of the workspace, and the registry is what lets
    /// Logs ask without depending on who answers (ADR-004).
    ///
    /// The search opens files and a database, so it is a Job; the panel
    /// shows a spinner until the answers land.
    fn find_everywhere(&mut self, token: &str, s: &Services) {
        let token = token.trim().to_string();
        if token.is_empty() {
            return;
        }
        let answers: Arc<Mutex<Option<Vec<hs_core::search::Answer>>>> = Arc::new(Mutex::new(None));
        self.find_everywhere = Some(FindEverywhere {
            token: token.clone(),
            answers: answers.clone(),
        });
        let registry = s.search.clone();
        let waker = s.runtime.waker();
        // Logs leaves itself out: this tab is where the token was found,
        // and the other Logs tabs answer through the registry's own
        // searcher, which would also return this one.
        let here = self.state.spec.as_ref().map(SourceSpec::uri);
        s.runtime.spawn_blocking(move || {
            let mut query = hs_core::search::Query::new(token);
            // This tab leaves itself out; the *other* Logs tabs still
            // answer, which is what §15.3 asks for.
            query.exclude.extend(here);
            let mut found = registry.ask_all(&query, &[]);
            found.retain(|a| match &a.result {
                Ok(hits) => !hits.is_empty(),
                Err(_) => true,
            });
            *answers.lock() = Some(found);
            waker.request_repaint();
        });
    }

    /// The token under the selection, if there is one worth searching
    /// for: a field named like a correlation id, or a selected run of
    /// text that looks like one.
    fn id_token(&self) -> Option<String> {
        let i = self.selected?;
        let sh = self.shared.lock();
        let r = sh.records.get(i)?;
        // A named field first: it says what it is, so no guessing.
        if let Some((_, value)) = r
            .fields
            .iter()
            .find(|(k, v)| hs_core::search::is_id_field(k) && !v.trim().is_empty())
        {
            return Some(value.trim().to_string());
        }
        // Otherwise the first token in the line that looks like an id.
        r.raw
            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
            .find(|t| hs_core::search::looks_like_id(t))
            .map(|t| t.to_string())
    }

    /// The results, under the record detail as §15.3 asks: grouped by
    /// the tool that answered, each row opening the right tab.
    fn find_everywhere_panel(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext, theme: &Theme) {
        let s = cx.services.clone();
        let Some(search) = &self.find_everywhere else {
            return;
        };
        let token = search.token.clone();
        let answers = search.answers.lock().clone();
        let mut close = false;
        let mut jump: Option<hs_core::search::Jump> = None;
        egui::Panel::bottom("logs-find-everywhere")
            .default_size(200.0)
            .size_range(120.0..=(ui.available_height() * 0.7).max(120.0))
            .resizable(true)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(s.t("logs-find-everywhere")).strong());
                    ui.label(
                        egui::RichText::new(&token)
                            .monospace()
                            .small()
                            .color(theme.accent),
                    );
                    hs_ui::toolbar::hard_right(ui, |ui| {
                        if ui
                            .small_button(format!("{} {}", ph::X, s.t("close")))
                            .clicked()
                        {
                            close = true;
                        }
                    });
                });
                // A status line under the header row has air above it
                // (owner, 2026-11-07).
                let Some(answers) = answers else {
                    ui.add_space(form::ROW_GAP);
                    ui.horizontal(|ui| {
                        ui.spinner();
                        form::hint(ui, theme, &s.t("logs-find-everywhere-running"));
                    });
                    return;
                };
                if answers.is_empty() {
                    ui.add_space(form::ROW_GAP);
                    form::hint(ui, theme, &s.t("logs-find-everywhere-none"));
                    return;
                }
                egui::ScrollArea::vertical()
                    .id_salt("logs-fe-rows")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for a in &answers {
                            ui.add_space(4.0);
                            ui.label(
                                egui::RichText::new(s.t(&a.label_key))
                                    .small()
                                    .strong()
                                    .color(theme.text_muted),
                            );
                            match &a.result {
                                // "Could not look" is not "found
                                // nothing", and saying so is the whole
                                // reason the searcher returns a Result.
                                Err(e) => {
                                    ui.label(egui::RichText::new(e).small().color(theme.error));
                                }
                                Ok(hits) => {
                                    for h in hits {
                                        ui.horizontal(|ui| {
                                            if let Some(at) = h.at {
                                                ui.label(
                                                    egui::RichText::new(self.stamp(at))
                                                        .small()
                                                        .monospace()
                                                        .color(theme.text_muted),
                                                );
                                            }
                                            if !h.detail.is_empty() {
                                                ui.label(
                                                    egui::RichText::new(&h.detail)
                                                        .small()
                                                        .color(theme.text_muted),
                                                );
                                            }
                                            // Truncated, never wrapped:
                                            // a grid or a dock row keeps
                                            // the tallest height it ever
                                            // had.
                                            let r = ui.add(
                                                egui::Label::new(
                                                    egui::RichText::new(&h.preview).small(),
                                                )
                                                .selectable(false)
                                                .truncate()
                                                .sense(egui::Sense::click()),
                                            );
                                            let r = r.tip(&h.preview);
                                            if h.open.is_some() {
                                                if r.clicked() {
                                                    jump = h.open.clone();
                                                }
                                            } else {
                                                // Honest about a hit
                                                // with nowhere to go.
                                                r.tip(s.t("logs-find-everywhere-no-jump"));
                                            }
                                        });
                                    }
                                }
                            }
                        }
                    });
            });
        if let Some(j) = jump {
            cx.open(&j.tool, Some(j.request));
        }
        if close {
            self.find_everywhere = None;
        }
    }

    /// The highlight rules: a regex, the colour it paints, and whether
    /// a match is also posted to the Problems dock tab
    /// (docs/tools/logs.md §15.2).
    ///
    /// Reporting is off by default on every rule. A highlight is a way
    /// of *seeing* something while reading; turning every one of them
    /// into an inbox entry would make the inbox useless.
    fn highlights_editor(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext, theme: &Theme) {
        if !self.highlights_open {
            return;
        }
        let s = cx.services.clone();
        let mut close = false;
        let mut changed = false;
        let mut remove: Option<usize> = None;
        egui::Modal::new(egui::Id::new("logs-highlights")).show(ui.ctx(), |ui| {
            ui.set_width(760.0);
            ui.heading(s.t("logs-highlights"));
            form::hint(ui, theme, &s.t("logs-highlights-hint"));
            ui.add_space(form::PANE_GAP);
            if self.state.highlights.is_empty() {
                form::hint(ui, theme, &s.t("logs-no-highlights"));
            }
            // One rule per row of a table: a header names each column,
            // the pattern field takes the width the fixed controls leave,
            // and every control sits at a field's height so the row reads
            // as a row (CR-0033).
            let field_h = form::field_height(ui);
            let head = |ui: &mut egui::Ui, key: &str| {
                ui.label(
                    egui::RichText::new(s.t(key))
                        .small()
                        .strong()
                        .color(theme.text_muted),
                );
            };
            egui::ScrollArea::vertical()
                .id_salt("logs-hl-rows")
                .max_height(320.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    egui::Grid::new("logs-hl-grid")
                        .num_columns(8)
                        .striped(true)
                        .spacing([form::PANE_GAP, 6.0])
                        .min_row_height(field_h)
                        .show(ui, |ui| {
                            ui.spacing_mut().interact_size.y = field_h;
                            head(ui, "logs-hl-col-on");
                            head(ui, "logs-hl-col-colour");
                            head(ui, "logs-highlight-bold");
                            head(ui, "logs-hl-col-pattern");
                            head(ui, "logs-highlight-report");
                            head(ui, "logs-highlight-alert");
                            head(ui, "logs-hl-col-cooldown");
                            ui.label("");
                            ui.end_row();
                            for (i, h) in self.state.highlights.iter_mut().enumerate() {
                                changed |= ui
                                    .checkbox(&mut h.enabled, "")
                                    .tip(s.t("logs-highlight-enabled"))
                                    .changed();
                                changed |= ui.color_edit_button_srgb(&mut h.colour).changed();
                                changed |= ui.checkbox(&mut h.bold, "").changed();
                                let bad =
                                    !h.pattern.is_empty() && regex::Regex::new(&h.pattern).is_err();
                                ui.vertical(|ui| {
                                    // `add_sized`, not `desired_width`: a
                                    // grid cell offers only the width its
                                    // column had last frame, and the field
                                    // shrank to its text.
                                    changed |= ui
                                        .add_sized(
                                            [300.0, field_h],
                                            form::line_edit(&mut h.pattern)
                                                .font(egui::TextStyle::Monospace)
                                                .hint_text(s.t("logs-highlight-pattern")),
                                        )
                                        .changed();
                                    // An unparseable regex is dropped by
                                    // `compile`, which would otherwise look
                                    // like a rule that simply never matches.
                                    if bad {
                                        ui.label(
                                            egui::RichText::new(s.t("logs-highlight-bad-regex"))
                                                .small()
                                                .color(theme.error),
                                        );
                                    }
                                });
                                changed |= ui
                                    .checkbox(&mut h.report, "")
                                    .tip(s.t("logs-highlight-report-tip"))
                                    .changed();
                                changed |= ui
                                    .checkbox(&mut h.alert, "")
                                    .tip(s.t("logs-highlight-alert-tip"))
                                    .changed();
                                // Only meaningful for a reporting rule, so
                                // it is disabled rather than hidden: a
                                // control that moves is harder to find.
                                ui.add_enabled_ui(h.report, |ui| {
                                    changed |= ui
                                        .add(hs_ui::scroll::Wheel(
                                            egui::DragValue::new(&mut h.cooldown_secs)
                                                .range(0..=3600)
                                                .suffix("s"),
                                        ))
                                        .tip(s.t("logs-highlight-cooldown-tip"))
                                        .changed();
                                });
                                if form::icon_button(ui, theme, hs_ui::icons::TRASH, 14.0, false)
                                    .tip(s.t("logs-highlight-delete"))
                                    .clicked()
                                {
                                    remove = Some(i);
                                }
                                ui.end_row();
                            }
                        });
                });
            ui.add_space(form::PANE_GAP);
            if ui
                .button(format!("{} {}", ph::PLUS, s.t("logs-highlight-add")))
                .clicked()
            {
                self.state.highlights.push(Highlight::default());
                changed = true;
            }
            ui.add_space(form::ROW_GAP);
            hs_ui::dialog::button_row(ui, |ui| {
                if ui.button(format!("{} {}", ph::X, s.t("close"))).clicked() {
                    close = true;
                }
            });
        });
        if let Some(i) = remove {
            self.state.highlights.remove(i);
            changed = true;
        }
        if changed {
            self.highlights = Highlights::compile(&self.state.highlights);
            // A rule that has just been turned on must not post the
            // whole backlog at once.
            self.reported_upto = self.shared.lock().read_upto();
        }
        if close {
            self.highlights_open = false;
        }
    }

    /// Post records that matched a reporting highlight rule to the
    /// Problems dock tab (docs/tools/logs.md §15.2).
    ///
    /// Each record is considered once, however many frames it survives,
    /// and the scan is skipped entirely when no rule reports - which is
    /// the default, so a tab pays nothing for this feature unless it is
    /// asked for. Posting happens only while the tab exists; nothing
    /// runs in the background.
    /// Records per level, the rate, the commonest messages and field
    /// values of the filtered window (docs/tools/logs.md §10).
    fn statistics_panel(&mut self, ui: &mut egui::Ui, s: &Services, theme: &Theme) {
        if !self.stats_open {
            return;
        }
        let at = (self.shared.lock().version, self.chips_version);
        if self.stats_at != at || self.stats.is_none() {
            let sh = self.shared.lock();
            self.stats = Some(compute_stats(&sh.records, &self.filtered));
            self.stats_at = at;
        }
        let Some(st) = self.stats.clone() else { return };
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(egui::RichText::new(s.t("logs-statistics")).strong());
                ui.separator();
                ui.label(
                    s.i18n
                        .t_args("logs-stats-total", &[("n", &st.total.to_string())]),
                );
                ui.separator();
                ui.label(s.i18n.t_args(
                    "logs-stats-rate",
                    &[("n", &format!("{:.1}", st.per_minute))],
                ));
                ui.separator();
                for (i, l) in Level::ALL.iter().enumerate() {
                    if st.levels[i] > 0 {
                        ui.colored_label(
                            level_colour(theme, *l),
                            format!("{} {}", l.label(), st.levels[i]),
                        );
                    }
                }
                if st.none > 0 {
                    ui.colored_label(theme.text_muted, format!("— {}", st.none));
                }
            });
            ui.add_space(4.0);
            ui.columns(2, |cols| {
                cols[0].label(
                    egui::RichText::new(s.t("logs-stats-top-messages"))
                        .small()
                        .color(theme.text_muted),
                );
                for (shape, n) in &st.top_messages {
                    cols[0].horizontal(|ui| {
                        ui.label(egui::RichText::new(n.to_string()).monospace().small());
                        ui.add(
                            egui::Label::new(egui::RichText::new(shape).small().monospace())
                                .truncate(),
                        );
                    });
                }
                cols[1].label(
                    egui::RichText::new(s.t("logs-stats-top-fields"))
                        .small()
                        .color(theme.text_muted),
                );
                for (name, vals) in &st.top_fields {
                    let text = vals
                        .iter()
                        .map(|(v, n)| format!("{v} ({n})"))
                        .collect::<Vec<_>>()
                        .join(", ");
                    cols[1].horizontal(|ui| {
                        ui.label(egui::RichText::new(format!("{name}:")).small().strong());
                        ui.add(
                            egui::Label::new(egui::RichText::new(text).small().monospace())
                                .truncate(),
                        );
                    });
                }
            });
            if st.total == 0 {
                form::hint(ui, theme, &s.t("logs-stats-none"));
            }
        });
    }

    /// Look at the records that arrived since the last look and raise an
    /// alert for each one an alerting rule matches, with the rule's
    /// cooldown per message shape (docs/tools/logs.md §10).
    fn scan_alerts(&self) {
        let mut a = self.alerts.lock();
        if !self.highlights.any_alerting() {
            a.upto = self.shared.lock().read_upto();
            return;
        }
        let sh = self.shared.lock();
        let from = sh.unread_from(a.upto);
        let now = std::time::Instant::now();
        for r in &sh.records[from..] {
            let Some((rule, cooldown)) = self.highlights.alerts(r) else {
                continue;
            };
            let key = (rule, crate::shape::key(&r.message));
            let pause = if cooldown == 0 {
                hs_core::problems::COOLDOWN
            } else {
                std::time::Duration::from_secs(u64::from(cooldown))
            };
            if a.last
                .get(&key)
                .is_some_and(|t| now.duration_since(*t) < pause)
            {
                continue;
            }
            a.last.insert(key, now);
            if a.last.len() > 2_000 {
                a.last.clear();
            }
            a.unseen += 1;
            let text = self.leaving(if r.message.is_empty() {
                &r.raw
            } else {
                &r.message
            });
            a.toasts.push(text.chars().take(160).collect());
            if a.toasts.len() > 20 {
                a.toasts.remove(0);
            }
        }
        a.upto = sh.read_upto();
    }

    fn report_problems(&mut self, s: &Services) {
        if !self.highlights.any_reporting() {
            // Keep the mark level with the window, or turning a rule on
            // later would post the whole backlog at once.
            self.reported_upto = self.shared.lock().read_upto();
            return;
        }
        let Some(spec) = &self.state.spec else { return };
        let uri = spec.uri();
        let label = if self.state.saved_name.is_empty() {
            spec.label()
        } else {
            self.state.saved_name.clone()
        };
        // Collected under the lock and posted outside it: `post` takes
        // its own lock, and holding two is how a deadlock starts.
        let mut pending: Vec<(crate::parse::Record, u32)> = Vec::new();
        {
            let sh = self.shared.lock();
            let from = sh.unread_from(self.reported_upto);
            for r in &sh.records[from..] {
                if let Some(cooldown) = self.highlights.reports(r) {
                    pending.push((r.clone(), cooldown));
                }
            }
            self.reported_upto = sh.read_upto();
        }
        for (r, cooldown) in pending {
            // Redacted on the way out, like everything else that leaves
            // the tab (§15.4): the inbox is outside it.
            let message = self.leaving(if r.message.is_empty() {
                &r.raw
            } else {
                &r.message
            });
            let severity = match r.level {
                Some(l) if l >= crate::parse::Level::Error => hs_core::problems::Severity::Error,
                Some(crate::parse::Level::Warn) => hs_core::problems::Severity::Warning,
                _ => hs_core::problems::Severity::Info,
            };
            let pause = if cooldown == 0 {
                hs_core::problems::COOLDOWN
            } else {
                std::time::Duration::from_secs(u64::from(cooldown))
            };
            s.problems.post_with_cooldown(
                hs_core::problems::Report {
                    severity,
                    message: message.chars().take(300).collect(),
                    // Deduplicated by the same shape key the collapse
                    // uses, so a storm is one row that climbs.
                    shape: crate::shape::key(&r.message),
                    origin: hs_core::problems::Origin {
                        tool: "logs".into(),
                        uri: uri.clone(),
                        label: label.clone(),
                        line: Some(r.line),
                    },
                },
                pause,
            );
        }
    }

    /// This tab as an investigation (docs/tools/logs.md §15.7): the
    /// source, the chips, the highlights, the pinned columns, the
    /// bookmarks with their notes, the time zone and Follow.
    fn as_investigation(&self, name: &str, note: &str) -> Option<crate::views::Investigation> {
        let spec = self.state.spec.clone()?;
        Some(crate::views::Investigation {
            name: name.trim().to_string(),
            spec,
            format: self.state.format,
            tail_lines: self.state.tail_lines,
            chips: self.state.chips.clone(),
            highlights: self.state.highlights.clone(),
            pinned: self.state.pinned.clone(),
            bookmarks: self.state.bookmarks.clone(),
            local_time: self.state.local_time,
            follow: self.state.follow,
            mask: self.state.mask,
            collapse: self.state.collapse,
            chart_open: self.state.chart_open,
            order: self.views.len() as u32,
            note: note.trim().to_string(),
            ..Default::default()
        })
    }

    /// Open an investigation as it was saved. The source is reopened
    /// first and the rest of the set-up applied over it, so the chips
    /// are in place before the first records arrive rather than after.
    fn open_investigation(&mut self, v: &crate::views::Investigation, cx: &mut ToolContext) {
        self.state.chips = v.chips.clone();
        self.state.highlights = v.highlights.clone();
        self.state.pinned = v.pinned.clone();
        self.state.bookmarks = v.bookmarks.clone();
        self.state.local_time = v.local_time;
        self.state.mask = v.mask;
        self.state.collapse = v.collapse;
        self.state.chart_open = v.chart_open;
        self.open_spec(
            cx.services,
            v.spec.clone(),
            v.format,
            v.tail_lines,
            self.state.text.clone(),
        );
        // After `open_spec`, which clears it: set before, the tab lost the
        // investigation's name and with it the tie that closes the tab
        // when the investigation is deleted (BUG-0139).
        self.state.saved_name = v.name.clone();
        self.state.saved_view = true;
        // After `open_spec`, which resets Follow to the source's own
        // default: an investigation is a frozen picture and must not
        // rush to the newest line.
        self.state.follow = v.follow;
        self.chips_changed();
    }

    /// The time strip (docs/tools/logs.md §10, §15.6): records per
    /// bucket over the **filtered** window, so it answers "when did this
    /// happen" rather than "when was anything logged".
    ///
    /// It is a navigator, not decoration. Clicking a bar jumps the list
    /// to the first record in it, exactly as Ctrl+G does; dragging across
    /// it selects a range that can become the after/before chips or one
    /// side of the window comparison.
    fn time_strip(&mut self, ui: &mut egui::Ui, s: &Services, theme: &Theme) {
        if !self.state.chart_open {
            return;
        }
        // Built from every filtered record, so only when one of those
        // two versions moves.
        let version = self.shared.lock().version;
        if self.chart_at != (version, self.chips_version) {
            self.chart_at = (version, self.chips_version);
            let sh = self.shared.lock();
            self.chart = Some(crate::chart::histogram(&sh.records, &self.filtered));
        }
        let Some(h) = self.chart.clone() else { return };
        if h.is_empty() {
            // A log with no timestamps at all has nothing to place, and
            // an empty strip would only take space and puzzle the reader.
            return;
        }

        const HEIGHT: f32 = 34.0;
        let width = ui.available_width();
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(width, HEIGHT), egui::Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 2.0, theme.panel_bg);

        let peak = h.peak().max(1) as f32;
        let n = h.bars.len().max(1);
        let bar_w = rect.width() / n as f32;
        for (i, bar) in h.bars.iter().enumerate() {
            let total = bar.total();
            if total == 0 {
                continue;
            }
            // Always at least a pixel, so a lone record is visible rather
            // than rounded away to nothing.
            let tall = (total as f32 / peak * (HEIGHT - 4.0)).max(1.0);
            let x = rect.left() + bar_w * i as f32;
            // Stacked by level, each piece in its level's colour and the
            // records with no level in grey (CR-0108).
            let mut bottom = rect.bottom() - 2.0;
            for (level, piece) in bar.stack(tall) {
                if piece <= 0.0 {
                    continue;
                }
                let colour = match level {
                    Some(l) => level_colour(theme, l),
                    None => theme.text_muted,
                };
                painter.rect_filled(
                    egui::Rect::from_min_size(
                        egui::pos2(x, bottom - piece),
                        egui::vec2((bar_w - 1.0).max(1.0), piece),
                    ),
                    0.0,
                    colour,
                );
                bottom -= piece;
            }
        }

        // The ranges already chosen, drawn behind the pointer's own.
        for (range, tint) in [
            (self.window_a, theme.accent),
            (self.window_b, theme.warning),
        ] {
            if let Some(r) = range
                && let Some((a, b)) = self.span_fractions(&h, r)
            {
                let band = egui::Rect::from_x_y_ranges(
                    (rect.left() + a * rect.width())..=(rect.left() + b * rect.width()),
                    rect.y_range(),
                );
                painter.rect_filled(band, 0.0, tint.linear_multiply(0.15));
                painter.rect_stroke(
                    band,
                    0.0,
                    egui::Stroke::new(1.0, tint),
                    egui::StrokeKind::Inside,
                );
            }
        }

        let fraction_at = |x: f32| ((x - rect.left()) / rect.width().max(1.0)).clamp(0.0, 1.0);
        // A drag is tracked from its press origin, not from where egui
        // first reported the drag: by then the pointer has already moved
        // past the threshold, which would clip the range.
        if response.dragged() || response.drag_started() {
            let origin = ui
                .input(|i| i.pointer.press_origin())
                .map(|pos| fraction_at(pos.x));
            let now = response
                .interact_pointer_pos()
                .map(|pos| fraction_at(pos.x));
            if let (Some(a), Some(b)) = (origin, now) {
                self.chart_drag = Some((a, b));
            }
        }
        if let Some((a, b)) = self.chart_drag {
            let band = egui::Rect::from_x_y_ranges(
                (rect.left() + a.min(b) * rect.width())..=(rect.left() + a.max(b) * rect.width()),
                rect.y_range(),
            );
            painter.rect_filled(band, 0.0, theme.accent.linear_multiply(0.2));
        }
        if response.drag_stopped()
            && let Some((a, b)) = self.chart_drag.take()
        {
            // A drag that never left the spot is a click, not a range.
            if (a - b).abs() * rect.width() >= 3.0 {
                self.chart_sel = crate::chart::range_at(&h, a, b);
            }
        }
        if response.clicked()
            && let Some(pos) = response.interact_pointer_pos()
            && let Some(i) = crate::chart::bar_at(&h, fraction_at(pos.x))
            && let Some(bar) = h.bars.get(i)
            && bar.first != usize::MAX
        {
            self.scroll_to = Some(bar.first);
            self.state.follow = false;
        }
        if let Some(pos) = response.hover_pos()
            && let Some(i) = crate::chart::bar_at(&h, fraction_at(pos.x))
            && let Some(bar) = h.bars.get(i)
        {
            let when = self.stamp(bar.start);
            response
                .clone()
                .tip(format!("{when} - {} ({})", bar.total(), h.bucket().label()));
        }
        self.strip_actions(ui, s, theme, &h);
    }

    /// What can be done with a dragged range, and the undated records the
    /// strip cannot show. Only drawn when there is something to say.
    fn strip_actions(
        &mut self,
        ui: &mut egui::Ui,
        s: &Services,
        theme: &Theme,
        h: &crate::chart::Histogram,
    ) {
        let mut clear_sel = false;
        ui.horizontal_wrapped(|ui| {
            if h.undated > 0 {
                // Never silently dropped: a strip that hid half a plain
                // log would be a lie about the window.
                ui.label(
                    egui::RichText::new(
                        s.i18n
                            .t_args("logs-chart-undated", &[("n", &h.undated.to_string())]),
                    )
                    .small()
                    .color(theme.text_muted),
                );
            }
            if let Some(r) = self.chart_sel {
                ui.label(
                    egui::RichText::new(format!("{} - {}", self.stamp(r.from), self.stamp(r.to)))
                        .small()
                        .strong(),
                );
                if ui
                    .small_button(format!("{} {}", ph::FUNNEL, s.t("logs-chart-filter")))
                    .clicked()
                {
                    // Replacing the pair already there, as §15.6 says:
                    // two overlapping time windows filter to nothing and
                    // read as a bug.
                    self.state
                        .chips
                        .retain(|c| !matches!(c.kind, ChipKind::After(_) | ChipKind::Before(_)));
                    self.state.chips.push(Chip::new(ChipKind::After(r.from)));
                    self.state.chips.push(Chip::new(ChipKind::Before(r.to)));
                    self.chips_changed();
                    clear_sel = true;
                }
                if ui
                    .small_button(format!(
                        "{} {}",
                        ph::NUMBER_CIRCLE_ONE,
                        s.t("logs-chart-set-a")
                    ))
                    .clicked()
                {
                    self.window_a = Some(r);
                    clear_sel = true;
                }
                if ui
                    .small_button(format!(
                        "{} {}",
                        ph::NUMBER_CIRCLE_TWO,
                        s.t("logs-chart-set-b")
                    ))
                    .clicked()
                {
                    self.window_b = Some(r);
                    clear_sel = true;
                }
            }
            if self.window_a.is_some() || self.window_b.is_some() {
                let ready = self.window_a.is_some() && self.window_b.is_some();
                if ui
                    .add_enabled(
                        ready,
                        egui::Button::new(format!(
                            "{} {}",
                            ph::ARROWS_LEFT_RIGHT,
                            s.t("logs-chart-compare")
                        ))
                        .small(),
                    )
                    .tip(s.t("logs-chart-compare-tip"))
                    .clicked()
                {
                    self.diff_open = true;
                }
                if ui
                    .small_button(format!("{} {}", ph::BROOM, s.t("logs-chart-clear-windows")))
                    .clicked()
                {
                    self.window_a = None;
                    self.window_b = None;
                    self.diff_open = false;
                }
            }
        });
        if clear_sel {
            self.chart_sel = None;
        }
    }

    /// Where a range sits on the strip, as two fractions of its width.
    /// `None` when the range is wholly outside the window.
    fn span_fractions(
        &self,
        h: &crate::chart::Histogram,
        r: crate::chart::Range,
    ) -> Option<(f32, f32)> {
        let from = h.from?;
        let bucket = h.bucket().0.num_seconds().max(1) as f32;
        let total = h.bars.len() as f32;
        let a = (r.from - from).num_seconds() as f32 / bucket / total;
        let b = (r.to - from).num_seconds() as f32 / bucket / total;
        if b < 0.0 || a > 1.0 {
            return None;
        }
        Some((a.clamp(0.0, 1.0), b.clamp(0.0, 1.0)))
    }

    fn chip_row(&mut self, ui: &mut egui::Ui, s: &Services, theme: &Theme) {
        let mut remove: Option<usize> = None;
        let mut toggle: Option<usize> = None;
        // Levels read in the source's own words (docs/tools/logs.md §6).
        let aliases = self.shared.lock().aliases.clone();
        hs_ui::form::centred_row_wrapped(ui, |ui| {
            ui.label(egui::RichText::new(ph::FUNNEL).color(theme.text_muted));
            for (i, chip) in self.state.chips.iter().enumerate() {
                let fill = if chip.negate {
                    theme.error
                } else {
                    theme.accent
                };
                egui::Frame::new()
                    .fill(fill.linear_multiply(0.18))
                    .stroke(egui::Stroke::new(1.0, fill))
                    .corner_radius(egui::CornerRadius::same(10))
                    .inner_margin(egui::Margin::symmetric(8, 2))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            if ui
                                .add(
                                    egui::Label::new(chip.label_with(&aliases))
                                        .sense(egui::Sense::click()),
                                )
                                .tip(s.t("logs-chip-negate-tip"))
                                .clicked()
                            {
                                toggle = Some(i);
                            }
                            if ui
                                .add(
                                    egui::Label::new(egui::RichText::new(ph::X).small())
                                        .sense(egui::Sense::click()),
                                )
                                .clicked()
                            {
                                remove = Some(i);
                            }
                        });
                    });
            }
            if ui
                .small_button(format!("{} {}", ph::PLUS, s.t("logs-add-chip")))
                .clicked()
            {
                self.new_chip = Some(NewChip {
                    level: Level::Warn,
                    ..Default::default()
                });
            }
            if !self.state.chips.is_empty() {
                if ui
                    .small_button(format!("{} {}", ph::BROOM, s.t("logs-clear-chips")))
                    .clicked()
                {
                    self.state.chips.clear();
                    self.chips_changed();
                }
                if ui
                    .small_button(format!("{} {}", ph::FLOPPY_DISK, s.t("logs-save-preset")))
                    .clicked()
                {
                    self.preset_name = Some(String::new());
                }
            }
            if self.find.open {
                ui.separator();
                ui.label(ph::MAGNIFYING_GLASS);
                let r = ui.add(
                    hs_ui::form::line_edit(&mut self.find.text)
                        .hint_text(s.t("logs-find-hint"))
                        .desired_width(180.0),
                );
                if r.changed() {
                    self.find.at = 0;
                }
                self.find_hits();
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if enter {
                    self.find_step(true);
                    r.request_focus();
                }
                ui.label(
                    egui::RichText::new(if self.find.hits.is_empty() {
                        s.t("logs-find-none")
                    } else {
                        format!("{}/{}", self.find.at + 1, self.find.hits.len())
                    })
                    .small()
                    .color(theme.text_muted),
                );
                if ui.small_button(ph::CARET_UP).clicked() {
                    self.find_step(false);
                }
                if ui.small_button(ph::CARET_DOWN).clicked() {
                    self.find_step(true);
                }
                if ui.small_button(ph::X).clicked() {
                    self.find.open = false;
                    self.find.text.clear();
                }
            }
        });
        if let Some(i) = toggle {
            self.state.chips[i].negate = !self.state.chips[i].negate;
            self.chips_changed();
        }
        if let Some(i) = remove {
            self.state.chips.remove(i);
            self.chips_changed();
        }
        ui.separator();
    }

    fn status_line(&mut self, ui: &mut egui::Ui, s: &Services, theme: &Theme) {
        let (total, dropped, rotations, cut, stderr, http) = {
            let sh = self.shared.lock();
            (
                sh.records.len(),
                sh.dropped,
                sh.rotations,
                sh.truncated_start,
                sh.stderr.last().cloned(),
                sh.http
                    .as_ref()
                    .filter(|h| !h.url.is_empty())
                    .map(|h| (h.capped, h.ranges, h.too_big)),
            )
        };
        // An HTTP server's chip only says Failed, and an Elasticsearch
        // source's too; with lines already in the list the pane has no
        // error state, so the sentence is here.
        let failed = match (&self.state.spec, self.shared.lock().status.clone()) {
            (
                Some(SourceSpec::Http { .. } | SourceSpec::Elasticsearch { .. }),
                Status::Failed(e),
            ) => Some(hs_core::fmt::sentence(&e)),
            _ => None,
        };
        // What an Elasticsearch source has to say of its reads (elk.md
        // §5): an answer that was only part of what matches, an interval
        // that could not keep up, and what had to be left out.
        let elastic_notes: Vec<String> = match self.shared.lock().elastic.as_ref() {
            Some(info) => info
                .partial
                .iter()
                .map(|p| p.sentence(s))
                .chain(info.behind.then(|| s.t("logs-elastic-behind")))
                .chain(info.shortened.then(|| s.t("logs-elastic-shortened")))
                .chain(info.passed_over.then(|| s.t("logs-elastic-passed-over")))
                .collect(),
            None => Vec::new(),
        };
        // Air above the status line, so it is not flush against the time
        // strip (owner's CR-0040).
        ui.add_space(form::PANE_GAP);
        ui.horizontal_wrapped(|ui| {
            if self.unseen > 0 {
                if ui
                    .button(
                        egui::RichText::new(
                            s.i18n
                                .t_args("logs-new-lines", &[("n", &self.unseen.to_string())]),
                        )
                        .color(theme.accent),
                    )
                    .clicked()
                {
                    self.unseen = 0;
                    if !self.filtered.is_empty() {
                        self.scroll_to = Some(self.filtered.len() - 1);
                    }
                    self.state.follow = true;
                }
                ui.separator();
            }
            let mut text = s.i18n.t_args(
                "logs-shown",
                &[
                    ("shown", &self.filtered.len().to_string()),
                    ("total", &total.to_string()),
                ],
            );
            if dropped > 0 {
                text.push_str(&format!(
                    " · {}",
                    s.i18n
                        .t_args("logs-dropped", &[("n", &dropped.to_string())])
                ));
            }
            if cut {
                text.push_str(&format!(" · {}", s.t("logs-truncated-start")));
            }
            if rotations > 0 {
                text.push_str(&format!(
                    " · {}",
                    s.i18n
                        .t_args("logs-rotations", &[("n", &rotations.to_string())])
                ));
            }
            // What an HTTP server's file was read with (§22).
            if let Some((capped, ranges, too_big)) = http {
                if let Some(n) = capped {
                    text.push_str(&format!(
                        " · {}",
                        s.i18n.t_args("logs-http-capped", &[("n", &n.to_string())])
                    ));
                }
                if too_big {
                    text.push_str(&format!(" · {}", s.t("logs-http-too-big")));
                } else if !ranges {
                    text.push_str(&format!(" · {}", s.t("logs-http-whole-reads")));
                }
            }
            if !self.state.bookmarks.is_empty() {
                text.push_str(&format!(
                    " · {}",
                    s.i18n.t_args(
                        "logs-bookmarks",
                        &[("n", &self.state.bookmarks.len().to_string())]
                    )
                ));
            }
            text.push_str(&format!(
                " · {}",
                if self.state.local_time {
                    s.t("logs-tz-local")
                } else {
                    "UTC".into()
                }
            ));
            ui.label(egui::RichText::new(text).small().color(theme.text_muted));
            if let Some(e) = stderr {
                ui.separator();
                ui.label(egui::RichText::new(e).small().color(theme.warning));
            }
            for note in &elastic_notes {
                ui.separator();
                ui.label(egui::RichText::new(note).small().color(theme.warning));
            }
            if let Some(e) = failed {
                ui.separator();
                ui.label(egui::RichText::new(e).small().color(theme.error));
            }
        });
        self.status_text.clear();
    }

    fn list(&mut self, ui: &mut egui::Ui, s: &Services, theme: &Theme) {
        let row_h = 20.0;
        let structured = {
            let sh = self.shared.lock();
            sh.format.structured()
        };
        let pinned: Vec<String> = self.state.pinned.clone();
        // The list shows what would leave the tab, so a secret is masked in
        // the message, in a pinned column and in the accessibility label.
        let mask = self.state.mask.then_some(&self.redactor);
        let local = self.state.local_time;
        let bookmarks: Vec<u64> = self.state.bookmarks.iter().map(|(l, _)| *l).collect();
        let stick = self.state.follow && !self.paused && self.scroll_to.is_none();
        // How wide the widest line needs. The rows are monospaced, so one
        // glyph width answers for all of them. Without this the rows only
        // ever claimed the width already on screen, so `ScrollArea::both`
        // had nothing to scroll and a long line was simply cut off - and
        // opening the assistant made the cut land mid-sentence (owner's
        // report, 2026-10-23).
        let ppp = ui.ctx().pixels_per_point();
        if self.glyph_w <= 0.0 || (self.glyph_at - ppp).abs() > f32::EPSILON {
            self.glyph_w = ui
                .ctx()
                .fonts_mut(|f| f.glyph_width(&egui::FontId::monospace(12.5), 'M'));
            self.glyph_at = ppp;
        }
        let glyph = self.glyph_w;
        let (longest, last_line) = {
            let sh = self.shared.lock();
            (sh.max_chars, sh.records.last().map(|r| r.line).unwrap_or(0))
        };
        let line_w = line_column_width(last_line, glyph);
        let text_w =
            TEXT_COLUMN_X + line_w + pinned.len() as f32 * 150.0 + longest as f32 * glyph + 24.0;
        let mut area = egui::ScrollArea::both()
            .id_salt("logs-list")
            .auto_shrink([false, false])
            .stick_to_bottom(stick);
        // `show_rows` lays rows out at `row_h` plus the item spacing; the
        // offsets below must use that pitch or a jump lands rows short.
        let pitch = row_h + ui.spacing().item_spacing.y;
        if let Some(pos) = self.scroll_to.take() {
            let y = pos as f32 * pitch;
            area = area.vertical_scroll_offset((y - 60.0).max(0.0));
        } else if self.rows_cut > 0 && !stick {
            let y = self.list_offset - self.rows_cut as f32 * pitch;
            area = area.vertical_scroll_offset(y.max(0.0));
        }
        self.rows_cut = 0;
        // One entry per drawn row: the filtered position it shows, and
        // how many records it stands for (1 unless a run is folded).
        // With nothing folded a row is its own position, and no list of
        // two hundred thousand of them is made on each frame.
        let mut view: Vec<(usize, usize)> = Vec::new();
        if self.rows_collapse {
            for row in &self.rows {
                match row {
                    crate::shape::Row::One(p) => view.push((*p, 1)),
                    crate::shape::Row::Run { first, count, span } => {
                        if self.expanded.contains(&span.0) {
                            view.extend((span.0..=span.1).map(|p| (p, 1)));
                        } else {
                            view.push((*first, *count));
                        }
                    }
                }
            }
        }
        let folded = self.rows_collapse;
        let n = if folded { view.len() } else { self.rows.len() };
        let mut clicked: Option<usize> = None;
        let mut toggle_run: Option<usize> = None;
        let find_hit: Option<usize> = self
            .find
            .hits
            .get(self.find.at)
            .copied()
            .filter(|_| self.find.open);
        let out = area.show_rows(ui, row_h, n, |ui, range| {
            ui.set_min_width(ui.available_width());
            let sh = self.shared.lock();
            // Column widths: line, time, level, pinned fields.
            let mono = egui::FontId::monospace(12.5);
            for row_i in range {
                let (pos, run) = if folded {
                    let Some(&at) = view.get(row_i) else {
                        continue;
                    };
                    at
                } else {
                    (row_i, 1)
                };
                let Some(&idx) = self.filtered.get(pos) else {
                    continue;
                };
                let Some(r) = sh.records.get(idx) else {
                    continue;
                };
                let selected = self.selected == Some(idx);
                let paint = self.highlights.paint(r);
                let (rect, resp) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width().max(400.0).max(text_w), row_h),
                    egui::Sense::click(),
                );
                if selected {
                    ui.painter()
                        .rect_filled(rect, 2.0, theme.accent.linear_multiply(0.25));
                } else if find_hit == Some(pos) {
                    ui.painter()
                        .rect_filled(rect, 2.0, theme.warning.linear_multiply(0.25));
                } else if row_i % 2 == 1 {
                    ui.painter()
                        .rect_filled(rect, 0.0, theme.surface.linear_multiply(0.5));
                }
                if bookmarks.contains(&r.line) {
                    ui.painter().rect_filled(
                        egui::Rect::from_min_size(rect.min, egui::vec2(3.0, rect.height())),
                        0.0,
                        theme.warning,
                    );
                }
                let mut x = rect.min.x + 8.0;
                let y = rect.center().y;
                let p = ui.painter();
                let text_colour = match paint {
                    Some((c, _)) => egui::Color32::from_rgb(c[0], c[1], c[2]),
                    None => theme.text,
                };
                p.text(
                    egui::pos2(x, y),
                    egui::Align2::LEFT_CENTER,
                    r.line.to_string(),
                    mono.clone(),
                    theme.text_muted,
                );
                x += line_w;
                let t = time_text(r, local);
                p.text(
                    egui::pos2(x, y),
                    egui::Align2::LEFT_CENTER,
                    t,
                    mono.clone(),
                    theme.text_muted,
                );
                x += 96.0;
                if let Some(l) = r.level {
                    p.text(
                        egui::pos2(x, y),
                        egui::Align2::LEFT_CENTER,
                        l.label(),
                        egui::FontId::monospace(11.5),
                        level_colour(theme, l),
                    );
                }
                x += 52.0;
                if structured {
                    for f in &pinned {
                        let v = r.field(f).unwrap_or("");
                        let mut v: String = v.chars().take(24).collect();
                        if let Some(red) = mask {
                            v = red.apply(&v);
                        }
                        p.text(
                            egui::pos2(x, y),
                            egui::Align2::LEFT_CENTER,
                            v,
                            mono.clone(),
                            theme.text_muted,
                        );
                        x += 150.0;
                    }
                }
                let line = if structured && !r.message.is_empty() {
                    let m = r.message.replace('\n', " ⏎ ");
                    match mask {
                        Some(red) => red.apply(&m),
                        None => m,
                    }
                } else {
                    one_line(r, mask)
                };
                let font = if paint.is_some_and(|(_, b)| b) {
                    egui::FontId::monospace(13.0)
                } else {
                    mono.clone()
                };
                // The level word inside the line is painted in the level's
                // own colour, whatever the format: `level=info` reads as
                // info at a glance, the same as the level column does
                // (owner's request, 2026-10-23). A highlight rule still
                // wins, because the user asked for that one by hand.
                match crate::parse::level_span(&line).filter(|_| paint.is_none()) {
                    Some((span, l)) => {
                        let mut job = egui::text::LayoutJob::default();
                        let plain = egui::TextFormat::simple(font.clone(), text_colour);
                        let lit = egui::TextFormat::simple(font.clone(), level_colour(theme, l));
                        job.append(&line[..span.start], 0.0, plain.clone());
                        job.append(&line[span.clone()], 0.0, lit);
                        job.append(&line[span.end..], 0.0, plain);
                        let galley = ui.ctx().fonts_mut(|f| f.layout_job(job));
                        p.galley(
                            egui::pos2(x, y - galley.size().y * 0.5),
                            galley,
                            text_colour,
                        );
                    }
                    None => {
                        p.text(
                            egui::pos2(x, y),
                            egui::Align2::LEFT_CENTER,
                            line,
                            font,
                            text_colour,
                        );
                    }
                }
                if run > 1 {
                    let tag = format!("×{run}");
                    let g = egui::FontId::proportional(11.0);
                    let w = 34.0;
                    let tag_rect = egui::Rect::from_min_size(
                        egui::pos2(rect.max.x - w - 8.0, rect.center().y - 8.0),
                        egui::vec2(w, 16.0),
                    );
                    p.rect_filled(tag_rect, 8.0, theme.surface_hover);
                    p.text(
                        tag_rect.center(),
                        egui::Align2::CENTER_CENTER,
                        tag,
                        g,
                        theme.text_muted,
                    );
                }
                if resp.clicked() {
                    if run > 1 {
                        // Opening a run shows its records; it does not
                        // select one, because the user asked to see them.
                        toggle_run = Some(pos + 1 - run);
                    } else {
                        clicked = Some(idx);
                    }
                }
                resp.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::Button, true, one_line(r, mask))
                });
            }
        });
        // At the bottom when the last row is within the viewport.
        self.list_offset = out.state.offset.y;
        let content_h = n as f32 * pitch;
        self.at_bottom = out.state.offset.y + out.inner_rect.height() >= content_h - pitch * 2.0;
        if self.at_bottom && !self.paused {
            self.unseen = 0;
        }
        if let Some(first) = toggle_run {
            // Opening a run shows its records; closing it folds them back.
            if !self.expanded.remove(&first) {
                self.expanded.insert(first);
            }
        }
        if let Some(i) = clicked {
            self.selected = if self.selected == Some(i) {
                None
            } else {
                Some(i)
            };
            if self.selected.is_some() {
                self.state.follow = false;
            }
        }
        // The list is the one surface a drag scrolls, so a scroll up ends
        // following; a scroll back to the bottom does not restart it, the
        // Follow toggle and the badge do.
        if ui.input(|i| i.smooth_scroll_delta.y > 0.0)
            && out
                .inner_rect
                .contains(ui.input(|i| i.pointer.hover_pos().unwrap_or_default()))
        {
            self.state.follow = false;
        }
        let _ = s;
    }

    fn detail(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext, theme: &Theme) {
        let s = cx.services;
        let Some(i) = self.selected else { return };
        let rec = {
            let sh = self.shared.lock();
            sh.records.get(i).cloned()
        };
        let Some(rec) = rec else {
            self.selected = None;
            return;
        };
        ui.add_space(form::PANE_GAP);
        ui.horizontal_wrapped(|ui| {
            ui.label(
                egui::RichText::new(format!(
                    "{} {}  {}  {}",
                    s.t("logs-record"),
                    rec.line,
                    time_text(&rec, self.state.local_time),
                    rec.level.map(|l| l.label()).unwrap_or("")
                ))
                .strong(),
            );
            if ui
                .small_button(format!("{} {}", ph::CLIPBOARD_TEXT, s.t("logs-copy")))
                .clicked()
            {
                ui.ctx().copy_text(self.leaving(&rec.raw));
            }
            if !rec.fields.is_empty()
                && ui
                    .small_button(format!("{} {}", ph::BRACKETS_CURLY, s.t("logs-copy-json")))
                    .clicked()
            {
                let map: serde_json::Map<String, serde_json::Value> = rec
                    .fields
                    .iter()
                    .map(|(k, v)| (k.clone(), serde_json::Value::String(v.clone())))
                    .collect();
                let json = serde_json::to_string_pretty(&map).unwrap_or_default();
                ui.ctx().copy_text(self.leaving(&json));
            }
            let marked = self.state.bookmarks.iter().any(|(l, _)| *l == rec.line);
            if hs_ui::form::selectable_label(
                ui,
                marked,
                format!("{} {}", ph::BOOKMARK_SIMPLE, s.t("logs-bookmark")),
            )
            .clicked()
            {
                self.toggle_bookmark();
            }
            if let Some(at) = rec.ts
                && ui
                    .small_button(format!(
                        "{} {}",
                        ph::CLOCK_COUNTER_CLOCKWISE,
                        s.t("logs-timeline")
                    ))
                    .tip(s.t("logs-timeline-tip"))
                    .clicked()
            {
                cx.actions.push(timeline_at(at));
            }
            if let Some(c) = PATH_LINE.captures(&rec.raw)
                && ui
                    .small_button(format!("{} {}", ph::FILE_TEXT, s.t("logs-open-in-editor")))
                    .tip(c.get(0).map(|m| m.as_str().to_string()).unwrap_or_default())
                    .clicked()
            {
                let raw = c.get(1).unwrap().as_str().to_string();
                let line = c.get(2).and_then(|m| m.as_str().parse::<u32>().ok());
                // A log line carries a path as the program that wrote it saw
                // it, which is usually relative ("crates/hs-core/src/lib.rs").
                // Handing that to the editor unresolved made it resolve
                // against the process's working directory: outside a shell
                // started in the right folder it matched nothing, the editor
                // opened a blank Untitled tab and the only clue was a toast
                // (BUG-0037). Resolve it here, as the terminal's link handler
                // does, and say so rather than opening an empty editor.
                let roots: Vec<PathBuf> = s
                    .projects
                    .read()
                    .all()
                    .iter()
                    .map(|p| p.root.clone())
                    .collect();
                match resolve_record_path(&raw, self.state.spec.as_ref(), &roots) {
                    Some(uri) => cx.open("editor", Some(OpenRequest::File { uri, line })),
                    None => cx.toast(
                        ToastLevel::Warning,
                        s.i18n.t_args("logs-open-missing", &[("path", &raw)]),
                    ),
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button(ph::X).clicked() {
                    self.selected = None;
                }
            });
        });
        ui.separator();
        ui.add_space(form::PANE_GAP);
        egui::ScrollArea::vertical()
            .id_salt("logs-detail-scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if !rec.fields.is_empty() {
                    let mut add_chip: Option<Chip> = None;
                    let mut pin: Option<String> = None;
                    // Keyed by record: a Grid keeps the tallest row it has
                    // seen under an id, and egui memory outlives the selection.
                    egui::Grid::new(("logs-fields", rec.line))
                        .num_columns(3)
                        .striped(true)
                        .spacing([12.0, 2.0])
                        .show(ui, |ui| {
                            for (k, v) in &rec.fields {
                                ui.label(
                                    egui::RichText::new(k).monospace().color(theme.text_muted),
                                );
                                // Actions sit in a fixed column before the
                                // value; the value takes what is left (a
                                // wrapped label in a grid otherwise shrinks
                                // to last frame's width).
                                ui.horizontal(|ui| {
                                    if ui
                                        .small_button(ph::FUNNEL)
                                        .tip(s.t("logs-filter-by"))
                                        .clicked()
                                    {
                                        add_chip =
                                            Some(Chip::new(ChipKind::Field(k.clone(), v.clone())));
                                    }
                                    if ui
                                        .small_button(ph::EYE_SLASH)
                                        .tip(s.t("logs-exclude"))
                                        .clicked()
                                    {
                                        add_chip = Some(Chip {
                                            kind: ChipKind::Field(k.clone(), v.clone()),
                                            negate: true,
                                        });
                                    }
                                    let pinned = self.state.pinned.contains(k);
                                    if hs_ui::form::add_selectable(
                                        ui,
                                        egui::Button::selectable(pinned, ph::PUSH_PIN).small(),
                                    )
                                    .tip(s.t("logs-pin-column"))
                                    .clicked()
                                    {
                                        pin = Some(k.clone());
                                    }
                                });
                                ui.scope(|ui| {
                                    // logs-detail-value
                                    let w = ui.available_width();
                                    ui.set_min_width(w);
                                    ui.set_max_width(w);
                                    // One line per field: a wrapped label's first-frame
                                    // height sticks in the grid. The raw record below
                                    // carries the whole value.
                                    ui.add(
                                        egui::Label::new(egui::RichText::new(v).monospace())
                                            .truncate(),
                                    )
                                    .tip(v);
                                });
                                ui.end_row();
                            }
                        });
                    if let Some(c) = add_chip {
                        self.state.chips.push(c);
                        self.chips_changed();
                    }
                    if let Some(k) = pin {
                        if let Some(p) = self.state.pinned.iter().position(|x| *x == k) {
                            self.state.pinned.remove(p);
                        } else {
                            self.state.pinned.push(k);
                        }
                    }
                    ui.separator();
                }
                let mut raw = self.leaving(&rec.raw);
                ui.add(
                    egui::TextEdit::multiline(&mut raw)
                        .code_editor()
                        .desired_width(f32::INFINITY)
                        .interactive(false),
                );
            });
    }

    fn dialogs(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext, theme: &Theme) {
        let s = cx.services.clone();
        // Add Source.
        if let Some(mut a) = self.add.take() {
            let mut done = false;
            let mut cancel = false;
            let kinds = [
                "logs-kind-local",
                "logs-kind-ssh",
                "logs-kind-command",
                "logs-kind-remote-command",
                "logs-kind-paste",
                "logs-kind-journald",
                "logs-kind-eventlog",
                "logs-kind-grafana",
                "logs-kind-http",
                "logs-kind-elastic",
            ];
            // A modal and a grid both remember their last size, so each
            // kind has its own: a short form after a tall one would open
            // as a few rows in a large empty box.
            let kind_was = a.kind;
            let m = egui::Modal::new(egui::Id::new(("logs-add", kind_was))).show(ui.ctx(), |ui| {
                ui.set_width(520.0);
                ui.heading(s.t("logs-add-source-title"));
                ui.add_space(6.0);
                let switched = form::field_grid(ui, ("logs-add-grid", kind_was), |ui| {
                    form::label(ui, &s.t("logs-kind"));
                    form::mark_combo(
                        ui,
                        // Every kind in view, none below a scroll: the
                        // marked rows are taller than egui's 200 px.
                        egui::ComboBox::from_id_salt("logs-add-kind").height(480.0),
                        add_kind_mark(a.kind, theme),
                        s.t(kinds[a.kind]),
                        |ui| {
                            for (i, k) in kinds.iter().enumerate() {
                                form::mark_selectable_value(
                                    ui,
                                    &mut a.kind,
                                    i,
                                    add_kind_mark(i, theme),
                                    s.t(k),
                                );
                            }
                        },
                    );
                    ui.end_row();
                    a.kind_changed(kind_was);
                    // The new kind's form is drawn next frame, in its own
                    // modal and grid: drawn here it would be measured into
                    // the old kind's, which then opened that tall (BUG-0136).
                    if a.kind != kind_was {
                        return true;
                    }
                    match a.kind {
                        0 => {
                            form::label(ui, &s.t("logs-path"));
                            hs_ui::form::centred_row(ui, |ui| {
                                form::text_field_width(ui, &mut a.path, "C:\\logs\\app.log", 300.0);
                                let browse = ui
                                    .button(format!("{} {}", ph::FOLDER_OPEN, s.t("logs-browse")))
                                    .clicked();
                                if let Some(p) =
                                    hs_core::file_dialog::one("logs-add-browse", browse, || {
                                        hs_core::file_dialog::Dialog::new().pick_file()
                                    })
                                {
                                    a.path = p.to_string_lossy().to_string();
                                }
                            });
                            ui.end_row();
                        }
                        1 | 3 => {
                            form::label(ui, &s.t("logs-connection"));
                            let conns: Vec<(String, String, hs_ui::icons::ConnIcon)> = s
                                .connections
                                .read()
                                .of_kind("ssh")
                                .map(|c| {
                                    let icon = hs_ui::icons::profile_conn_icon(c);
                                    (c.id.clone(), c.name.clone(), icon)
                                })
                                .collect();
                            let current = conns.iter().find(|(id, ..)| *id == a.conn_id);
                            let current_mark = match current {
                                Some((.., icon)) => hs_ui::form::Mark::conn(*icon, theme),
                                None => hs_ui::form::Mark::glyph(
                                    hs_ui::icons::connection_icon("ssh", ""),
                                    Some(theme.text_muted),
                                ),
                            };
                            let current = current
                                .map(|(_, n, _)| n.clone())
                                .unwrap_or_else(|| s.t("logs-pick-connection"));
                            let grown =
                                hs_ui::form::growing_combo(ui, egui::Id::new("logs-add-conn"));
                            hs_ui::form::mark_combo(ui, grown, current_mark, current, |ui| {
                                for (id, name, icon) in &conns {
                                    hs_ui::form::mark_selectable_value(
                                        ui,
                                        &mut a.conn_id,
                                        id.clone(),
                                        hs_ui::form::Mark::conn(*icon, theme),
                                        name,
                                    );
                                }
                            });
                            ui.end_row();
                            if a.kind == 1 {
                                form::label(ui, &s.t("logs-remote-path"));
                                form::text_field(ui, &mut a.path, "/var/log/app/app.log");
                                ui.end_row();
                                form::label(ui, &s.t("logs-tail-lines"));
                                ui.add(hs_ui::scroll::Wheel(
                                    egui::DragValue::new(&mut a.tail_lines).range(0..=100_000),
                                ));
                                ui.end_row();
                            } else {
                                form::label(ui, &s.t("logs-command"));
                                form::text_field(ui, &mut a.command, "journalctl -f -u app");
                                ui.end_row();
                            }
                        }
                        2 => {
                            form::label(ui, &s.t("logs-command"));
                            form::text_field(ui, &mut a.command, "docker logs -f shop-api");
                            ui.end_row();
                        }
                        5 => {
                            // journald as JSON: local, or on an SSH host.
                            form::label(ui, &s.t("logs-connection"));
                            let conns: Vec<(String, String, hs_ui::icons::ConnIcon)> = s
                                .connections
                                .read()
                                .of_kind("ssh")
                                .map(|c| {
                                    let icon = hs_ui::icons::profile_conn_icon(c);
                                    (c.id.clone(), c.name.clone(), icon)
                                })
                                .collect();
                            let current = conns.iter().find(|(id, ..)| *id == a.conn_id);
                            let current_mark = match current {
                                Some((.., icon)) => hs_ui::form::Mark::conn(*icon, theme),
                                None => hs_ui::form::Mark::conn(
                                    hs_ui::icons::os_conn_icon(std::env::consts::OS),
                                    theme,
                                ),
                            };
                            let current = current
                                .map(|(_, n, _)| n.clone())
                                .unwrap_or_else(|| s.t("logs-this-machine"));
                            let grown =
                                hs_ui::form::growing_combo(ui, egui::Id::new("logs-add-conn-j"));
                            hs_ui::form::mark_combo(ui, grown, current_mark, current, |ui| {
                                hs_ui::form::mark_selectable_value(
                                    ui,
                                    &mut a.conn_id,
                                    String::new(),
                                    hs_ui::form::Mark::conn(
                                        hs_ui::icons::os_conn_icon(std::env::consts::OS),
                                        theme,
                                    ),
                                    s.t("logs-this-machine"),
                                );
                                for (id, name, icon) in &conns {
                                    hs_ui::form::mark_selectable_value(
                                        ui,
                                        &mut a.conn_id,
                                        id.clone(),
                                        hs_ui::form::Mark::conn(*icon, theme),
                                        name,
                                    );
                                }
                            });
                            ui.end_row();
                            form::label(ui, &s.t("logs-unit"));
                            form::text_field(ui, &mut a.unit, "nginx.service");
                            ui.end_row();
                            form::label(ui, &s.t("logs-tail-lines"));
                            ui.add(hs_ui::scroll::Wheel(
                                egui::DragValue::new(&mut a.tail_lines).range(0..=100_000),
                            ));
                            ui.end_row();
                        }
                        7 => {
                            // A new source starts with the engine's usual
                            // history; the field was zero until chosen.
                            if a.tail_lines == 0 {
                                a.tail_lines = 2000;
                            }
                            form::label(ui, &s.t("logs-connection"));
                            let conns: Vec<(String, String, hs_ui::icons::ConnIcon)> = s
                                .connections
                                .read()
                                .of_kind("grafana")
                                .map(|c| {
                                    let icon = hs_ui::icons::profile_conn_icon(c);
                                    (c.id.clone(), c.name.clone(), icon)
                                })
                                .collect();
                            let current = conns.iter().find(|(id, ..)| *id == a.conn_id);
                            let current_mark = match current {
                                Some((.., icon)) => hs_ui::form::Mark::conn(*icon, theme),
                                None => hs_ui::form::Mark::glyph(
                                    hs_ui::icons::connection_icon("grafana", ""),
                                    Some(theme.text_muted),
                                ),
                            };
                            let current = current
                                .map(|(_, n, _)| n.clone())
                                .unwrap_or_else(|| s.t("logs-pick-connection"));
                            let grown =
                                hs_ui::form::growing_combo(ui, egui::Id::new("logs-add-conn"));
                            hs_ui::form::mark_combo(ui, grown, current_mark, current, |ui| {
                                for (id, name, icon) in &conns {
                                    hs_ui::form::mark_selectable_value(
                                        ui,
                                        &mut a.conn_id,
                                        id.clone(),
                                        hs_ui::form::Mark::conn(*icon, theme),
                                        name,
                                    );
                                }
                            });
                            ui.end_row();
                            ensure_grafana_sources(&a.grafana, &s, &a.conn_id);
                            form::label(ui, &s.t("logs-datasource"));
                            let listing = {
                                let g = a.grafana.lock();
                                g.state.clone()
                            };
                            let list = match &listing {
                                Some(Ok(list)) => list.clone(),
                                _ => Vec::new(),
                            };
                            let chosen = list
                                .iter()
                                .find(|(uid, ..)| *uid == a.datasource)
                                .map(|(_, name, ty)| format!("{name} ({ty})"))
                                .unwrap_or_else(|| {
                                    if a.datasource.is_empty() {
                                        s.t("logs-datasource-pick")
                                    } else {
                                        a.datasource.clone()
                                    }
                                });
                            hs_ui::form::growing_combo(ui, egui::Id::new("logs-grafana-ds"))
                                .selected_text(chosen)
                                .show_ui(ui, |ui| {
                                    for (uid, name, ty) in &list {
                                        if hs_ui::form::selectable_label(
                                            ui,
                                            a.datasource == *uid,
                                            format!("{name} ({ty})"),
                                        )
                                        .clicked()
                                        {
                                            a.datasource = uid.clone();
                                            a.datasource_type = ty.clone();
                                        }
                                    }
                                });
                            ui.end_row();
                            match &listing {
                                Some(Err(e)) => {
                                    form::row_hint(ui, theme, &hs_core::fmt::sentence(e));
                                }
                                _ if list.is_empty() && !a.conn_id.is_empty() => {
                                    form::row_hint(ui, theme, &s.t("logs-datasource-hint"));
                                }
                                _ => {}
                            }
                            form::label(ui, &s.t("logs-query"));
                            ui.add(
                                egui::TextEdit::multiline(&mut a.query)
                                    .hint_text(s.t("logs-query-hint"))
                                    .code_editor()
                                    .desired_rows(3)
                                    .desired_width(f32::INFINITY),
                            );
                            ui.end_row();
                            form::label(ui, &s.t("logs-follow"));
                            hs_ui::form::centred_row(ui, |ui| {
                                ui.checkbox(&mut a.follow, "");
                                ui.add(hs_ui::scroll::Wheel(
                                    egui::DragValue::new(&mut a.follow_secs)
                                        .range(1..=30)
                                        .suffix(" s"),
                                ));
                            });
                            ui.end_row();
                            form::label(ui, &s.t("logs-tail-lines"));
                            ui.add(hs_ui::scroll::Wheel(
                                egui::DragValue::new(&mut a.tail_lines).range(1..=5000),
                            ));
                            ui.end_row();
                        }
                        8 => {
                            // A new source starts with the usual history.
                            if a.tail_lines == 0 {
                                a.tail_lines = 2000;
                            }
                            form::label(ui, &s.t("logs-http-url"));
                            form::text_field(ui, &mut a.url, "http://10.0.0.5:9000/app/");
                            ui.end_row();
                            let target = a.http_typed().target.clone();
                            let hint = match &target {
                                Err(crate::http::UrlError::SignIn) => "logs-http-url-signin",
                                Err(crate::http::UrlError::Invalid) if !a.url.trim().is_empty() => {
                                    "logs-http-url-invalid"
                                }
                                _ => "logs-http-url-hint",
                            };
                            form::row_hint(ui, theme, &s.t(hint));
                            form::label(ui, &s.t("logs-follow"));
                            hs_ui::form::centred_row(ui, |ui| {
                                ui.checkbox(&mut a.follow, "");
                                ui.add(hs_ui::scroll::Wheel(
                                    egui::DragValue::new(&mut a.follow_secs)
                                        .range(1..=30)
                                        .suffix(" s"),
                                ));
                            });
                            ui.end_row();
                            form::label(ui, &s.t("logs-tail-lines"));
                            ui.add(hs_ui::scroll::Wheel(
                                egui::DragValue::new(&mut a.tail_lines).range(1..=100_000),
                            ));
                            ui.end_row();
                            form::row_hint(ui, theme, &s.t("logs-http-lines-hint"));
                            let (busy, answer) = {
                                let t = a.http_test.lock();
                                (t.busy, t.answer.clone())
                            };
                            form::label(ui, "");
                            hs_ui::form::centred_row(ui, |ui| {
                                let test = ui
                                    .add_enabled_ui(target.is_ok() && !busy, |ui| {
                                        form::button(
                                            ui,
                                            theme,
                                            ph::PLUGS_CONNECTED,
                                            &s.t("logs-http-test"),
                                        )
                                    })
                                    .inner;
                                if test.clicked()
                                    && let Ok(t) = &target
                                {
                                    start_http_test(&a.http_test, &s, t);
                                }
                                if busy {
                                    ui.spinner();
                                }
                            });
                            ui.end_row();
                            if let Some(answer) = &answer {
                                form::row_hint(ui, theme, &http_test_sentence(&s, answer));
                            }
                        }
                        9 => {
                            // A new source starts with the usual history.
                            if a.tail_lines == 0 {
                                a.tail_lines = 2000;
                            }
                            // Whether this frame changed what the source
                            // reads: a test's answer is for another then.
                            let mut edited = false;
                            form::label(ui, &s.t("logs-connection"));
                            let conns: Vec<(String, String, hs_ui::icons::ConnIcon)> = s
                                .connections
                                .read()
                                .of_kind("elasticsearch")
                                .map(|c| {
                                    let icon = hs_ui::icons::profile_conn_icon(c);
                                    (c.id.clone(), c.name.clone(), icon)
                                })
                                .collect();
                            let current = conns.iter().find(|(id, ..)| *id == a.conn_id);
                            let current_mark = match current {
                                Some((.., icon)) => hs_ui::form::Mark::conn(*icon, theme),
                                None => hs_ui::form::Mark::glyph(
                                    hs_ui::icons::connection_icon("elasticsearch", ""),
                                    Some(theme.text_muted),
                                ),
                            };
                            let current = current
                                .map(|(_, n, _)| n.clone())
                                .unwrap_or_else(|| s.t("logs-pick-connection"));
                            let grown =
                                hs_ui::form::growing_combo(ui, egui::Id::new("logs-add-conn"));
                            hs_ui::form::mark_combo(ui, grown, current_mark, current, |ui| {
                                for (id, name, icon) in &conns {
                                    edited |= hs_ui::form::mark_selectable_value(
                                        ui,
                                        &mut a.conn_id,
                                        id.clone(),
                                        hs_ui::form::Mark::conn(*icon, theme),
                                        name,
                                    )
                                    .changed();
                                }
                            });
                            ui.end_row();
                            // A connection just picked: its indices are
                            // read, and its default pattern starts the
                            // field when nothing is typed there yet.
                            if ensure_elastic_indices(&a.elastic, &s, &a.conn_id)
                                && a.index.trim().is_empty()
                            {
                                a.index = crate::elastic::default_index(&s, &a.conn_id);
                            }
                            let (indices, unread, fields, testing, tested) = {
                                let e = a.elastic.lock();
                                let (indices, unread) = match &e.indices {
                                    Some(Ok(list)) => (list.clone(), None),
                                    Some(Err(why)) => (Arc::default(), Some(why.clone())),
                                    None => (Arc::default(), None),
                                };
                                (indices, unread, e.fields.clone(), e.testing, e.test.clone())
                            };
                            form::label(ui, &s.t("logs-elastic-index"));
                            let index =
                                form::pick_field(ui, theme, &mut a.index, &indices, "logs-*");
                            ui.end_row();
                            edited |= index.changed();
                            // The list could not be read: the field is a
                            // plain one, and the reason is under it.
                            if let Some(why) = &unread {
                                form::row_hint(ui, theme, &hs_core::fmt::sentence(why));
                            }
                            // The pattern's date fields, read when the
                            // field is left rather than at every key.
                            if !index.has_focus() {
                                ensure_elastic_fields(&a.elastic, &s, &a.conn_id, a.index.trim());
                            }
                            form::label(ui, &s.t("logs-query"));
                            edited |= form::code_field(ui, &mut a.query, 3).changed();
                            ui.end_row();
                            form::row_hint(ui, theme, &s.t("logs-elastic-query-hint"));
                            form::label(ui, &s.t("logs-elastic-time-field"));
                            edited |= form::pick_field(
                                ui,
                                theme,
                                &mut a.time_field,
                                &fields,
                                crate::elastic::DEFAULT_TIME_FIELD,
                            )
                            .changed();
                            ui.end_row();
                            form::label(ui, &s.t("logs-follow"));
                            hs_ui::form::centred_row(ui, |ui| {
                                ui.checkbox(&mut a.follow, "");
                                ui.add(hs_ui::scroll::Wheel(
                                    egui::DragValue::new(&mut a.follow_secs)
                                        .range(1..=30)
                                        .suffix(" s"),
                                ));
                            });
                            ui.end_row();
                            form::label(ui, &s.t("logs-tail-lines"));
                            ui.add(hs_ui::scroll::Wheel(
                                egui::DragValue::new(&mut a.tail_lines)
                                    .range(1..=crate::elastic::MAX_LINES),
                            ));
                            ui.end_row();
                            form::row_hint(ui, theme, &s.t("logs-elastic-lines-hint"));
                            if edited {
                                a.elastic.lock().forget_test();
                            }
                            form::label(ui, "");
                            hs_ui::form::centred_row(ui, |ui| {
                                let ready = !a.conn_id.is_empty() && !a.index.trim().is_empty();
                                let test = ui
                                    .add_enabled_ui(ready && !testing, |ui| {
                                        form::button(
                                            ui,
                                            theme,
                                            ph::PLUGS_CONNECTED,
                                            &s.t("logs-http-test"),
                                        )
                                    })
                                    .inner;
                                if test.clicked() {
                                    start_elastic_test(
                                        &a.elastic,
                                        &s,
                                        &a.conn_id,
                                        &a.index,
                                        &a.query,
                                        &a.time_field,
                                    );
                                }
                                if testing {
                                    ui.spinner();
                                }
                            });
                            ui.end_row();
                            if let Some(answer) = &tested {
                                form::row_hint(ui, theme, &elastic_test_sentence(&s, answer));
                            }
                        }
                        6 => {
                            // Typed or chosen (CR-0112): the usual three in
                            // the list, any other log's name typed.
                            form::label(ui, &s.t("logs-eventlog-name"));
                            let channels = EVENT_LOGS.map(String::from);
                            form::pick_field(ui, theme, &mut a.log_name, &channels, "Application");
                            ui.end_row();
                            form::label(ui, &s.t("logs-tail-lines"));
                            ui.add(hs_ui::scroll::Wheel(
                                egui::DragValue::new(&mut a.tail_lines).range(0..=100_000),
                            ));
                            ui.end_row();
                        }
                        _ => {}
                    }
                    if a.kind != 4 {
                        // journald and the Event Log pin their parser.
                        if a.kind < 5 || a.kind == 8 {
                            form::label(ui, &s.t("logs-format"));
                            egui::ComboBox::from_id_salt("logs-add-format")
                                .selected_text(s.t(a.format.label_key()))
                                .show_ui(ui, |ui| {
                                    for f in Format::ALL {
                                        hs_ui::form::selectable_value(
                                            ui,
                                            &mut a.format,
                                            f,
                                            s.t(f.label_key()),
                                        );
                                    }
                                });
                            ui.end_row();
                        }
                        form::label(ui, &s.t("logs-name"));
                        let name_hint = if a.kind == 7 {
                            s.t("logs-name-hint-grafana")
                        } else if a.kind == 8 {
                            // The host and port the tab would be called.
                            match a.http_typed().host.as_str() {
                                "" => s.t("logs-name-hint-http"),
                                host => host.to_string(),
                            }
                        } else if a.kind == 9 {
                            // The pattern the tab would be called.
                            match a.index.trim() {
                                "" => s.t("logs-name-hint-elastic"),
                                index => index.to_string(),
                            }
                        } else {
                            s.t("logs-name-hint")
                        };
                        form::text_field(ui, &mut a.name, &name_hint);
                        ui.end_row();
                        form::label(ui, "");
                        ui.checkbox(&mut a.save, s.t("logs-save-to-workspace"));
                        ui.end_row();
                    }
                    false
                });
                if switched {
                    ui.ctx().request_repaint();
                    return;
                }
                if a.kind == 4 {
                    form::hint(ui, theme, &s.t("logs-paste-hint"));
                    ui.add(
                        egui::TextEdit::multiline(&mut a.pasted)
                            .code_editor()
                            .desired_rows(10)
                            .desired_width(f32::INFINITY),
                    );
                }
                if a.kind == 3 && self.protected_connection(&s, &a.conn_id) {
                    form::note(
                        ui,
                        theme,
                        hs_ui::icons::INFO,
                        &s.t("logs-protected-command"),
                    );
                }
                // What Open still needs, said rather than left as a dead
                // button (BUG-0115).
                let any_connection = AddSource::conn_kind(a.kind)
                    .is_none_or(|kind| s.connections.read().of_kind(kind).next().is_some());
                let missing = a.missing(any_connection);
                if let Some(key) = missing {
                    ui.add_space(form::ROW_GAP);
                    form::hint(ui, theme, &s.t(key));
                }
                ui.add_space(10.0);
                hs_ui::dialog::button_row(ui, |ui| {
                    let ready = missing.is_none();
                    if ui
                        .add_enabled(
                            ready,
                            egui::Button::new(format!("{} {}", ph::FOLDER_OPEN, s.t("logs-open"))),
                        )
                        .clicked()
                    {
                        done = true;
                    }
                    if ui.button(format!("{} {}", ph::X, s.t("cancel"))).clicked() {
                        cancel = true;
                    }
                });
            });
            if m.should_close() {
                cancel = true;
            }
            if done {
                if a.kind == 5 {
                    a.format = Format::Journal;
                    if a.name.trim().is_empty() {
                        a.name = if a.unit.trim().is_empty() {
                            "journald".to_string()
                        } else {
                            format!("journald: {}", a.unit.trim())
                        };
                    }
                }
                if a.kind == 6 {
                    a.format = Format::EventLog;
                    if a.name.trim().is_empty() {
                        a.name = format!("Event Log: {}", a.log_name.trim());
                    }
                }
                let (spec, text) = match a.kind {
                    5 => (
                        SourceSpec::Command {
                            conn_id: (!a.conn_id.is_empty()).then(|| a.conn_id.clone()),
                            command: crate::parse::journal_command(&a.unit, a.tail_lines),
                            stdin_secret: None,
                        },
                        None,
                    ),
                    6 => (
                        SourceSpec::Command {
                            conn_id: None,
                            command: crate::parse::eventlog_command(&a.log_name, a.tail_lines),
                            stdin_secret: None,
                        },
                        None,
                    ),
                    0 => (
                        SourceSpec::LocalFile {
                            path: a.path.trim().to_string(),
                        },
                        None,
                    ),
                    1 => (
                        SourceSpec::SshFile {
                            conn_id: a.conn_id.clone(),
                            path: a.path.trim().to_string(),
                        },
                        None,
                    ),
                    2 => (
                        SourceSpec::Command {
                            conn_id: None,
                            command: a.command.trim().to_string(),
                            stdin_secret: None,
                        },
                        None,
                    ),
                    3 => (
                        SourceSpec::Command {
                            conn_id: Some(a.conn_id.clone()),
                            command: a.command.trim().to_string(),
                            stdin_secret: None,
                        },
                        None,
                    ),
                    7 => (
                        SourceSpec::Grafana {
                            conn_id: a.conn_id.clone(),
                            datasource: a.datasource.clone(),
                            datasource_type: a.datasource_type.clone(),
                            query: a.query.trim().to_string(),
                            follow_secs: if a.follow { a.follow_secs.max(1) } else { 0 },
                        },
                        None,
                    ),
                    8 => {
                        let (url, file) = crate::http::split_url(&a.url).unwrap_or_default();
                        (
                            SourceSpec::Http {
                                url,
                                file,
                                follow_secs: if a.follow { a.follow_secs.max(1) } else { 0 },
                            },
                            None,
                        )
                    }
                    9 => (
                        SourceSpec::Elasticsearch {
                            conn_id: a.conn_id.clone(),
                            index: a.index.trim().to_string(),
                            query: a.query.trim().to_string(),
                            time_field: match a.time_field.trim() {
                                "" => crate::elastic::DEFAULT_TIME_FIELD.to_string(),
                                field => field.to_string(),
                            },
                            follow_secs: if a.follow { a.follow_secs.max(1) } else { 0 },
                        },
                        None,
                    ),
                    _ => (
                        SourceSpec::Text {
                            title: a
                                .pasted
                                .lines()
                                .next()
                                .unwrap_or("Pasted")
                                .chars()
                                .take(32)
                                .collect(),
                        },
                        Some(a.pasted.clone()),
                    ),
                };
                let name = if a.name.trim().is_empty() {
                    spec.label()
                } else {
                    a.name.trim().to_string()
                };
                let saved = SavedSource {
                    name,
                    spec: spec.clone(),
                    format: a.format,
                    tail_lines: a.tail_lines,
                    order: a.order,
                    ..Default::default()
                };
                if a.save && a.kind != 4 {
                    // A renamed source changes its file name, so the file
                    // it had has to go or the list shows both.
                    if let Some(was) = a.editing.as_deref()
                        && was != saved.name
                        && let Some(old) = self.saved.iter().find(|x| x.name == was)
                        && let Err(e) = old.delete(&self.logs_dir)
                    {
                        cx.toast(ToastLevel::Error, e.to_string());
                    }
                    match saved.save(&self.logs_dir) {
                        Ok(()) => {
                            lists_changed();
                            self.saved = SavedSource::load_all(&self.logs_dir);
                            self.lists_at = lists_version();
                        }
                        Err(e) => cx.toast(ToastLevel::Error, e.to_string()),
                    }
                }
                let elsewhere = opens_in_new_tab(self.is_home, self.state.spec.is_some());
                if a.editing.is_none() && elsewhere && text.is_none() {
                    cx.open_new_tab(
                        "logs",
                        Some(OpenRequest::Text {
                            mime: SPEC_MIME.into(),
                            body: serde_json::to_string(&saved).unwrap_or_default(),
                        }),
                    );
                } else if elsewhere {
                    cx.open_new_tab(
                        "logs",
                        Some(OpenRequest::Text {
                            mime: "text/plain".into(),
                            body: text.unwrap_or_default(),
                        }),
                    );
                } else {
                    self.open_spec(&s, spec, a.format, a.tail_lines, text);
                }
            } else if !cancel {
                self.add = Some(a);
            }
        }
        // Merge saved sources (§9).
        if let Some(mut picks) = self.merge_pick.take() {
            let mut open = false;
            let mut cancel = false;
            let m = egui::Modal::new(egui::Id::new("logs-merge")).show(ui.ctx(), |ui| {
                ui.set_width(460.0);
                ui.heading(s.t("logs-merge-title"));
                form::hint(ui, theme, &s.t("logs-merge-hint"));
                ui.add_space(6.0);
                if picks.is_empty() {
                    form::note(ui, theme, hs_ui::icons::INFO, &s.t("logs-merge-none"));
                }
                egui::ScrollArea::vertical()
                    .id_salt("logs-merge-list")
                    .max_height(300.0)
                    .show(ui, |ui| {
                        for (name, on) in picks.iter_mut() {
                            ui.checkbox(on, name.as_str());
                        }
                    });
                ui.add_space(10.0);
                let n = picks.iter().filter(|(_, on)| *on).count();
                hs_ui::dialog::button_row(ui, |ui| {
                    if ui
                        .add_enabled(
                            n >= 2,
                            egui::Button::new(format!(
                                "{} {}",
                                ph::ARROWS_MERGE,
                                s.t("logs-merge-open")
                            )),
                        )
                        .clicked()
                    {
                        open = true;
                    }
                    if ui.button(format!("{} {}", ph::X, s.t("cancel"))).clicked() {
                        cancel = true;
                    }
                });
            });
            if m.should_close() {
                cancel = true;
            }
            if open {
                let parts: Vec<crate::source::MergePart> = picks
                    .iter()
                    .filter(|(_, on)| *on)
                    .filter_map(|(name, _)| self.saved.iter().find(|x| &x.name == name))
                    .map(|src| crate::source::MergePart {
                        label: src.name.clone(),
                        spec: src.spec.clone(),
                        format: src.format,
                        tail_lines: src.tail_lines,
                    })
                    .collect();
                let spec = SourceSpec::Merge { parts };
                let saved = SavedSource {
                    name: spec.label(),
                    spec: spec.clone(),
                    format: Format::Json,
                    tail_lines: 0,
                    ..Default::default()
                };
                // The home tab stays the dashboard, so a merge started
                // there gets a tab of its own, like one started from a
                // tab that already follows something.
                if opens_in_new_tab(self.is_home, self.state.spec.is_some()) {
                    cx.open_new_tab(
                        "logs",
                        Some(OpenRequest::Text {
                            mime: SPEC_MIME.into(),
                            body: serde_json::to_string(&saved).unwrap_or_default(),
                        }),
                    );
                } else {
                    self.open_spec(&s, spec, Format::Json, 0, None);
                }
            } else if !cancel {
                self.merge_pick = Some(picks);
            }
        }
        // New chip.
        if let Some(mut c) = self.new_chip.take() {
            let mut done = false;
            let mut cancel = false;
            let kinds = [
                "logs-chip-contains",
                "logs-chip-regex",
                "logs-chip-level",
                "logs-chip-field",
                "logs-chip-after",
                "logs-chip-before",
            ];
            let m = egui::Modal::new(egui::Id::new("logs-chip")).show(ui.ctx(), |ui| {
                ui.set_width(440.0);
                ui.heading(s.t("logs-add-chip"));
                ui.add_space(6.0);
                form::field_grid(ui, "logs-chip-grid", |ui| {
                    form::label(ui, &s.t("logs-chip-kind"));
                    form::mark_combo(
                        ui,
                        egui::ComboBox::from_id_salt("logs-chip-kind"),
                        chip_kind_mark(c.kind),
                        s.t(kinds[c.kind]),
                        |ui| {
                            for (i, k) in kinds.iter().enumerate() {
                                form::mark_selectable_value(
                                    ui,
                                    &mut c.kind,
                                    i,
                                    chip_kind_mark(i),
                                    s.t(k),
                                );
                            }
                        },
                    );
                    ui.end_row();
                    match c.kind {
                        2 => {
                            form::label(ui, &s.t("logs-chip-level"));
                            let aliases = self.shared.lock().aliases.clone();
                            egui::ComboBox::from_id_salt("logs-chip-level")
                                .selected_text(aliases.name(c.level))
                                .show_ui(ui, |ui| {
                                    for l in Level::ALL {
                                        hs_ui::form::selectable_value(
                                            ui,
                                            &mut c.level,
                                            l,
                                            aliases.name(l),
                                        );
                                    }
                                });
                            ui.end_row();
                        }
                        3 => {
                            form::label(ui, &s.t("logs-chip-field-name"));
                            form::text_field(ui, &mut c.field, "service");
                            ui.end_row();
                            form::label(ui, &s.t("logs-chip-value"));
                            let r = form::text_field(ui, &mut c.text, "OrderSvc");
                            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                                done = true;
                            }
                            ui.end_row();
                        }
                        4 | 5 => {
                            form::label(ui, &s.t("logs-chip-time"));
                            let r = form::text_field(ui, &mut c.text, "2026-10-22T14:32:00Z");
                            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                                done = true;
                            }
                            ui.end_row();
                        }
                        _ => {
                            form::label(ui, &s.t("logs-chip-text"));
                            let r = form::text_field(ui, &mut c.text, "timeout");
                            r.request_focus();
                            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                                done = true;
                            }
                            ui.end_row();
                        }
                    }
                    form::label(ui, "");
                    ui.checkbox(&mut c.negate, s.t("logs-chip-exclude"));
                    ui.end_row();
                });
                ui.add_space(10.0);
                hs_ui::dialog::button_row(ui, |ui| {
                    if form::primary_button(
                        ui,
                        theme,
                        &format!("{} {}", ph::PLUS, s.t("logs-add-chip")),
                    )
                    .clicked()
                    {
                        done = true;
                    }
                    if ui.button(format!("{} {}", ph::X, s.t("cancel"))).clicked() {
                        cancel = true;
                    }
                });
            });
            if m.should_close() {
                cancel = true;
            }
            if done {
                let kind = match c.kind {
                    0 => Some(ChipKind::Contains(c.text.trim().to_string())),
                    1 => Regex::new(c.text.trim())
                        .ok()
                        .map(|_| ChipKind::Regex(c.text.trim().to_string())),
                    2 => Some(ChipKind::LevelAtLeast(c.level)),
                    3 => Some(ChipKind::Field(
                        c.field.trim().to_string(),
                        c.text.trim().to_string(),
                    )),
                    4 => crate::parse::parse_timestamp(&c.text).map(ChipKind::After),
                    _ => crate::parse::parse_timestamp(&c.text).map(ChipKind::Before),
                };
                match kind {
                    Some(k) if !matches!(&k, ChipKind::Contains(t) if t.is_empty()) => {
                        self.state.chips.push(Chip {
                            kind: k,
                            negate: c.negate,
                        });
                        self.chips_changed();
                    }
                    _ => cx.toast(ToastLevel::Warning, s.t("logs-chip-invalid")),
                }
            } else if !cancel {
                self.new_chip = Some(c);
            }
        }
        // Jump to time.
        if let Some(mut text) = self.jump.take() {
            let mut done = false;
            let mut cancel = false;
            let m = egui::Modal::new(egui::Id::new("logs-jump")).show(ui.ctx(), |ui| {
                ui.set_width(380.0);
                ui.heading(s.t("logs-jump"));
                form::hint(ui, theme, &s.t("logs-jump-hint"));
                let r = form::text_field(ui, &mut text, "14:32:01");
                r.request_focus();
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    done = true;
                }
                ui.add_space(8.0);
                hs_ui::dialog::button_row(ui, |ui| {
                    if form::primary_button(
                        ui,
                        theme,
                        &format!("{} {}", ph::ARROW_RIGHT, s.t("logs-jump-go")),
                    )
                    .clicked()
                    {
                        done = true;
                    }
                    if ui.button(format!("{} {}", ph::X, s.t("cancel"))).clicked() {
                        cancel = true;
                    }
                });
            });
            if m.should_close() {
                cancel = true;
            }
            if done {
                if let Some(pos) = self.position_for_time(&text) {
                    self.scroll_to = Some(pos);
                    self.selected = self.filtered.get(pos).copied();
                    self.state.follow = false;
                } else {
                    cx.toast(ToastLevel::Warning, s.t("logs-jump-none"));
                }
            } else if !cancel {
                self.jump = Some(text);
            }
        }
        // Save preset.
        if let Some(mut name) = self.preset_name.take() {
            let mut done = false;
            let mut cancel = false;
            let m = egui::Modal::new(egui::Id::new("logs-preset")).show(ui.ctx(), |ui| {
                ui.set_width(360.0);
                ui.heading(s.t("logs-save-preset"));
                let r = form::text_field(ui, &mut name, &s.t("logs-preset-name-hint"));
                r.request_focus();
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    done = true;
                }
                ui.add_space(8.0);
                hs_ui::dialog::button_row(ui, |ui| {
                    if form::primary_button(
                        ui,
                        theme,
                        &format!("{} {}", ph::FLOPPY_DISK, s.t("save")),
                    )
                    .clicked()
                    {
                        done = true;
                    }
                    if ui.button(format!("{} {}", ph::X, s.t("cancel"))).clicked() {
                        cancel = true;
                    }
                });
            });
            if m.should_close() {
                cancel = true;
            }
            if done && !name.trim().is_empty() {
                self.presets.retain(|p| p.name != name.trim());
                self.presets.push(Preset {
                    name: name.trim().to_string(),
                    chips: self.state.chips.clone(),
                });
                lists_changed();
                self.lists_at = lists_version();
                if let Err(e) = save_presets(&self.logs_dir, &self.presets) {
                    cx.toast(ToastLevel::Error, e);
                }
            } else if !done && !cancel {
                self.preset_name = Some(name);
            }
        }
    }

    fn protected_connection(&self, s: &Services, conn_id: &str) -> bool {
        let conns = s.connections.read();
        let envs = s.environments.read();
        // Its own environment, else the active one (BUG-0109).
        let own = conns.by_id(conn_id).and_then(|c| c.environment.as_deref());
        envs.effective(own).is_some_and(|e| e.protected)
    }

    /// The first shown record at or after a time: `HH:MM[:SS]` today (in
    /// the view's time zone), or a full timestamp. Binary search over the
    /// parsed timestamps, which are in order for any real log.
    fn position_for_time(&self, text: &str) -> Option<usize> {
        let target = self.time_typed(text)?;
        let sh = self.shared.lock();
        let timed: Vec<(usize, chrono::DateTime<chrono::Utc>)> = self
            .filtered
            .iter()
            .enumerate()
            .filter_map(|(pos, &i)| sh.records[i].ts.map(|t| (pos, t)))
            .collect();
        if timed.is_empty() {
            return None;
        }
        let at = timed.partition_point(|(_, t)| *t < target);
        timed.get(at).or(timed.last()).map(|(pos, _)| *pos)
    }

    /// A time as typed, on the clock the list shows.
    fn time_typed(&self, text: &str) -> Option<chrono::DateTime<chrono::Utc>> {
        time_typed(text, self.state.local_time)
    }
}

/// A time as typed: `HH:MM[:SS]` today, a date and time as the list writes
/// them, both on the clock shown (`local`, else UTC), or a timestamp that
/// names its own zone.
fn time_typed(text: &str, local: bool) -> Option<chrono::DateTime<chrono::Utc>> {
    use chrono::{Local, NaiveDateTime, NaiveTime, TimeZone, Utc};
    let text = text.trim();
    let full = [
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%d %H:%M",
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%dT%H:%M",
    ]
    .iter()
    .find_map(|f| NaiveDateTime::parse_from_str(text, f).ok());
    let naive = full.or_else(|| {
        let t = NaiveTime::parse_from_str(text, "%H:%M:%S")
            .or_else(|_| NaiveTime::parse_from_str(text, "%H:%M"))
            .ok()?;
        let today = if local {
            Local::now().date_naive()
        } else {
            Utc::now().date_naive()
        };
        Some(today.and_time(t))
    });
    match naive {
        Some(n) if local => Some(
            Local
                .from_local_datetime(&n)
                .earliest()?
                .with_timezone(&Utc),
        ),
        Some(n) => Some(Utc.from_utc_datetime(&n)),
        None => crate::parse::parse_timestamp(text),
    }
}

/// Whether a source opened from this tab gets a tab of its own. Only an
/// empty source tab reads it in place: the home tab stays the dashboard
/// (a source set on it is never drawn), and a tab that already follows
/// something keeps it (BUG-0101).
fn opens_in_new_tab(is_home: bool, has_source: bool) -> bool {
    is_home || has_source
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_typed_time_is_on_the_clock_the_list_shows() {
        let utc = |t: &str| crate::parse::parse_timestamp(t);
        for t in [
            "2026-12-30 09:05",
            "2026-12-30 09:05:00",
            "2026-12-30T09:05",
        ] {
            assert_eq!(time_typed(t, false), utc("2026-12-30T09:05:00Z"), "{t}");
            let shown = time_typed(t, true).unwrap().with_timezone(&chrono::Local);
            assert_eq!(
                shown.format("%Y-%m-%d %H:%M").to_string(),
                "2026-12-30 09:05"
            );
        }
        for local in [true, false] {
            let zoned = time_typed("2026-12-30T09:05:00+02:00", local);
            assert_eq!(zoned, utc("2026-12-30T07:05:00Z"));
            assert!(time_typed("09:05", local).is_some());
            assert!(time_typed("yesterday", local).is_none());
        }
    }

    /// BUG-0213: the rows follow what the window cut, rather than being
    /// made again from every record.
    #[test]
    fn the_filter_and_the_open_rows_follow_a_cut() {
        let mut filtered = vec![1, 4, 5, 9];
        let mut expanded = std::collections::HashSet::from([0, 2]);
        assert_eq!(cut_front(&mut filtered, &mut expanded, 5), 2);
        assert_eq!(filtered, [0, 4]);
        assert_eq!(expanded, std::collections::HashSet::from([0]));
        assert_eq!(cut_front(&mut filtered, &mut expanded, 0), 0);
        assert_eq!(filtered, [0, 4]);
    }

    /// BUG-0162: Save Filtered writes no file in the frame that takes the
    /// dialog's answer; the write is on the blocking pool.
    #[test]
    fn save_filtered_writes_no_file_in_the_frame() {
        let src = include_str!("ui.rs");
        for (from, to) in [
            ("fn take_file_answer(", "fn open_picked("),
            ("fn save_filtered_to(", "/// Text on its way out of the tab"),
        ] {
            let start = src.find(from).expect(from);
            let end = start + src[start..].find(to).expect(to);
            let body = &src[start..end];
            for call in ["std::fs::write", "fs::write(", "File::create"] {
                assert!(!body.contains(call), "{from} calls {call} in the frame");
            }
        }
    }

    /// BUG-0162: the file written on the pool holds the filtered lines,
    /// masked when the tab's Mask is on.
    #[test]
    fn save_filtered_writes_the_lines_masked_or_not() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("filtered.log");
        let lines = vec![
            "INFO started".to_string(),
            "WARN password=hunter2 rejected".to_string(),
        ];
        write_lines(&path, &lines, None).expect("written");
        assert_eq!(
            std::fs::read_to_string(&path).expect("read"),
            "INFO started\nWARN password=hunter2 rejected\n"
        );
        let mask = crate::redact::Redactor::compile(&crate::redact::RuleSet::default());
        write_lines(&path, &lines, Some(&mask)).expect("written");
        let masked = std::fs::read_to_string(&path).expect("read");
        assert!(!masked.contains("hunter2"), "{masked}");
        assert!(masked.contains("password="), "{masked}");
    }

    /// Add Source, Open File and Merge started on the dashboard open a
    /// tab: the home tab never takes the source itself, where nothing
    /// would draw it (BUG-0101).
    #[test]
    fn a_source_opened_from_the_dashboard_gets_a_tab_of_its_own() {
        assert!(opens_in_new_tab(true, false));
        assert!(opens_in_new_tab(true, true));
        assert!(opens_in_new_tab(false, true));
        assert!(!opens_in_new_tab(false, false));
        // Every place that opens a source asks the one function; none
        // looks only at whether this tab has a source.
        let src = include_str!("ui.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or_default();
        let lines: Vec<&str> = code.lines().collect();
        for (i, line) in lines.iter().enumerate() {
            if !line.contains("cx.open_new_tab(") {
                continue;
            }
            let guard = lines[..i]
                .iter()
                .rev()
                .take(3)
                .find(|l| l.contains("if ") && l.contains("spec.is_some()"));
            if let Some(guard) = guard {
                assert!(
                    guard.contains("opens_in_new_tab"),
                    "line {}: {guard}",
                    i + 1
                );
            }
        }
    }

    /// Deleting a filter preset removes it from the stored file, and a
    /// reload stays without it (CR-0067).
    #[test]
    fn a_deleted_preset_is_gone_from_the_store_after_a_reload() {
        let tmp = tempfile::tempdir().unwrap();
        let mut presets = vec![
            Preset {
                name: "errors".into(),
                chips: Vec::new(),
            },
            Preset {
                name: "slow".into(),
                chips: Vec::new(),
            },
        ];
        save_presets(tmp.path(), &presets).unwrap();
        presets.remove(0);
        save_presets(tmp.path(), &presets).unwrap();
        let back = load_presets(tmp.path());
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].name, "slow");
        presets.clear();
        save_presets(tmp.path(), &presets).unwrap();
        assert!(load_presets(tmp.path()).is_empty());
    }

    /// Every button carries a glyph before its label, and every text field
    /// is `form::line_edit` (CR-0063, CR-0061).
    #[test]
    fn no_label_only_button_or_bare_field_in_the_logs_ui() {
        let src = include_str!("ui.rs");
        for bad in [
            concat!("ui.button(s.", "t("),
            concat!("small_button(s.", "t("),
            concat!("Button::new(s.", "t("),
            concat!("TextEdit::", "singleline"),
            concat!(".selectable", "_label("),
            concat!(".selectable", "_value("),
        ] {
            assert!(!src.contains(bad), "found {bad}");
        }
    }

    #[test]
    fn a_grafana_source_wears_the_product_mark() {
        let grafana = SourceSpec::Grafana {
            conn_id: "c".into(),
            datasource: "loki".into(),
            datasource_type: "loki".into(),
            query: "{}".into(),
            follow_secs: 5,
        };
        assert_eq!(source_mark(&grafana), Some("bytes://product/grafana.svg"));
        let text = SourceSpec::Text {
            title: "notes".into(),
        };
        assert_eq!(source_mark(&text), None);
        // The row's icon is the logo, not a tinted glyph.
        let icon = source_icon(&grafana, egui::Color32::RED);
        assert_eq!(icon.image, Some("bytes://product/grafana.svg"));
    }

    /// A source that measures no bytes says its lines alone (on screen,
    /// 2026-12-04: an Elasticsearch source read "0 B · 551 lines").
    #[test]
    fn a_source_without_bytes_says_only_its_lines() {
        let elastic = SourceSpec::Elasticsearch {
            conn_id: "c".into(),
            index: "hs-logs".into(),
            query: String::new(),
            time_field: "@timestamp".into(),
            follow_secs: 5,
        };
        assert!(!elastic.counts_bytes());
        assert_eq!(
            size_facet(elastic.counts_bytes(), 0, 551, "lines"),
            "551 lines"
        );
        let file = SourceSpec::LocalFile {
            path: "app.log".into(),
        };
        assert!(file.counts_bytes());
        assert!(size_facet(true, 2048, 10, "lines").ends_with(" · 10 lines"));
        // A merge says its size when one of its parts measures one.
        let part = |spec: SourceSpec| crate::source::MergePart {
            label: String::new(),
            spec,
            format: Format::Auto,
            tail_lines: 100,
        };
        assert!(
            SourceSpec::Merge {
                parts: vec![part(elastic.clone()), part(file)]
            }
            .counts_bytes()
        );
        assert!(
            !SourceSpec::Merge {
                parts: vec![part(elastic)]
            }
            .counts_bytes()
        );
    }

    /// Open in Kibana is drawn disabled with its reason while it cannot
    /// act, and says which data view it opens on when it can (elk.md §7).
    #[test]
    fn open_in_kibana_says_why_it_cannot_act() {
        use crate::elastic::KibanaLink;
        use hs_core::elastic::kibana::{Dashboards, Saved};
        let key = |link: &KibanaLink| {
            let (can, key, args) = kibana_button(link, "hs-logs");
            (
                can,
                key,
                args.into_iter().map(|(_, v)| v).collect::<Vec<_>>(),
            )
        };
        assert_eq!(
            key(&KibanaLink::NoUrl),
            (false, "logs-kibana-no-url", vec![])
        );
        assert_eq!(
            key(&KibanaLink::Unusable("KIBANA is not defined".into())),
            (
                false,
                "logs-kibana-unusable",
                vec!["KIBANA is not defined".into()]
            )
        );
        assert_eq!(
            key(&KibanaLink::Reading),
            (false, "logs-kibana-reading", vec![])
        );
        let ready = |saved: Result<Saved, String>, view: Option<&str>| KibanaLink::Ready {
            base: "http://127.0.0.1:5601".into(),
            saved,
            view: view.map(str::to_string),
        };
        let osd = Saved {
            product: Dashboards::OpenSearch,
            ..Default::default()
        };
        assert_eq!(
            key(&ready(Ok(osd), None)),
            (false, "logs-kibana-osd", vec![])
        );
        assert_eq!(
            key(&ready(Ok(Saved::default()), Some("HyperStack logs"))),
            (true, "logs-kibana-tip", vec!["HyperStack logs".into()])
        );
        assert_eq!(
            key(&ready(Ok(Saved::default()), None)),
            (true, "logs-kibana-tip-default", vec!["hs-logs".into()])
        );
        // A Kibana that refused still opens Discover, on its default view.
        assert_eq!(
            key(&ready(
                Err("Kibana refused this connection's credential (401)".into()),
                None
            )),
            (
                true,
                "logs-kibana-tip-unread",
                vec!["Kibana refused this connection's credential (401)".into()]
            )
        );
    }

    /// An Elasticsearch source wears Elasticsearch's mark on its row, its
    /// tab and its header band, whichever product answers (FEAT-0168).
    #[test]
    fn an_elasticsearch_source_wears_the_product_mark() {
        let elastic = SourceSpec::Elasticsearch {
            conn_id: "c".into(),
            index: "hs-logs".into(),
            query: "level:ERROR".into(),
            time_field: "@timestamp".into(),
            follow_secs: 5,
        };
        let mark = Some("bytes://product/elasticsearch.svg");
        assert_eq!(source_mark(&elastic), mark);
        assert_eq!(source_icon(&elastic, egui::Color32::RED).image, mark);
        // A pattern that names another server is still this source's glyph.
        let nginx = SourceSpec::Elasticsearch {
            conn_id: "c".into(),
            index: "nginx-*".into(),
            query: String::new(),
            time_field: "@timestamp".into(),
            follow_secs: 5,
        };
        assert_eq!(saved_icon_for(&nginx), nginx.icon());
    }

    /// Open is off until the form has what the source needs, and the form
    /// names the first thing still missing rather than leaving a dead
    /// button (BUG-0115): the grey `logs-*` in Index Pattern is an example,
    /// not a value.
    #[test]
    fn the_form_names_what_open_still_needs() {
        let mut a = AddSource {
            kind: 9,
            ..Default::default()
        };
        assert_eq!(a.missing(false), Some("logs-need-connection-none"));
        assert_eq!(a.missing(true), Some("logs-need-connection"));
        a.conn_id = "es1".into();
        assert_eq!(a.missing(true), Some("logs-need-index"));
        a.index = "logs-*".into();
        assert_eq!(a.missing(true), None);

        let mut g = AddSource {
            kind: 7,
            conn_id: "g1".into(),
            ..Default::default()
        };
        assert_eq!(g.missing(true), Some("logs-need-datasource"));
        g.datasource = "loki".into();
        assert_eq!(g.missing(true), Some("logs-need-query"));
        g.query = "{job=\"app\"}".into();
        assert_eq!(g.missing(true), None);

        // A local file needs no connection, saved or not.
        let mut f = AddSource::default();
        assert_eq!(f.missing(false), Some("logs-need-path"));
        f.path = "app.log".into();
        assert_eq!(f.missing(false), None);
    }

    /// A connection picked for one kind of source is not kept for a kind
    /// that takes another kind of connection: Open would be on with a
    /// connection the form does not show (BUG-0115).
    #[test]
    fn a_connection_of_another_kind_is_dropped_with_the_source_kind() {
        let mut a = AddSource {
            kind: 9,
            conn_id: "grafana-1".into(),
            ..Default::default()
        };
        a.kind_changed(7);
        assert!(
            a.conn_id.is_empty(),
            "a Grafana connection is not Elasticsearch's"
        );
        // Both SSH kinds take the same connections: it stays.
        let mut s = AddSource {
            kind: 3,
            conn_id: "web-01".into(),
            ..Default::default()
        };
        s.kind_changed(1);
        assert_eq!(s.conn_id, "web-01");
    }

    /// A dashboard card opens the saved source itself, not its address as
    /// a file path (BUG-0117).
    #[test]
    fn a_dashboard_card_opens_the_saved_source_not_a_file() {
        let saved = vec![SavedSource {
            name: "Bench nginx".into(),
            spec: SourceSpec::Elasticsearch {
                conn_id: "es1".into(),
                index: "hs-logs".into(),
                query: String::new(),
                time_field: "@timestamp".into(),
                follow_secs: 0,
            },
            ..Default::default()
        }];
        let uri = saved[0].spec.uri();
        let Some(OpenRequest::Text { mime, body }) = saved_request(&saved, &uri) else {
            panic!("a saved source opens as itself");
        };
        assert_eq!(mime, SPEC_MIME);
        let back: SavedSource = serde_json::from_str(&body).expect("the saved source");
        assert_eq!(back.spec.uri(), uri);
        assert!(saved_request(&saved, "logs://file/gone.log").is_none());
    }

    /// Edit Source opens the form on what was saved, and saving it again
    /// writes the same source back.
    #[test]
    fn an_elasticsearch_source_opens_in_the_form_as_it_was_saved() {
        let src = SavedSource {
            name: "Payment errors".into(),
            spec: SourceSpec::Elasticsearch {
                conn_id: "es1".into(),
                index: "hs-logs".into(),
                query: "level:ERROR".into(),
                time_field: "event.created".into(),
                follow_secs: 0,
            },
            tail_lines: 10_000,
            ..Default::default()
        };
        let a = AddSource::editing(&src).expect("the form takes it");
        assert_eq!(a.kind, 9);
        assert_eq!(
            (a.conn_id.as_str(), a.index.as_str(), a.query.as_str()),
            ("es1", "hs-logs", "level:ERROR")
        );
        assert_eq!(a.time_field, "event.created");
        assert!(!a.follow, "saved with Follow off");
        assert_eq!(a.tail_lines, 10_000, "above the Grafana source's 5,000");
        assert_eq!(a.editing.as_deref(), Some("Payment errors"));
        // A new form starts on the usual time field.
        assert_eq!(AddSource::default().time_field, "@timestamp");
    }

    #[test]
    fn saved_source_colours_rotate_and_neighbours_differ() {
        // Eight distinct colours, then round again.
        let palette = hs_ui::palette8::COLOURS;
        for (i, a) in palette.iter().enumerate() {
            for b in &palette[i + 1..] {
                assert_ne!(a, b);
            }
        }
        for i in 0..32 {
            assert_eq!(source_colour(i), source_colour(i + palette.len()));
            assert_ne!(source_colour(i), source_colour(i + 1), "{i} and {}", i + 1);
        }
    }

    /// The record column follows the widest line number rather than a
    /// fixed width (CR-0033): two digits at least, one glyph per digit.
    #[test]
    fn the_record_column_sizes_to_its_content() {
        let glyph = 7.0;
        assert_eq!(line_column_width(0, glyph), 2.0 * glyph + 14.0);
        assert_eq!(line_column_width(99, glyph), 2.0 * glyph + 14.0);
        assert_eq!(line_column_width(100, glyph), 3.0 * glyph + 14.0);
        assert_eq!(line_column_width(1_234_567, glyph), 7.0 * glyph + 14.0);
        assert!(line_column_width(1_234_567, glyph) > line_column_width(999, glyph));
    }

    /// The tally the thread-dump summary bar shows. BLOCKED leads
    /// however few there are: three blocked threads out of four hundred
    /// is the reason the dump was taken (owner's request, 2026-10-24).
    #[test]
    fn the_thread_tally_puts_blocked_first_then_the_commonest() {
        let mut records = Vec::new();
        let mut thread = |state: &str| {
            let mut r = crate::parse::Record::default();
            r.fields.push(("kind".into(), "thread".into()));
            r.fields.push(("state".into(), state.into()));
            records.push(r);
        };
        for _ in 0..5 {
            thread("RUNNABLE");
        }
        for _ in 0..9 {
            thread("WAITING");
        }
        thread("BLOCKED");
        // A record that is not a thread must not be counted as one.
        let mut other = crate::parse::Record::default();
        other.fields.push(("kind".into(), "snapshot".into()));
        records.push(other);

        let summary = ThreadSummary::of(&records);
        assert_eq!(summary.total, 15, "only threads are counted");
        assert_eq!(
            summary.states,
            vec![
                ("BLOCKED".to_string(), 1),
                ("WAITING".to_string(), 9),
                ("RUNNABLE".to_string(), 5),
            ]
        );
        assert!(summary.deadlocks.is_empty());
    }

    /// A dump cut off mid-record leaves a thread with no state line; it
    /// is still a thread, and must not vanish from the count.
    #[test]
    fn a_thread_with_no_state_line_is_still_counted() {
        let mut r = crate::parse::Record::default();
        r.fields.push(("kind".into(), "thread".into()));
        let summary = ThreadSummary::of(&[r]);
        assert_eq!(summary.total, 1);
        assert_eq!(summary.states, vec![("UNKNOWN".to_string(), 1)]);
    }

    #[test]
    fn path_line_tokens_are_found() {
        let c = PATH_LINE
            .captures("    at com.shop.OrderSvc.charge(OrderSvc.java:212)")
            .unwrap();
        assert_eq!(c.get(1).unwrap().as_str(), "OrderSvc.java");
        assert_eq!(c.get(2).unwrap().as_str(), "212");
        let c = PATH_LINE
            .captures("error in src/main.rs:42: thing")
            .unwrap();
        assert_eq!(c.get(1).unwrap().as_str(), "src/main.rs");
        let c = PATH_LINE
            .captures(r#"  File "C:\app\run.py", line 7, in <module>"#)
            .unwrap();
        assert_eq!(c.get(1).unwrap().as_str(), r"C:\app\run.py");
        assert_eq!(c.get(2).unwrap().as_str(), "7");
        assert!(PATH_LINE.captures("no path here 12:30").is_none());
    }

    /// A log line's path is relative far more often than not, and handing
    /// it to the editor unresolved made the editor resolve it against the
    /// process's working directory - which matched nothing unless the app
    /// happened to be started in the right folder, so Open in Editor left
    /// a blank Untitled tab (BUG-0037).
    #[test]
    fn a_records_path_resolves_beside_the_log_or_under_a_project() {
        let tmp = tempfile::tempdir().unwrap();
        let logs = tmp.path().join("logs");
        let proj = tmp.path().join("proj");
        std::fs::create_dir_all(logs.join("sub")).unwrap();
        std::fs::create_dir_all(proj.join("crates/core/src")).unwrap();
        std::fs::write(logs.join("sub/beside.rs"), "// beside the log\n").unwrap();
        std::fs::write(proj.join("crates/core/src/lib.rs"), "// in the project\n").unwrap();
        let log_file = logs.join("app.log");
        std::fs::write(&log_file, "line\n").unwrap();
        let spec = SourceSpec::LocalFile {
            path: log_file.to_string_lossy().to_string(),
        };
        let roots = vec![proj.clone()];

        // Beside the log file.
        let got = resolve_record_path("sub/beside.rs", Some(&spec), &roots).unwrap();
        assert_eq!(
            std::fs::canonicalize(got).unwrap(),
            std::fs::canonicalize(logs.join("sub/beside.rs")).unwrap()
        );

        // Under a saved project root, which is where a build's own
        // relative paths belong.
        let got = resolve_record_path("crates/core/src/lib.rs", Some(&spec), &roots).unwrap();
        assert_eq!(
            std::fs::canonicalize(got).unwrap(),
            std::fs::canonicalize(proj.join("crates/core/src/lib.rs")).unwrap()
        );

        // An absolute path that exists is taken as written.
        let abs = proj
            .join("crates/core/src/lib.rs")
            .to_string_lossy()
            .to_string();
        assert_eq!(
            resolve_record_path(&abs, Some(&spec), &roots).as_deref(),
            Some(abs.as_str())
        );

        // Nothing that exists: the caller must say so rather than open an
        // editor on a path that is not there.
        assert!(resolve_record_path("nope/missing.rs", Some(&spec), &roots).is_none());
        assert!(resolve_record_path("crates/core/src/lib.rs", Some(&spec), &[]).is_none());
    }

    #[test]
    fn sizes_read_well() {
        assert_eq!(human_bytes(900), "900 B");
        assert_eq!(human_bytes(2048), "2.0 KB");
        assert_eq!(human_bytes(1_900_000_000), "1.8 GB");
    }
}
