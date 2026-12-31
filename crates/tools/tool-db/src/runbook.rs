//! SQL steps of a runbook (docs/tools/scratchpad.md §7).
//!
//! A step has a session of its own, opened read-only unless one of its
//! statements writes, and closed when it ends. The guards are the tab's:
//! the same classes, the same profile and environment.

use std::time::Duration;

use hs_core::Services;
use hs_core::connections::ConnectionProfile;
use hs_core::runbook::{Answer, CELL_MAX, ROWS_MAX, Ready, Runner, Step, refusal};
use tokio_util::sync::CancellationToken;

use crate::driver::{self, Collect, DbError, DbSession, ExecSummary};
use crate::profile::{DbFields, ProfileError};
use crate::sql;

pub struct Sql;

impl Runner for Sql {
    fn langs(&self) -> &'static [&'static str] {
        &["sql"]
    }

    fn handles(&self, kind: &str) -> bool {
        kind == "db"
    }

    fn ready(
        &self,
        s: &Services,
        step: &Step,
        on: Option<&ConnectionProfile>,
    ) -> Result<Ready, String> {
        let c = on.ok_or_else(|| s.t("db-no-profile"))?;
        let fields = DbFields::from_table(&c.fields);
        let engine = fields.engine().ok_or_else(|| {
            s.i18n
                .t_args("db-unknown-engine", &[("engine", &fields.engine)])
        })?;
        let envs = s.environments.read().clone();
        let env = c.environment.clone();
        let lookup = move |v: &str| envs.substitute(v, env.as_deref(), &[]);
        let text = lookup(&step.code).map_err(|missing| {
            s.i18n
                .t_args("db-missing-vars", &[("names", &missing.join(", "))])
        })?;
        let stmts: Vec<(String, sql::Classified)> = sql::split(&text, engine)
            .into_iter()
            .map(|st| {
                let class = sql::classify(&st.text, engine);
                (st.text, class)
            })
            .collect();
        if stmts.is_empty() {
            return Err(s.t("runbook-empty"));
        }
        let audit = s.audit_scope("db", &c.id);
        let writes = stmts.iter().any(|(_, k)| !k.class.is_read_only());
        if writes && let Some(why) = refusal(s, on) {
            for (sql, k) in stmts.iter().filter(|(_, k)| !k.class.is_read_only()) {
                let target = k.target.clone().unwrap_or_default();
                audit.statement_refused(sql, engine.quotes_names(), &target, &why);
            }
            return Err(why);
        }
        let cfg = fields
            .resolve(!writes, s.secrets.as_ref(), &lookup)
            .map_err(|e| match e {
                ProfileError::VaultLocked => s.t("db-vault-locked"),
                ProfileError::UnknownEngine(x) => {
                    s.i18n.t_args("db-unknown-engine", &[("engine", &x)])
                }
                ProfileError::MissingVariables(v) => s
                    .i18n
                    .t_args("db-missing-vars", &[("names", &v.join(", "))]),
                ProfileError::Secret(e) => e,
            })?;
        let tunnels = s.tunnels.clone();
        let i18n = s.i18n.clone();
        let ask = writes.then(|| text.trim().to_string());
        Ok(Ready {
            ask,
            stops: true,
            run: Box::new(move |cancel| {
                Box::pin(async move {
                    let mut cfg = cfg;
                    let stopped = i18n.t("runbook-stopped");
                    let open = async {
                        if !fields.tunnel_ssh.is_empty() && !engine.is_file() {
                            let port = tunnels
                                .ensure_local_forward(&fields.tunnel_ssh, &cfg.host, cfg.port)
                                .await
                                .map_err(|e| e.to_string())?
                                .map_err(|e| format!("SSH tunnel: {e}"))?;
                            cfg.host = "127.0.0.1".into();
                            cfg.port = port;
                        }
                        driver::connect(&cfg).await.map_err(|e| e.to_string())
                    };
                    let mut session = tokio::select! {
                        r = open => r?,
                        () = cancel.cancelled() => return Err(stopped),
                    };
                    let (mut answer, mut lines) = (Answer::default(), Vec::new());
                    for (sql, k) in &stmts {
                        let mut sink = Collect {
                            limit: Some(ROWS_MAX),
                            ..Default::default()
                        };
                        let did =
                            execute(session.as_mut(), sql, &mut sink, &cancel, &stopped).await;
                        if !k.class.is_read_only() {
                            let target = k.target.clone().unwrap_or_default();
                            audit.statement(sql, engine.quotes_names(), &target, &did);
                        }
                        let sum = did.map_err(|e| {
                            lines.push(e.to_string());
                            lines.join("\n")
                        })?;
                        lines.push(told(&i18n, &sum));
                        // The last result set is the one shown.
                        if sum.has_result {
                            answer.columns = sink.columns.into_iter().map(|c| c.name).collect();
                            answer.rows = sink
                                .rows
                                .iter()
                                .map(|r| r.iter().map(cell).collect())
                                .collect();
                            answer.cut = sum.limited || sink.rows.len() >= ROWS_MAX;
                        }
                    }
                    answer.summary = lines.pop().unwrap_or_default();
                    answer.text = lines.join("\n");
                    // The session ends with the step, and what it left
                    // open is rolled back: not a success to report.
                    if session.in_transaction() {
                        answer.failed = true;
                        answer.summary = i18n.t("runbook-left-open");
                    }
                    Ok(answer)
                })
            }),
        })
    }
}

/// Run one statement; a cancelled token stops it on the server.
async fn execute(
    session: &mut dyn DbSession,
    sql: &str,
    sink: &mut Collect,
    cancel: &CancellationToken,
    stopped: &str,
) -> Result<ExecSummary, DbError> {
    let stop = session.canceller();
    let run = session.execute(sql, sink);
    tokio::pin!(run);
    tokio::select! {
        r = &mut run => r,
        () = cancel.cancelled() => {
            stop();
            // It may have finished first: then that is what is said.
            match tokio::time::timeout(Duration::from_secs(5), run).await {
                Ok(Ok(done)) => Ok(done),
                _ => Err(DbError::msg(stopped)),
            }
        }
    }
}

fn told(i18n: &hs_core::i18n::I18n, sum: &ExecSummary) -> String {
    let count = |key, n: u64| i18n.t_args(key, &[("n", &n.to_string())]);
    match (sum.has_result, sum.rows_affected, &sum.message) {
        (true, ..) => count("runbook-rows", sum.rows_returned),
        (_, Some(n), _) => count("runbook-changed", n),
        (_, None, Some(m)) => m.clone(),
        _ => i18n.t("runbook-done"),
    }
}

fn cell(v: &driver::Value) -> String {
    match v {
        driver::Value::Null => "NULL".into(),
        v => v.display().chars().take(CELL_MAX + 1).collect(),
    }
}
