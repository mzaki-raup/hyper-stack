//! Runbooks (docs/tools/scratchpad.md §7): a step of a note that can be
//! run, and the registry the tools run them through.
//!
//! A step is a fenced block whose info string says `run` after its
//! language, so any Markdown reader shows it as code:
//!
//! ````text
//! ```sql run on="Shop Postgres"
//! select count(*) from orders
//! ```
//! ````
//!
//! Nothing here runs by itself. [`Registry::ready`] works out what a step
//! would do and refuses what its connection does not take; the caller asks
//! the person what [`Ready::ask`] holds, gets it ready again - the
//! environment may have become protected while the question was open - and
//! only then calls [`Ready::run`].

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use parking_lot::RwLock;
pub use tokio_util::sync::CancellationToken;

use crate::connections::ConnectionProfile;
use crate::services::Services;

/// The most characters of output kept, and of one cell.
pub const TEXT_MAX: usize = 64 * 1024;
pub const CELL_MAX: usize = 2_000;
/// The most rows of a result kept.
pub const ROWS_MAX: usize = 200;

/// One step as the note writes it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Step {
    /// The block's language, lower case: `sql`, `bash`, `http` …
    pub lang: String,
    /// The connection's name; empty when the block names none.
    pub on: String,
    pub code: String,
}

impl Step {
    /// The step a fenced block is, when its info string says `run`.
    pub fn parse(info: &str, code: &str) -> Option<Step> {
        let (lang, rest) = info.trim().split_once(char::is_whitespace)?;
        let rest = rest.trim_start();
        let rest = rest.strip_prefix("run")?;
        if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
            return None;
        }
        let on = rest
            .trim()
            .strip_prefix("on=")
            .map(|v| match v.chars().next() {
                Some(q @ ('"' | '\'')) => v[1..].split(q).next().unwrap_or_default(),
                _ => v.split_whitespace().next().unwrap_or_default(),
            })
            .unwrap_or_default();
        Some(Step {
            lang: lang.to_lowercase(),
            on: on.trim().to_string(),
            code: code.trim_end().to_string(),
        })
    }

    /// The block a step is written as.
    pub fn block(&self) -> String {
        let q = if self.on.contains('"') { '\'' } else { '"' };
        let on = match self.on.is_empty() {
            true => String::new(),
            false => format!(" on={q}{}{q}", self.on),
        };
        format!("```{} run{on}\n{}\n```\n", self.lang, self.code)
    }
}

/// What a step came to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Answer {
    /// One line on how it went: `12 rows`, `200 OK`, `Exit status 1`.
    pub summary: String,
    pub text: String,
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
    /// There was more than is kept.
    pub cut: bool,
    /// It was carried out and says it failed: a status other than 0.
    pub failed: bool,
}

pub type Running = Pin<Box<dyn Future<Output = Result<Answer, String>> + Send>>;

/// A step that may be run.
pub struct Ready {
    /// What the person is asked first; `None` for one that only reads.
    pub ask: Option<String>,
    /// Whether a cancelled token ends the work itself. Without it no Stop
    /// is offered.
    pub stops: bool,
    pub run: Box<dyn FnOnce(CancellationToken) -> Running + Send>,
}

/// A tool that runs steps.
pub trait Runner: Send + Sync {
    /// The languages it takes; the first is the one a new step gets.
    fn langs(&self) -> &'static [&'static str];

    /// Whether a connection of `kind` is one it runs on.
    fn handles(&self, kind: &str) -> bool;

    /// Whether its steps name a connection.
    fn needs_connection(&self) -> bool {
        true
    }

    /// What `step` would do on `on`: refused with the reason, or ready.
    /// Called on the UI thread, so no file, process or network here.
    fn ready(
        &self,
        s: &Services,
        step: &Step,
        on: Option<&ConnectionProfile>,
    ) -> Result<Ready, String>;
}

#[derive(Clone, Default)]
pub struct Registry {
    runners: Arc<RwLock<Vec<Arc<dyn Runner>>>>,
}

impl Registry {
    pub fn register(&self, r: Arc<dyn Runner>) {
        self.runners.write().push(r);
    }

    pub fn for_lang(&self, lang: &str) -> Option<Arc<dyn Runner>> {
        let runners = self.runners.read();
        runners.iter().find(|r| r.langs().contains(&lang)).cloned()
    }

    /// The connection `step` names, when it is a kind that runs it.
    pub fn connection(
        &self,
        s: &Services,
        step: &Step,
    ) -> Result<Option<ConnectionProfile>, String> {
        let runner = self
            .for_lang(&step.lang)
            .ok_or_else(|| s.i18n.t_args("runbook-no-runner", &[("lang", &step.lang)]))?;
        if !runner.needs_connection() {
            return match step.on.is_empty() {
                true => Ok(None),
                false => Err(s.t("runbook-takes-no-connection")),
            };
        }
        if step.on.is_empty() {
            return Err(s.t("runbook-names-none"));
        }
        let conns = s.connections.read();
        let mut found = conns
            .all()
            .iter()
            .filter(|c| c.name == step.on && runner.handles(&c.kind));
        match (found.next(), found.next()) {
            (Some(c), None) => Ok(Some(c.clone())),
            (None, _) => Err(s
                .i18n
                .t_args("runbook-no-connection", &[("name", &step.on)])),
            // Which of two is meant is not for this to guess.
            _ => Err(s
                .i18n
                .t_args("runbook-two-connections", &[("name", &step.on)])),
        }
    }

    pub fn ready(&self, s: &Services, step: &Step) -> Result<Ready, String> {
        let on = self.connection(s, step)?;
        if step.code.trim().is_empty() {
            return Err(s.t("runbook-empty"));
        }
        let runner = self
            .for_lang(&step.lang)
            .ok_or_else(|| s.t("runbook-empty"))?;
        let mut ready = runner.ready(s, step, on.as_ref())?;
        // No answer leaves with a secret the vault knows, whoever gave it.
        let hide = s.audit.redactor().clone();
        let run = ready.run;
        ready.run = Box::new(move |cancel| {
            let work = run(cancel);
            Box::pin(async move {
                match work.await {
                    Ok(a) => Ok(kept(a, &|t| hide.apply(t))),
                    Err(e) => Err(cut(&hide.apply(&e), TEXT_MAX).0),
                }
            })
        });
        Ok(ready)
    }
}

/// Why a write on `on` (or, with none, in the active environment) is not
/// sent: the profile is read-only or the environment is protected.
pub fn refusal(s: &Services, on: Option<&ConnectionProfile>) -> Option<String> {
    if on.is_some_and(|c| c.read_only) {
        return Some(s.t("runbook-read-only"));
    }
    let envs = s.environments.read();
    envs.effective(on.and_then(|c| c.environment.as_deref()))
        .filter(|e| e.protected)
        .map(|e| s.i18n.t_args("runbook-protected", &[("env", &e.name)]))
}

/// The first `max` characters of `text`, and whether there were more.
fn cut(text: &str, max: usize) -> (String, bool) {
    match text.char_indices().nth(max) {
        Some((at, _)) => (text[..at].to_string(), true),
        None => (text.to_string(), false),
    }
}

/// `a` with `hide` over every text, then cut to what is kept: in that
/// order, or half a secret could be left at the cut.
fn kept(mut a: Answer, hide: &dyn Fn(&str) -> String) -> Answer {
    let mut more = a.cut || a.rows.len() > ROWS_MAX;
    let mut short = |t: &str, max| {
        let (t, cut) = cut(&hide(t), max);
        more |= cut;
        t
    };
    a.summary = short(&a.summary, CELL_MAX);
    a.text = short(&a.text, TEXT_MAX);
    a.columns = a.columns.iter().map(|c| short(c, CELL_MAX)).collect();
    a.rows.truncate(ROWS_MAX);
    for cell in a.rows.iter_mut().flatten() {
        *cell = short(cell, CELL_MAX);
    }
    a.cut = more;
    a
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_block_is_a_step_only_when_it_says_run() {
        let step = |info: &str| Step::parse(info, "select 1\n");
        assert_eq!(step("sql"), None);
        assert_eq!(step("sql running"), None);
        assert_eq!(step("run"), None);
        assert_eq!(step("sql title=run"), None);
        let s = step("SQL run on=\"Shop Postgres\"").unwrap();
        assert_eq!((s.lang.as_str(), s.on.as_str()), ("sql", "Shop Postgres"));
        assert_eq!(s.code, "select 1");
        assert_eq!(step("sql run on=shop").unwrap().on, "shop");
        assert_eq!(step("sql run on='a \"b\"'").unwrap().on, "a \"b\"");
        assert_eq!(step("sql run").unwrap().on, "");
        assert_eq!(step("sql run on=\"").unwrap().on, "");
    }

    #[test]
    fn a_step_reads_back_as_it_was_written() {
        for on in ["", "Shop DB", "the \"old\" one"] {
            let s = Step {
                lang: "sql".into(),
                on: on.into(),
                code: "select 1".into(),
            };
            let block = s.block();
            let info = block.lines().next().unwrap().trim_start_matches('`');
            assert_eq!(Step::parse(info, "select 1\n"), Some(s));
        }
    }

    #[test]
    fn an_answer_is_hidden_first_and_cut_after() {
        let secret = "zq7-long-secret";
        let a = Answer {
            text: format!("{}{secret}", "x".repeat(TEXT_MAX - 4)),
            rows: vec![vec![secret.to_string()]; ROWS_MAX + 1],
            ..Default::default()
        };
        let k = kept(a, &|t| t.replace(secret, "***"));
        assert!(!k.text.contains("zq7"));
        assert_eq!(k.rows.len(), ROWS_MAX);
        assert_eq!(k.rows[0][0], "***");
        assert!(k.cut);
    }
}
