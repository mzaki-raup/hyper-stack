//! The tab's connection, owned by one task on the tokio runtime. The UI sends
//! [`Cmd`]s through a bounded channel and reads [`Shared`] at frame start;
//! nothing here ever runs on the UI thread (ADR-013). Rows land in the
//! shared result as each batch arrives, so a long query fills the grid
//! progressively and can be cancelled through the session's canceller.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use hs_core::runtime::UiWaker;
use parking_lot::Mutex;
use tokio::sync::mpsc;

use crate::driver::{
    self, Canceller, Catalog, Column, ConnectConfig, DbError, DbSession, ExecSummary, Flow,
    ResultSink, Row, SchemaObject, Scope, ServerInfo,
};
use crate::history::{History, NewEntry};
use crate::sql::Class;

#[derive(Debug, Clone, Default, PartialEq)]
pub enum Load<T> {
    #[default]
    Idle,
    Loading,
    Ready(T),
    Failed(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Status {
    Connecting,
    Ready(ServerInfo),
    Failed(String),
    Closed,
}

/// One statement's result tab.
#[derive(Debug, Clone, Default)]
pub struct ResultSet {
    pub sql: String,
    pub class: Option<Class>,
    /// Where the statement sits in the editor text (bytes), for error marks.
    pub offset: usize,
    pub columns: Vec<Column>,
    pub rows: Vec<Row>,
    pub summary: Option<ExecSummary>,
    pub error: Option<DbError>,
    pub running: bool,
    /// Not run because an earlier statement failed.
    pub skipped: bool,
    pub limit: Option<usize>,
}

#[derive(Debug, Clone)]
pub struct RunStmt {
    pub sql: String,
    pub class: Class,
    pub offset: usize,
}

/// Where the end of a run is told: the shell says so when the user is in
/// another window (FEAT-0231).
pub struct Ended {
    pub jobs: hs_core::jobs::Jobs,
    pub tab: u64,
    pub title: String,
}

impl Ended {
    fn say(self, took: Duration, ok: bool) {
        self.jobs.report(hs_core::jobs::Finished {
            kind: hs_core::jobs::FinishedKind::Work { took, ok },
            tool: "db".into(),
            title: self.title,
            tab: Some(self.tab),
        });
    }
}

pub enum Cmd {
    /// Run statements in order, stopping at the first error. `begin_first`
    /// opens a transaction when none is open (manual-commit mode).
    Run {
        stmts: Vec<RunStmt>,
        limit: Option<usize>,
        timeout: Option<Duration>,
        begin_first: bool,
        audit: hs_core::audit::Scope,
        ended: Ended,
    },
    /// A transaction-control statement (COMMIT, ROLLBACK) reported as a
    /// message, not a result tab.
    Control(String, hs_core::audit::Scope),
    Introspect {
        node: String,
        scope: Scope,
    },
    Catalog,
    /// Read a schema's structure for the ER diagram and the DDL generator
    /// (docs/10-depth-programme.md phase H).
    Snapshot {
        schema: String,
        cap: usize,
    },
    /// Read this schema and the same schema on a second connection, for the
    /// schema compare. This session is the source.
    CompareSchemas {
        schema: String,
        other: ConnectConfig,
        other_label: String,
        other_schema: String,
        cap: usize,
    },
    /// Sample one table on both connections, ordered by its primary key.
    CompareData {
        schema: String,
        table: String,
        other: ConnectConfig,
        other_label: String,
        other_schema: String,
        limit: usize,
    },
}

/// A schema read for the ER diagram or the DDL generator.
#[derive(Debug, Clone)]
pub struct SnapshotOut {
    pub snap: crate::schema::Snapshot,
    /// Tables the cap left out, so the UI can say the picture is partial.
    pub skipped: usize,
}

/// Both sides of a schema compare. This tab is always the source.
#[derive(Debug, Clone)]
pub struct CompareOut {
    pub source: crate::schema::Snapshot,
    pub target: crate::schema::Snapshot,
    pub target_label: String,
}

/// Both samples of a data compare, each already keyed and ordered.
#[derive(Debug, Clone)]
pub struct DataOut {
    pub table: crate::schema::TableSchema,
    pub columns: Vec<String>,
    pub source: Vec<(String, Vec<String>)>,
    pub target: Vec<(String, Vec<String>)>,
    pub target_label: String,
    /// Either side filled the sample, so rows beyond the bound were not read.
    pub truncated: bool,
}

#[derive(Default)]
pub struct Shared {
    pub status: Option<Status>,
    pub canceller: Option<Canceller>,
    pub results: Vec<ResultSet>,
    /// Bumped whenever `results` is replaced by a new run.
    pub run_id: u64,
    pub running: bool,
    pub in_tx: bool,
    pub nodes: HashMap<String, Load<Vec<SchemaObject>>>,
    /// Which state of `nodes` this is: a new number, never used before in
    /// this run of the app, after every change to it
    /// ([`Shared::nodes_changed`]). The schema tree is built once per
    /// number, not once per frame (BUG-0088).
    pub nodes_rev: u64,
    /// Shared, not copied: completion takes it on every keystroke and the
    /// designer on every frame.
    pub catalog: Option<Arc<Catalog>>,
    /// Phase-H reads, each drained by the dialog that asked for it.
    pub snapshot: Load<SnapshotOut>,
    pub compare: Load<CompareOut>,
    pub data_compare: Load<DataOut>,
    /// Transaction-control outcomes and other messages, drained as toasts.
    pub messages: Vec<(bool, String)>,
    /// History changed; the UI reloads its list.
    pub history_changed: bool,
}

impl Shared {
    /// Say that `nodes` changed. The number is taken from one counter for
    /// the whole app, so a `Shared` made new on a reconnect can never show
    /// a number an earlier one had.
    pub fn nodes_changed(&mut self) {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        self.nodes_rev = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
}

/// What the runner needs to record history.
#[derive(Clone)]
pub struct HistoryCtx {
    pub history: Arc<History>,
    pub workspace_id: String,
    pub connection_id: String,
    pub environment_id: Option<String>,
    /// Values redacted from stored statements (the password).
    pub secrets: Vec<String>,
}

struct TabSink<'a> {
    shared: &'a Mutex<Shared>,
    index: usize,
    limit: Option<usize>,
    waker: &'a Arc<dyn UiWaker>,
}

impl ResultSink for TabSink<'_> {
    fn columns(&mut self, cols: Vec<Column>) {
        if let Some(r) = self.shared.lock().results.get_mut(self.index) {
            r.columns = cols;
        }
        self.waker.request_repaint();
    }
    fn rows(&mut self, batch: Vec<Row>) -> Flow {
        let mut sh = self.shared.lock();
        let Some(r) = sh.results.get_mut(self.index) else {
            return Flow::Stop;
        };
        r.rows.extend(batch);
        let flow = match self.limit {
            Some(l) if r.rows.len() >= l => {
                r.rows.truncate(l);
                Flow::Stop
            }
            _ => Flow::Continue,
        };
        drop(sh);
        self.waker.request_repaint();
        flow
    }
}

/// Run one statement with an optional timeout; on timeout the server is
/// asked to cancel and the statement's own error (cancelled) is replaced.
async fn exec(
    session: &mut Box<dyn DbSession>,
    sql: &str,
    sink: &mut dyn ResultSink,
    timeout: Option<Duration>,
) -> Result<ExecSummary, DbError> {
    let cancel = session.canceller();
    let fut = session.execute(sql, sink);
    tokio::pin!(fut);
    match timeout {
        None => fut.await,
        Some(t) => {
            tokio::select! {
                r = &mut fut => r,
                _ = tokio::time::sleep(t) => {
                    cancel();
                    let _ = fut.await;
                    Err(DbError::msg(format!("timed out after {} s and was cancelled", t.as_secs())))
                }
            }
        }
    }
}

/// Put a statement that is not a read in the audit log. Of the session
/// statements only COMMIT and ROLLBACK are, which decide what the writes
/// before them came to.
fn record<T>(
    audit: &hs_core::audit::Scope,
    sql: &str,
    class: Class,
    engine: driver::Engine,
    result: &Result<T, DbError>,
) {
    let word = sql.split_whitespace().next().unwrap_or_default();
    let ends = ["commit", "rollback"]
        .iter()
        .any(|w| word.trim_end_matches(';').eq_ignore_ascii_case(w));
    if class == Class::Read || (class == Class::Session && !ends) {
        return;
    }
    let target = crate::sql::classify(sql, engine).target;
    audit.statement(
        sql,
        engine.quotes_names(),
        &target.unwrap_or_default(),
        result,
    );
}

/// Connect and serve commands until the channel closes (tab closed or
/// reconnecting). Returns the command sender for the UI.
pub fn spawn(
    runtime: &hs_core::runtime::AppRuntime,
    config: impl std::future::Future<Output = Result<ConnectConfig, String>> + Send + 'static,
    shared: Arc<Mutex<Shared>>,
    history: HistoryCtx,
) -> mpsc::Sender<Cmd> {
    let (tx, mut rx) = mpsc::channel::<Cmd>(16);
    let waker = runtime.waker();
    shared.lock().status = Some(Status::Connecting);
    runtime.spawn(async move {
        let fail = |e: String| {
            let mut sh = shared.lock();
            sh.status = Some(Status::Failed(e));
            sh.running = false;
            drop(sh);
            waker.request_repaint();
        };
        let cfg = match config.await {
            Ok(c) => c,
            Err(e) => return fail(e),
        };
        let engine = cfg.engine;
        let mut session = match driver::connect(&cfg).await {
            Ok(s) => s,
            Err(e) => return fail(e.to_string()),
        };
        {
            let mut sh = shared.lock();
            sh.status = Some(Status::Ready(session.server_info().clone()));
            sh.canceller = Some(session.canceller());
        }
        waker.request_repaint();
        while let Some(cmd) = rx.recv().await {
            match cmd {
                Cmd::Run {
                    stmts,
                    limit,
                    timeout,
                    begin_first,
                    audit,
                    ended,
                } => {
                    let started = std::time::Instant::now();
                    if begin_first && !session.in_transaction() {
                        let mut sink = driver::Collect::default();
                        if let Err(e) = session.execute("BEGIN", &mut sink).await {
                            shared.lock().messages.push((false, format!("BEGIN: {e}")));
                        }
                    }
                    let mut failed = false;
                    for (index, st) in stmts.iter().enumerate() {
                        if failed {
                            if let Some(r) = shared.lock().results.get_mut(index) {
                                r.skipped = true;
                                r.running = false;
                            }
                            continue;
                        }
                        if let Some(r) = shared.lock().results.get_mut(index) {
                            r.running = true;
                        }
                        waker.request_repaint();
                        let mut sink = TabSink {
                            shared: &shared,
                            index,
                            limit,
                            waker: &waker,
                        };
                        let r = exec(&mut session, &st.sql, &mut sink, timeout).await;
                        record(&audit, &st.sql, st.class, engine, &r);
                        let (status, rows, error, ms) = match &r {
                            Ok(s) => (
                                "ok",
                                s.rows_affected.or(Some(s.rows_returned)).map(|n| n as i64),
                                None,
                                s.elapsed.as_millis() as i64,
                            ),
                            Err(e) => ("error", None, Some(e.message.clone()), 0),
                        };
                        {
                            let mut sh = shared.lock();
                            if let Some(res) = sh.results.get_mut(index) {
                                res.running = false;
                                match r {
                                    Ok(s) => res.summary = Some(s),
                                    Err(e) => {
                                        res.error = Some(e);
                                        failed = true;
                                    }
                                }
                            }
                            sh.in_tx = session.in_transaction();
                        }
                        waker.request_repaint();
                        let h = history.clone();
                        let sql = st.sql.clone();
                        let _ = tokio::task::spawn_blocking(move || {
                            h.history.add(
                                &NewEntry {
                                    workspace_id: &h.workspace_id,
                                    connection_id: &h.connection_id,
                                    environment_id: h.environment_id.as_deref(),
                                    sql: &sql,
                                    duration_ms: ms,
                                    row_count: rows,
                                    status,
                                    error: error.as_deref(),
                                },
                                &h.secrets,
                            )
                        })
                        .await;
                    }
                    let mut sh = shared.lock();
                    sh.running = false;
                    sh.history_changed = true;
                    sh.in_tx = session.in_transaction();
                    drop(sh);
                    waker.request_repaint();
                    ended.say(started.elapsed(), !failed);
                }
                Cmd::Control(sql, audit) => {
                    let mut sink = driver::Collect::default();
                    let r = session.execute(&sql, &mut sink).await;
                    record(&audit, &sql, Class::Session, engine, &r);
                    let mut sh = shared.lock();
                    sh.messages.push(match r {
                        Ok(_) => (true, sql.clone()),
                        Err(e) => (false, format!("{sql}: {e}")),
                    });
                    sh.in_tx = session.in_transaction();
                    sh.running = false;
                    drop(sh);
                    waker.request_repaint();
                }
                Cmd::Introspect { node, scope } => {
                    let r = session.introspect(&scope).await;
                    {
                        let mut sh = shared.lock();
                        sh.nodes.insert(
                            node,
                            match r {
                                Ok(v) => Load::Ready(v),
                                Err(e) => Load::Failed(e.to_string()),
                            },
                        );
                        sh.nodes_changed();
                    }
                    waker.request_repaint();
                }
                Cmd::Catalog => {
                    if let Ok(c) = session.catalog().await {
                        shared.lock().catalog = Some(Arc::new(c));
                    }
                }
                Cmd::Snapshot { schema, cap } => {
                    shared.lock().snapshot = Load::Loading;
                    let r = crate::schema::read(session.as_mut(), &schema, cap).await;
                    shared.lock().snapshot = match r {
                        Ok((snap, skipped)) => Load::Ready(SnapshotOut { snap, skipped }),
                        Err(e) => Load::Failed(e.to_string()),
                    };
                    waker.request_repaint();
                }
                Cmd::CompareSchemas {
                    schema,
                    other,
                    other_label,
                    other_schema,
                    cap,
                } => {
                    shared.lock().compare = Load::Loading;
                    let out = compare_schemas(
                        session.as_mut(),
                        &schema,
                        &other,
                        other_label,
                        &other_schema,
                        cap,
                    )
                    .await;
                    shared.lock().compare = match out {
                        Ok(c) => Load::Ready(c),
                        Err(e) => Load::Failed(e),
                    };
                    waker.request_repaint();
                }
                Cmd::CompareData {
                    schema,
                    table,
                    other,
                    other_label,
                    other_schema,
                    limit,
                } => {
                    shared.lock().data_compare = Load::Loading;
                    let out = compare_data(
                        session.as_mut(),
                        &schema,
                        &table,
                        &other,
                        other_label,
                        &other_schema,
                        limit,
                    )
                    .await;
                    shared.lock().data_compare = match out {
                        Ok(d) => Load::Ready(d),
                        Err(e) => Load::Failed(e),
                    };
                    waker.request_repaint();
                }
            }
        }
        shared.lock().status = Some(Status::Closed);
    });
    tx
}

/// Reads both sides of a schema compare. The second connection is opened for
/// the read and dropped straight after, so a compare never leaves a session
/// open on a server the user is not working in.
async fn compare_schemas(
    session: &mut dyn DbSession,
    schema: &str,
    other: &ConnectConfig,
    other_label: String,
    other_schema: &str,
    cap: usize,
) -> Result<CompareOut, String> {
    let (source, _) = crate::schema::read(session, schema, cap)
        .await
        .map_err(|e| e.to_string())?;
    let mut target_session = driver::connect(other).await.map_err(|e| e.to_string())?;
    let (target, _) = crate::schema::read(target_session.as_mut(), other_schema, cap)
        .await
        .map_err(|e| e.to_string())?;
    Ok(CompareOut {
        source,
        target,
        target_label: other_label,
    })
}

/// Reads one table from both sides, each ordered by its own primary key.
async fn compare_data(
    session: &mut dyn DbSession,
    schema: &str,
    table: &str,
    other: &ConnectConfig,
    other_label: String,
    other_schema: &str,
    limit: usize,
) -> Result<DataOut, String> {
    let source_table = session
        .table_schema(schema, table)
        .await
        .map_err(|e| e.to_string())?;
    let source_sql = crate::compare::data_query(&source_table, session.engine(), limit)
        .ok_or_else(|| format!("{table} has no primary key, so its rows cannot be matched up"))?;
    let mut sink = driver::Collect {
        limit: Some(limit),
        ..Default::default()
    };
    session
        .execute(&source_sql, &mut sink)
        .await
        .map_err(|e| e.to_string())?;
    let source = crate::compare::to_sample(&source_table, &sink.rows);

    let mut target_session = driver::connect(other).await.map_err(|e| e.to_string())?;
    // The target's own structure decides its statement: the two servers may
    // quote differently, and a column the target lacks must not be selected.
    let target_table = target_session
        .table_schema(other_schema, table)
        .await
        .map_err(|e| e.to_string())?;
    let target_sql = crate::compare::data_query(&target_table, target_session.engine(), limit)
        .ok_or_else(|| format!("{table} has no primary key on {other_label}"))?;
    let mut target_sink = driver::Collect {
        limit: Some(limit),
        ..Default::default()
    };
    target_session
        .execute(&target_sql, &mut target_sink)
        .await
        .map_err(|e| e.to_string())?;
    let target = crate::compare::to_sample(&target_table, &target_sink.rows);

    Ok(DataOut {
        columns: source_table
            .columns
            .iter()
            .map(|c| c.name.clone())
            .collect(),
        truncated: source.len() >= limit || target.len() >= limit,
        table: source_table,
        source,
        target,
        target_label: other_label,
    })
}

/// Run one statement to a writer on a connection of its own (exports of a
/// whole result as a Job, while the tab's session stays free).
pub async fn export_all(
    cfg: ConnectConfig,
    sql: String,
    sink: &mut dyn ResultSink,
) -> Result<ExecSummary, DbError> {
    let mut s = driver::connect(&cfg).await?;
    s.execute(&sql, sink).await
}
