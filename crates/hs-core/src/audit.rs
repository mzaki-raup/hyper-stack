//! The audit log: one record for each write or destructive command a tool
//! sent for the user, or refused to send (docs/06-security.md, the
//! addendum of 2026-12-28).
//!
//! A record says what kind of change it was and to what, never the data:
//! [`mask_statement`] takes the values out of a statement, a tool passes
//! names and counts for the rest, and every text goes through the redactor
//! the vault feeds. A tool hands a record over and goes on; one thread
//! writes them, in order.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{SyncSender, TrySendError, sync_channel};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::logging::Redactor;

/// Records waiting to be written. A tool sends one for each write a person
/// asks for, so a full queue means the disk has stopped answering.
const QUEUE: usize = 4096;
/// The longest detail kept, in characters.
const DETAIL_MAX: usize = 2000;
/// The longest target or error kept, in characters.
const TEXT_MAX: usize = 500;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    #[default]
    Ok,
    Failed,
    /// Not sent: a read-only profile or a protected environment.
    Refused,
}

/// One write, as the file holds it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Record {
    /// RFC 3339, UTC, to the millisecond.
    pub at: String,
    pub workspace: String,
    /// The tool's id: `db`, `redis`, `s3` …
    pub tool: String,
    /// The connection's id and name; empty where a tool has none (Git).
    pub connection_id: String,
    pub connection: String,
    pub environment: String,
    pub protected: bool,
    /// Lower case, as the tool names it: `insert`, `delete`, `purge` …
    pub verb: String,
    pub target: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub detail: String,
    pub outcome: Outcome,
    /// Why it failed or was refused.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub error: String,
    pub os_user: String,
}

/// Who and where, the same for every record a tab makes. Cheap to clone,
/// so a worker or a job's closure takes one with it.
#[derive(Clone)]
pub struct Scope {
    audit: Audit,
    base: Record,
    env: EnvNow,
}

/// The environment's name and whether it is protected, asked for with each
/// record: a tab outlives a switch of either. `None` keeps the base's.
pub type EnvNow = Arc<dyn Fn() -> Option<(String, bool)> + Send + Sync>;

impl std::fmt::Debug for Scope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Scope").field(&self.base.tool).finish()
    }
}

impl Scope {
    /// What the audit log hides, for a result that is shown.
    pub fn redactor(&self) -> &Redactor {
        self.audit.redactor()
    }

    /// The same scope, asking `env` for its environment.
    pub fn with_env(self, env: EnvNow) -> Scope {
        Scope { env, ..self }
    }

    /// Record that `verb` on `target` was sent, and how it went.
    pub fn done<T, E: std::fmt::Display>(
        &self,
        verb: &str,
        target: &str,
        detail: &str,
        result: &Result<T, E>,
    ) {
        let (outcome, error) = match result {
            Ok(_) => (Outcome::Ok, String::new()),
            Err(e) => (Outcome::Failed, mask_message(&e.to_string())),
        };
        self.write(verb, target, detail, outcome, error);
    }

    /// Record that this app did not send `verb` on `target`, and why.
    pub fn refused(&self, verb: &str, target: &str, detail: &str, why: &str) {
        self.write(verb, target, detail, Outcome::Refused, why.to_string());
    }

    /// [`Self::done`], handing the result on: for a call that is matched.
    pub fn through<T, E: std::fmt::Display>(
        &self,
        verb: &str,
        target: &str,
        detail: &str,
        result: Result<T, E>,
    ) -> Result<T, E> {
        self.done(verb, target, detail, &result);
        result
    }

    /// Record a SQL or CQL statement, its values masked.
    pub fn statement<T, E: std::fmt::Display>(
        &self,
        sql: &str,
        quoted_names: bool,
        target: &str,
        result: &Result<T, E>,
    ) {
        let detail = mask_statement(sql, quoted_names);
        self.done(&statement_verb(&detail), target, &detail, result);
    }

    /// Record a statement this app did not send.
    pub fn statement_refused(&self, sql: &str, quoted_names: bool, target: &str, why: &str) {
        let detail = mask_statement(sql, quoted_names);
        self.refused(&statement_verb(&detail), target, &detail, why);
    }

    fn write(&self, verb: &str, target: &str, detail: &str, outcome: Outcome, error: String) {
        let (environment, protected) =
            (self.env)().unwrap_or_else(|| (self.base.environment.clone(), self.base.protected));
        self.audit.record(Record {
            environment,
            protected,
            verb: verb.to_lowercase(),
            target: target.to_string(),
            detail: detail.to_string(),
            outcome,
            error,
            ..self.base.clone()
        });
    }
}

enum Message {
    Record(Box<Record>),
    /// Answered once everything before it is on disk.
    Flush(SyncSender<()>),
    Clear(Box<Record>, SyncSender<std::io::Result<()>>),
}

struct Inner {
    dir: PathBuf,
    redactor: Redactor,
    tx: SyncSender<Message>,
    /// Records that could not be queued or written since the app started.
    lost: Arc<AtomicU64>,
    /// Goes up with every record written, so the viewer knows to read.
    written: Arc<AtomicU64>,
}

/// The app's one audit log. Every clone is the same log.
#[derive(Clone)]
pub struct Audit {
    inner: Arc<Inner>,
}

impl Audit {
    /// The log in `dir`, which is made with its first record. `redactor`
    /// is the one the vault feeds.
    pub fn new(dir: PathBuf, redactor: Redactor) -> Audit {
        let (tx, rx) = sync_channel::<Message>(QUEUE);
        let lost = Arc::new(AtomicU64::new(0));
        let written = Arc::new(AtomicU64::new(0));
        let (folder, missed, count) = (dir.clone(), lost.clone(), written.clone());
        let started = std::thread::Builder::new()
            .name("audit".into())
            .spawn(move || {
                while let Ok(m) = rx.recv() {
                    match m {
                        Message::Record(r) => match append(&folder, &r) {
                            Ok(()) => {
                                count.fetch_add(1, Ordering::Relaxed);
                            }
                            Err(e) => {
                                missed.fetch_add(1, Ordering::Relaxed);
                                tracing::warn!("audit record not written: {e}");
                            }
                        },
                        Message::Flush(done) => {
                            let _ = done.send(());
                        }
                        Message::Clear(r, done) => {
                            let out = clear(&folder).and_then(|()| append(&folder, &r));
                            count.fetch_add(1, Ordering::Relaxed);
                            let _ = done.send(out);
                        }
                    }
                }
            });
        if let Err(e) = started {
            tracing::warn!("the audit log has no writer: {e}");
        }
        Audit {
            inner: Arc::new(Inner {
                dir,
                redactor,
                tx,
                lost,
                written,
            }),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.inner.dir
    }

    pub fn redactor(&self) -> &Redactor {
        &self.inner.redactor
    }

    /// How many records are missing from the file since the app started.
    pub fn lost(&self) -> u64 {
        self.inner.lost.load(Ordering::Relaxed)
    }

    /// Changes whenever the files do.
    pub fn revision(&self) -> u64 {
        self.inner.written.load(Ordering::Relaxed)
    }

    /// Records with these who and where. The other fields of `base` are
    /// filled in per record.
    pub fn scope(&self, base: Record) -> Scope {
        Scope {
            audit: self.clone(),
            base,
            env: Arc::new(|| None),
        }
    }

    /// Queue one record. Never waits: a frame calls it.
    pub fn record(&self, r: Record) {
        let sent = self
            .inner
            .tx
            .try_send(Message::Record(Box::new(self.finish(r))));
        if let Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) = sent {
            self.inner.lost.fetch_add(1, Ordering::Relaxed);
            tracing::warn!("audit record not queued");
        }
    }

    /// The record as it is stored: its time and user filled in, its texts
    /// redacted, on one line and cut to length.
    fn finish(&self, mut r: Record) -> Record {
        if r.at.is_empty() {
            r.at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        }
        if r.os_user.is_empty() {
            r.os_user = os_user();
        }
        for (text, max) in [
            (&mut r.connection, TEXT_MAX),
            (&mut r.target, TEXT_MAX),
            (&mut r.detail, DETAIL_MAX),
            (&mut r.error, TEXT_MAX),
        ] {
            // Redacted first: a cut must not leave half a secret.
            let clean = self.inner.redactor.apply(text);
            *text = shorten(&clean, max);
        }
        r
    }

    /// Wait until every record so far is on disk, or `wait` has passed.
    /// For the app closing, and for reading back; never in a frame.
    pub fn flush(&self, wait: Duration) -> bool {
        let (done, is_done) = sync_channel(1);
        self.inner.tx.send(Message::Flush(done)).is_ok() && is_done.recv_timeout(wait).is_ok()
    }

    /// Every record, oldest first, and how many lines could not be read.
    /// Reads the files: not on the UI thread.
    pub fn read(&self) -> std::io::Result<(Vec<Record>, usize)> {
        self.flush(Duration::from_secs(5));
        let mut out = Vec::new();
        let mut bad = 0;
        for f in months(&self.inner.dir)? {
            for line in std::fs::read_to_string(f)?.lines() {
                match serde_json::from_str(line) {
                    Ok(r) => out.push(r),
                    Err(_) => bad += 1,
                }
            }
        }
        Ok((out, bad))
    }

    /// Remove every record and leave one that says so, made from `base`.
    /// Waits for the writer: not on the UI thread.
    pub fn clear(&self, base: Record) -> std::io::Result<()> {
        let r = self.finish(Record {
            verb: "clear".into(),
            target: "audit log".into(),
            ..base
        });
        let (done, is_done) = sync_channel(1);
        self.inner
            .tx
            .send(Message::Clear(Box::new(r), done))
            .map_err(|_| std::io::Error::other("the audit log has no writer"))?;
        is_done
            .recv()
            .map_err(|_| std::io::Error::other("the audit log has no writer"))?
    }

    /// Remove the months before the last `keep`; 0 keeps them all.
    pub fn prune(&self, keep: u32) -> std::io::Result<()> {
        if keep == 0 {
            return Ok(());
        }
        let now = chrono::Utc::now().date_naive();
        let Some(oldest) = now.checked_sub_months(chrono::Months::new(keep - 1)) else {
            return Ok(());
        };
        let oldest = oldest.format("%Y-%m").to_string();
        for f in months(&self.inner.dir)? {
            if f.file_stem().is_some_and(|s| *s < *oldest.as_str()) {
                std::fs::remove_file(f)?;
            }
        }
        Ok(())
    }
}

fn os_user() -> String {
    std::env::var("USERNAME")
        .or_else(|_| std::env::var("USER"))
        .unwrap_or_default()
}

fn shorten(text: &str, max: usize) -> String {
    let mut out: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if let Some((cut, _)) = out.char_indices().nth(max) {
        out.truncate(cut);
        out.push('…');
    }
    out
}

/// The log's own files (`YYYY-MM.jsonl`), oldest first; none before the
/// first record.
fn months(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let is_month = |s: &str| {
        s.len() == 7
            && s.char_indices()
                .all(|(i, c)| if i == 4 { c == '-' } else { c.is_ascii_digit() })
    };
    let mut out: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.extension().is_some_and(|x| x == "jsonl")
                && p.file_stem().and_then(|s| s.to_str()).is_some_and(is_month)
        })
        .collect();
    out.sort();
    Ok(out)
}

fn append(dir: &Path, r: &Record) -> std::io::Result<()> {
    let month = r.at.get(..7).unwrap_or("0000-00");
    std::fs::create_dir_all(dir)?;
    let mut line = serde_json::to_string(r).map_err(std::io::Error::other)?;
    line.push('\n');
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join(format!("{month}.jsonl")))?
        .write_all(line.as_bytes())
}

fn clear(dir: &Path) -> std::io::Result<()> {
    for f in months(dir)? {
        std::fs::remove_file(f)?;
    }
    Ok(())
}

/// A server's message without the values it repeats: what stands in quotes
/// (`Duplicate entry 'x'`) or as PostgreSQL's `(email)=(x)`.
fn mask_message(text: &str) -> String {
    let b: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        let close = match c {
            // Not the apostrophe of "can't".
            '\'' | '"' | '`' if i == 0 || !b[i - 1].is_alphanumeric() => c,
            '(' if i > 0 && b[i - 1] == '=' => ')',
            _ => {
                out.push(c);
                i += 1;
                continue;
            }
        };
        // To the last quote of the run: a value may hold one itself.
        let end = (i + 1..b.len()).find(|&k| {
            b[k] == close
                && !b
                    .get(k + 1)
                    .is_some_and(|n| n.is_alphanumeric() || *n == close)
        });
        out.push('?');
        i = end.map_or(b.len(), |k| k + 1);
    }
    out
}

/// The first word of a masked statement, or what a `WITH` leads to.
fn statement_verb(masked: &str) -> String {
    let mut words = masked
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase);
    let first = words.next().unwrap_or_default();
    if first != "with" {
        return first;
    }
    words
        .find(|w| matches!(w.as_str(), "insert" | "update" | "delete" | "merge"))
        .unwrap_or(first)
}

/// The names of the fields in a JSON object, comma separated, inner ones
/// as `a.b`; empty when `text` is not one. For a filter or a document,
/// whose values are not kept.
pub fn field_names(text: &str) -> String {
    fn walk(v: &serde_json::Value, path: &str, out: &mut Vec<String>) {
        match v {
            serde_json::Value::Object(m) => {
                for (k, v) in m {
                    let here = if path.is_empty() {
                        k.clone()
                    } else {
                        format!("{path}.{k}")
                    };
                    if v.is_object() || v.is_array() {
                        walk(v, &here, out);
                    } else if !out.contains(&here) {
                        out.push(here);
                    }
                }
            }
            serde_json::Value::Array(a) => a.iter().for_each(|v| walk(v, path, out)),
            _ if !path.is_empty() && !out.iter().any(|x| x == path) => out.push(path.into()),
            _ => {}
        }
    }
    let mut out = Vec::new();
    if let Ok(v) = serde_json::from_str(text) {
        walk(&v, "", &mut out);
    }
    out.join(", ")
}

/// A SQL or CQL statement without its data: every literal and comment is
/// `?`, so what is left names the verb, the tables and the columns.
///
/// `quoted_names` says what `"…"` is to the server: a name (PostgreSQL,
/// Oracle, SQL Server, Cassandra …) or, when false, a string as MySQL and
/// SQLite may read it. Where the dialects disagree on where a literal ends (a
/// backslash before its quote, Oracle's `q'[…]'`) the rest of the statement
/// is `?`: too much is hidden rather than a value shown.
pub fn mask_statement(sql: &str, quoted_names: bool) -> String {
    let b: Vec<char> = sql.chars().collect();
    let mut out = String::with_capacity(sql.len());
    let mut i = 0;
    let at = |i: usize| b.get(i).copied().unwrap_or('\0');
    // The words seen last, for `IDENTIFIED BY` and for a string's prefix.
    let mut word = String::new();
    let end_of = |from: usize, close: &[char]| -> Option<usize> {
        (from..b.len()).find(|&k| b[k..].starts_with(close))
    };
    macro_rules! rest_hidden {
        () => {{
            out.push('?');
            return out;
        }};
    }
    while i < b.len() {
        let c = b[i];
        if c.is_alphabetic() || c == '_' {
            let start = i;
            while i < b.len() && (b[i].is_alphanumeric() || matches!(b[i], '_' | '$' | '#')) {
                i += 1;
            }
            let before = std::mem::take(&mut word);
            word = b[start..i].iter().collect::<String>().to_ascii_uppercase();
            out.extend(&b[start..i]);
            // Oracle takes a password bare: IDENTIFIED BY tiger.
            if word == "BY" && before == "IDENTIFIED" {
                out.push(' ');
                rest_hidden!();
            }
            continue;
        }
        match c {
            '\'' | '"' if c == '\'' || !quoted_names => {
                // q'[it's]' ends where no other dialect would end it.
                if c == '\''
                    && matches!(word.as_str(), "Q" | "NQ")
                    && i > 0
                    && b[i - 1].is_alphabetic()
                {
                    rest_hidden!();
                }
                let mut k = i + 1;
                loop {
                    if k >= b.len() || at(k) == '\\' && matches!(at(k + 1), '\'' | '"' | '\\') {
                        rest_hidden!();
                    }
                    if b[k] == c {
                        if at(k + 1) != c {
                            break;
                        }
                        k += 1;
                    }
                    k += 1;
                }
                out.push('?');
                i = k + 1;
            }
            '"' | '`' | '[' => {
                let close = if c == '[' { ']' } else { c };
                let Some(e) = end_of(i + 1, &[close]) else {
                    rest_hidden!();
                };
                let name = &b[i + 1..e];
                if c == '[' {
                    // A name (SQL Server), or a list of values elsewhere:
                    // read on inside it, unless a quote is left open.
                    if name.iter().filter(|x| **x == '\'').count() % 2 == 1 {
                        rest_hidden!();
                    }
                    out.push('[');
                    i += 1;
                } else {
                    out.extend(&b[i..=e]);
                    i = e + 1;
                }
            }
            '$' => {
                // $$ … $$ and $tag$ … $tag$; $1 is a parameter.
                let mut k = i + 1;
                while at(k).is_alphanumeric() || at(k) == '_' {
                    k += 1;
                }
                if at(k) == '$' && !at(i + 1).is_ascii_digit() {
                    let tag = &b[i..=k];
                    let Some(e) = end_of(k + 1, tag) else {
                        rest_hidden!();
                    };
                    out.push('?');
                    i = e + tag.len();
                } else {
                    out.extend(&b[i..k]);
                    i = k;
                }
            }
            '-' if at(i + 1) == '-'
                && (quoted_names || at(i + 2).is_whitespace() || i + 2 >= b.len()) =>
            {
                out.push('?');
                while i < b.len() && b[i] != '\n' {
                    i += 1;
                }
            }
            // CQL's own comment; a URL is inside a literal.
            '/' if at(i + 1) == '/' => {
                out.push('?');
                while i < b.len() && b[i] != '\n' {
                    i += 1;
                }
            }
            '#' if !quoted_names => {
                out.push('?');
                while i < b.len() && b[i] != '\n' {
                    i += 1;
                }
            }
            '/' if at(i + 1) == '*' => {
                let Some(e) = end_of(i + 2, &['*', '/']) else {
                    rest_hidden!();
                };
                // Nested in PostgreSQL, not in MySQL.
                if end_of(i + 2, &['/', '*']).is_some_and(|n| n < e) {
                    rest_hidden!();
                }
                out.push('?');
                i = e + 2;
            }
            _ if c.is_ascii_digit() || (c == '.' && at(i + 1).is_ascii_digit()) => {
                while i < b.len() && (b[i].is_alphanumeric() || matches!(b[i], '.' | '_' | '-')) {
                    // A minus only inside 1e-5 or a UUID's groups.
                    if b[i] == '-' && !at(i + 1).is_alphanumeric() {
                        break;
                    }
                    i += 1;
                }
                out.push('?');
            }
            _ => {
                out.push(c);
                i += 1;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn log(dir: &Path) -> Audit {
        Audit::new(dir.join("audit"), Redactor::default())
    }

    fn base() -> Record {
        Record {
            workspace: "default".into(),
            tool: "db".into(),
            connection: "Shop".into(),
            environment: "Dev".into(),
            ..Default::default()
        }
    }

    #[test]
    fn a_write_is_kept_with_how_it_went() {
        let tmp = tempfile::tempdir().expect("a folder");
        let a = log(tmp.path());
        let s = a.scope(base());
        s.done("INSERT", "orders", "", &Ok::<_, String>(()));
        s.done("delete", "orders", "", &Err::<(), _>("no such\n table"));
        s.refused("drop", "orders", "", "read-only");
        let (all, bad) = a.read().expect("read");
        assert_eq!(bad, 0);
        let got: Vec<_> = all
            .iter()
            .map(|r| (r.verb.as_str(), r.outcome, r.error.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                ("insert", Outcome::Ok, ""),
                ("delete", Outcome::Failed, "no such table"),
                ("drop", Outcome::Refused, "read-only"),
            ]
        );
        assert!(
            all.iter()
                .all(|r| r.connection == "Shop" && r.at.ends_with('Z'))
        );
        assert_eq!((a.lost(), a.revision()), (0, 3));
    }

    #[test]
    fn a_secret_the_vault_gave_out_is_not_in_the_file() {
        let tmp = tempfile::tempdir().expect("a folder");
        let a = log(tmp.path());
        a.redactor().add("hunter22-long");
        let long = format!("{} hunter22-long", "x".repeat(TEXT_MAX - 8));
        a.scope(base()).done(
            "set",
            &long,
            "hunter22-long",
            &Err::<(), _>("bad hunter22-long"),
        );
        a.read().expect("read");
        for f in months(a.dir()).expect("files") {
            let text = std::fs::read_to_string(f).expect("text");
            assert!(!text.contains("hunter"), "{text}");
        }
    }

    #[test]
    fn clear_leaves_the_record_of_itself_and_old_months_go() {
        let tmp = tempfile::tempdir().expect("a folder");
        let a = log(tmp.path());
        a.record(Record {
            at: "2020-01-05T00:00:00.000Z".into(),
            ..base()
        });
        a.scope(base()).done("x", "y", "", &Ok::<_, String>(()));
        assert!(a.flush(Duration::from_secs(5)));
        std::fs::write(a.dir().join("notes.jsonl"), "mine").expect("a file of the user's");
        a.prune(0).expect("nothing to do");
        assert_eq!(months(a.dir()).expect("files").len(), 2);
        a.prune(12).expect("pruned");
        assert_eq!(months(a.dir()).expect("files").len(), 1);
        a.clear(base()).expect("cleared");
        let (all, _) = a.read().expect("read");
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].verb, "clear");
        assert!(a.dir().join("notes.jsonl").exists(), "not one of ours");
    }

    #[test]
    fn a_statement_keeps_its_names_and_loses_its_values() {
        for (sql, names, want) in [
            (
                "INSERT INTO shop.orders2 (id, note) VALUES (17, 'it''s Ada''s'), (-1.5e-3, NULL)",
                true,
                "INSERT INTO shop.orders2 (id, note) VALUES (?, ?), (-?, NULL)",
            ),
            (
                "UPDATE \"Order\" SET a = $1, b = $$x'y$$, c = $t$ $$ $t$ WHERE id = 5",
                true,
                "UPDATE \"Order\" SET a = $1, b = ?, c = ? WHERE id = ?",
            ),
            (
                "UPDATE `o` SET a = \"secret\" # why\nWHERE b=5--3",
                false,
                "UPDATE `o` SET a = ? ?\nWHERE b=?--?",
            ),
            (
                "DELETE FROM [dbo].[my table] WHERE k IN ['a', 'b'] -- pw\nAND x /* s */ = 0xFF",
                true,
                "DELETE FROM [dbo].[my table] WHERE k IN [?, ?] ?\nAND x ? = ?",
            ),
            (
                "UPDATE t SET v = 'x' // it's\nWHERE id = 1",
                true,
                "UPDATE t SET v = ? ?\nWHERE id = ?",
            ),
            (
                "UPDATE t SET v = 1 WHERE id = 5b1c0000-aaaa-11ee-be56-0242ac120002",
                true,
                "UPDATE t SET v = ? WHERE id = ?",
            ),
        ] {
            assert_eq!(mask_statement(sql, names), want, "{sql}");
        }
    }

    #[test]
    fn a_statement_is_recorded_without_the_value_its_error_repeats() {
        let tmp = tempfile::tempdir().expect("a folder");
        let a = log(tmp.path());
        let s = a.scope(base());
        let sql = "WITH x AS (SELECT 'pw') INSERT INTO t VALUES ('pw')";
        s.statement(
            sql,
            true,
            "t",
            &Err::<(), _>("Duplicate entry 'pw' for key 'k'"),
        );
        s.statement_refused("drop table t", true, "t", "read-only");
        let (all, _) = a.read().expect("read");
        assert_eq!(all[0].verb, "insert");
        assert_eq!(all[0].error, "Duplicate entry ? for key ?");
        assert_eq!(all[1].verb, "drop");
        assert!(!serde_json::to_string(&all).expect("json").contains("pw"));
    }

    #[test]
    fn a_message_loses_the_values_it_repeats() {
        for (text, want) in [
            (
                "can't connect to 10.0.0.5:5432",
                "can't connect to 10.0.0.5:5432",
            ),
            (
                "Key (email)=(a@b.c) already exists.",
                "Key (email)=? already exists.",
            ),
            (
                r#"E11000 dup key: { mail: "a@b.c" }"#,
                "E11000 dup key: { mail: ? }",
            ),
            ("near 'it's Ada': bad", "near ?: bad"),
            ("bad value 'never closed", "bad value ?"),
        ] {
            assert_eq!(mask_message(text), want);
        }
    }

    #[test]
    fn a_record_has_the_environment_of_its_moment() {
        let tmp = tempfile::tempdir().expect("a folder");
        let a = log(tmp.path());
        let now = Arc::new(parking_lot::Mutex::new(None));
        let ask = now.clone();
        let s = a
            .scope(base())
            .with_env(Arc::new(move || ask.lock().clone()));
        s.done("x", "", "", &Ok::<_, String>(()));
        *now.lock() = Some(("Production".to_string(), true));
        s.done("x", "", "", &Ok::<_, String>(()));
        let (all, _) = a.read().expect("read");
        assert_eq!(
            (all[0].environment.as_str(), all[0].protected),
            ("Dev", false)
        );
        assert_eq!(
            (all[1].environment.as_str(), all[1].protected),
            ("Production", true)
        );
    }

    #[test]
    fn a_filter_gives_its_field_names() {
        let names = field_names(
            r#"{"a": {"$gt": 5}, "b.c": "x", "$or": [{"d": 1}, {"d": 2}], "e": ["y"]}"#,
        );
        // In the filter's order or by name, as serde_json was built.
        let mut names: Vec<_> = names.split(", ").collect();
        names.sort_unstable();
        assert_eq!(names, ["$or.d", "a.$gt", "b.c", "e"]);
        assert_eq!(field_names("{a: 1}"), "");
    }

    /// Where two dialects end a literal in different places, no reading of
    /// it may show the value.
    #[test]
    fn a_literal_that_may_end_elsewhere_hides_the_rest() {
        for sql in [
            r"UPDATE t SET a = 'x\', b = 'secret'",
            r"UPDATE t SET a = 'x\'secret'",
            r"UPDATE t SET a = 'x\\', b = 'secret'",
            "UPDATE t SET a = q'[it's secret]'",
            "UPDATE t SET a = 'secret",
            "UPDATE [it's] SET a = 'secret'",
            "UPDATE t SET a = 1 /* a /* b */ 'c */ secret",
            "UPDATE t SET a = $x$ secret",
            "CREATE USER ada IDENTIFIED BY secret",
            "ALTER USER ada identified  by \"secret\"",
        ] {
            for names in [true, false] {
                let got = mask_statement(sql, names);
                assert!(!got.contains("secret"), "{sql} -> {got}");
                assert!(got.ends_with('?'), "{sql} -> {got}");
            }
        }
    }
}
