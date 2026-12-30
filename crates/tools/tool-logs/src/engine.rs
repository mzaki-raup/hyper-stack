//! The reading side (docs/tools/logs.md §5): a task per open source feeds
//! parsed records into [`Shared`], which the UI reads under a short lock.
//! A local file is followed like `tail -F` (appends, truncation and
//! rotation by size shrink or inode change); an SSH file through `tail -F`
//! on an exec channel; a command through its stdout; pasted text once.

use std::collections::HashSet;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use chrono::Utc;
use hs_core::Services;
use hs_ssh::config::{ConfigError, config_from_fields};
use hs_ssh::{ExecChunk, KnownHosts, SshClient, SshFields};
use parking_lot::Mutex;
use serde_json::json;

use crate::parse::{self, Format, Record};
use crate::source::SourceSpec;
use crate::window::Window;

/// How many records a tab keeps; older ones are dropped from the front.
pub const WINDOW: usize = 200_000;
/// How much of a large local file is read on open (the tail of it).
pub const OPEN_BYTES: u64 = 64 * 1024 * 1024;
/// How often a local file is checked for growth.
const POLL: Duration = Duration::from_millis(400);

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Status {
    #[default]
    Idle,
    Connecting,
    Reading,
    /// Live: new lines arrive as they are written.
    Following,
    /// The source ended (a command exited, pasted text).
    Done,
    Failed(String),
}

/// What the UI reads: the record window and the counters around it.
#[derive(Default)]
pub struct Shared {
    pub records: Window,
    /// Records dropped from the front to keep the window bounded.
    pub dropped: u64,
    /// Lines read so far (records plus continuation lines).
    pub lines: u64,
    pub bytes: u64,
    pub status: Status,
    /// The parser in use (detected when the saved one is Auto).
    pub format: Format,
    /// Bumped on every change, so the UI knows when to re-filter.
    pub version: u64,
    /// Bumped when the window is put together anew rather than added to at
    /// its end, so who counted its records starts over.
    pub epoch: u64,
    /// The file was truncated or replaced since it was opened.
    pub rotations: u32,
    /// Stderr of a command, for the status line.
    pub stderr: Vec<String>,
    /// The source's first 64 lines were larger than OPEN_BYTES, so the view
    /// starts part-way through the file.
    pub truncated_start: bool,
    /// How this source spells each level, learned as records arrive.
    pub aliases: parse::LevelAliases,
    /// Old line numbers and their new ones, after a load-older page
    /// renumbered the window so the line column still reads in order.
    /// The screen takes this and moves its bookmarks.
    pub renumber: Vec<(u64, u64)>,
    /// The longest line seen, in characters. The list is monospaced, so
    /// this is all it needs to allocate a width wide enough to scroll to
    /// the end of the longest line rather than clipping it.
    pub max_chars: usize,
    /// What an HTTP server source knows about the file it reads (§22).
    pub http: Option<HttpInfo>,
    /// What an Elasticsearch source's first read left for Load Older
    /// (docs/tools/elk.md §5); `None` until that read has answered.
    pub elastic: Option<ElasticInfo>,
}

/// What an Elasticsearch source knows beside its records.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ElasticInfo {
    /// Where the first read's window started, in epoch milliseconds: with
    /// no record held, Load Older reads the documents before it.
    pub first_from: i64,
    /// Which point-in-time API the server has, once a Load Older has
    /// tried: `Some(None)` is a server without one. Kept so that the next
    /// Load Older neither tries again nor asks the cluster's root.
    pub pit: Option<Option<hs_core::elastic::PitApi>>,
    /// The last read's answer was only part of what matches; the status
    /// line says so until a read is whole again.
    pub partial: Option<crate::elastic::Partial>,
    /// More arrives than one Follow interval reads: the tab is behind,
    /// and the next interval goes on from where this one stopped.
    pub behind: bool,
    /// The window Follow reads again was shortened, to bound how many
    /// documents it remembers.
    pub shortened: bool,
    /// Documents of a millisecond too crowded to reach were passed over.
    pub passed_over: bool,
}

/// The file an HTTP server source is reading (docs/tools/logs.md §22).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HttpInfo {
    /// The file's address, after redirects.
    pub url: String,
    /// The file's length at the last read.
    pub size: u64,
    /// The offset of the oldest byte the window holds: where Load Older
    /// reads back from, and 0 once the file's start is held.
    pub oldest: u64,
    /// The server serves byte ranges; without them every read downloads
    /// the whole file.
    pub ranges: bool,
    /// The 32 MiB cap stopped the first read: how many lines came.
    pub capped: Option<usize>,
    /// The file is over 32 MiB on a server without byte ranges, so it is
    /// not followed and older lines cannot be asked for.
    pub too_big: bool,
    /// The address picked is a page, not a file: the browse column opens
    /// it as a folder (a folder linked without its slash).
    pub folder: Option<String>,
}

impl Shared {
    /// The records ever read, whatever the window has cut since: the mark
    /// of who has seen how much.
    pub fn read_upto(&self) -> u64 {
        self.dropped + self.records.len() as u64
    }

    /// Where in the window the records after the mark `upto` start.
    pub fn unread_from(&self, upto: u64) -> usize {
        (upto.saturating_sub(self.dropped) as usize).min(self.records.len())
    }

    fn push_line(&mut self, format: Format, line: &str) {
        // Every source arrives here, so this is the one place the
        // terminal escapes have to come off. They are not only ugly:
        // they sit between the timestamp and the level, where every
        // parser looks, so a coloured line is also an unparsed one
        // (portainer, measured 2026-10-24). A clean line is borrowed,
        // which is almost every line of almost every log.
        let line: &str = &crate::ansi::strip(line);
        self.lines += 1;
        // A JSON trailer (§22): in a log that is not JSON lines, an
        // object that starts a line belongs to the record before it, and
        // whatever follows its closing brace starts the next record.
        let mut line = line;
        if !matches!(format, Format::Json | Format::Journal | Format::EventLog)
            && let Some(end) = parse::leading_object(line)
        {
            let (object, rest) = line.split_at(end);
            let more = !rest.trim().is_empty();
            if let Some(last) = self.records.last_mut() {
                parse::absorb_trailer(last, object);
                self.version += 1;
                if !more {
                    return;
                }
                line = rest;
            } else if more {
                // Nothing before it to give its fields to. The rest of
                // the line is a record too, and each has its own number.
                let rec = parse::parse(format, self.lines, object);
                self.push_record(rec);
                self.lines += 1;
                line = rest;
            }
        }
        if let Some(last) = self.records.last_mut()
            && parse::is_continuation(format, line)
        {
            last.raw.push('\n');
            last.raw.push_str(line);
            if last.message.is_empty() {
                last.message = line.trim().to_string();
            }
            // A thread dump carries its state and its monitors on the
            // lines *below* the thread header, so the fields it is
            // searched by are read as those lines are folded in.
            parse::absorb_continuation(format, last, line);
            self.version += 1;
            return;
        }
        // Capped: a 4 k line is already past the point of reading, and
        // the row truncates there too.
        self.max_chars = self.max_chars.max(line.chars().take(4000).count());
        let rec = parse::parse(format, self.lines, line);
        // Learn the source's own spelling of each level, at most six
        // lookups for the whole log.
        if let Some(l) = rec.level
            && self.aliases.wants(l)
            && let Some(token) = parse::level_token(&rec)
        {
            let token = token.to_string();
            self.aliases.learn(l, &token);
        }
        self.push_record(rec);
    }

    /// Keep one record and the window bounded. Every source ends here.
    fn push_record(&mut self, rec: Record) {
        self.records.push(rec);
        if self.records.len() > WINDOW {
            let extra = self.records.len() - WINDOW;
            self.records.cut(extra);
            self.dropped += extra as u64;
        }
        self.version += 1;
    }

    /// Where a tail was cut, the window's first record may be nothing but
    /// the JSON trailer of the line before it (§22). Once that line is
    /// read, as the last of `older`, the trailer goes back to it.
    fn heal_seam(&mut self, format: Format, older: &mut [Record]) {
        if matches!(format, Format::Json | Format::Journal | Format::EventLog) {
            return;
        }
        let orphan = self
            .records
            .first()
            .is_some_and(|r| parse::leading_object(&r.raw) == Some(r.raw.len()));
        if orphan
            && let Some(last) = older.last_mut()
            && let Some(trailer) = self.records.take_first()
        {
            parse::absorb_trailer(last, &trailer.raw);
        }
    }

    /// Put older lines before the window, oldest first, and renumber the
    /// whole window so the line column still reads in order. The mapping
    /// from each old line number to its new one is left in `renumber` for
    /// the bookmarks, which are the one thing keyed by that number.
    pub fn prepend(&mut self, older: impl Into<Vec<Record>>) {
        let mut older = older.into();
        older.sort_by_key(|r| r.ts);
        self.prepend_in_order(older);
    }

    /// [`Shared::prepend`] for lines that are already in the order they
    /// are read in: a file's older lines, where a record without a time
    /// of its own must stay where the file has it.
    pub fn prepend_in_order(&mut self, older: impl Into<Vec<Record>>) {
        let older = older.into();
        if older.is_empty() {
            return;
        }
        let current = Vec::from(std::mem::take(&mut self.records));
        let mut all: Vec<Record> = older.into_iter().chain(current).collect();
        if all.len() > WINDOW {
            let extra = all.len() - WINDOW;
            all.drain(..extra);
            self.dropped += extra as u64;
        }
        let mut renumber = Vec::new();
        for (i, rec) in all.iter_mut().enumerate() {
            let new = (i + 1) as u64;
            if rec.line != 0 && rec.line != new {
                renumber.push((rec.line, new));
            }
            rec.line = new;
        }
        // The next appended line continues after the window.
        self.lines = self.dropped + all.len() as u64;
        self.records = all.into();
        self.renumber = renumber;
        self.version += 1;
        self.epoch += 1;
    }

    /// A record a service already parsed and labelled (the Grafana source,
    /// docs/tools/logs.md §21): its labels are its fields, so the
    /// structured view and Copy JSON show them; no continuation folding,
    /// because one frame value is one line.
    fn push_service_record(&mut self, mut rec: Record) {
        self.lines += 1;
        rec.line = self.lines;
        self.max_chars = self.max_chars.max(rec.raw.chars().take(4000).count());
        if let Some(l) = rec.level
            && self.aliases.wants(l)
            && let Some(token) = parse::level_token(&rec)
        {
            let token = token.to_string();
            self.aliases.learn(l, &token);
        }
        self.push_record(rec);
    }

    /// Re-read the sample with a different parser. While the format is
    /// still being detected the records on screen were parsed with a
    /// running guess; when the verdict changes they have to be rebuilt,
    /// or a journalctl tail keeps the plain parsing of its first line
    /// for ever. The sample is capped at `SAMPLE_LINES`, so this is a
    /// few dozen records at most and never runs once the format settles.
    fn reparse(&mut self, format: Format, sample: &[String]) {
        self.records.clear();
        self.epoch += 1;
        self.lines = 0;
        // A different parser may name levels differently.
        self.aliases.clear();
        self.max_chars = 0;
        for l in sample {
            self.push_line(format, l);
        }
        self.version += 1;
    }
}

/// How many lines the detector looks at before fixing the parser.
pub const SAMPLE_LINES: usize = 64;

/// Split a chunk into lines, holding back an unterminated last line.
#[derive(Default)]
pub struct LineSplitter {
    pending: Vec<u8>,
}

impl LineSplitter {
    pub fn push(&mut self, bytes: &[u8]) -> Vec<String> {
        // What was pending has no line break in it.
        let looked = self.pending.len();
        self.pending.extend_from_slice(bytes);
        let mut out = Vec::new();
        let mut start = 0;
        for i in looked..self.pending.len() {
            if self.pending[i] == b'\n' {
                out.push(line_text(&self.pending[start..i]));
                start = i + 1;
            }
        }
        // Once, not for each line: the rest of a large file would move for
        // every line of it (BUG-0213).
        self.pending.drain(..start);
        out
    }

    /// The bytes after the last line break, still waiting for theirs.
    pub fn pending(&self) -> &[u8] {
        &self.pending
    }

    /// Whatever is left (the last line of a file without a newline).
    pub fn flush(&mut self) -> Option<String> {
        if self.pending.is_empty() {
            None
        } else {
            Some(line_text(&std::mem::take(&mut self.pending)))
        }
    }
}

pub(crate) fn line_text(bytes: &[u8]) -> String {
    let bytes = bytes.strip_suffix(b"\r").unwrap_or(bytes);
    String::from_utf8_lossy(bytes).into_owned()
}

/// A local file read incrementally: `poll` returns the lines written since
/// the last call and notices truncation and rotation.
pub struct FileFollower {
    path: PathBuf,
    pos: u64,
    /// The file's first bytes when it was last opened: a rename+create
    /// leaves a file that starts differently. NTFS tunnels creation times
    /// (a file re-created under the same name within 15 s inherits the old
    /// one) and the inode is not portable, so the content is the identity.
    head: Vec<u8>,
    splitter: LineSplitter,
    pub rotations: u32,
}

/// How many leading bytes identify a file.
const HEAD: usize = 512;

fn head_of(path: &Path, len: u64) -> std::io::Result<Vec<u8>> {
    let mut f = File::open(path)?;
    let mut buf = vec![0u8; (len.min(HEAD as u64)) as usize];
    f.read_exact(&mut buf)?;
    Ok(buf)
}

impl FileFollower {
    pub fn new(path: &Path) -> Self {
        Self {
            path: path.to_path_buf(),
            pos: 0,
            head: Vec::new(),
            splitter: LineSplitter::default(),
            rotations: 0,
        }
    }

    /// Read from `from` (a byte offset) to the end now; `pos` follows.
    pub fn read_from(&mut self, from: u64) -> std::io::Result<Vec<String>> {
        let mut f = File::open(&self.path)?;
        let len = f.metadata()?.len();
        f.seek(SeekFrom::Start(from))?;
        let mut buf = Vec::new();
        f.read_to_end(&mut buf)?;
        self.pos = from + buf.len() as u64;
        // The head is what identifies the file next time; a file read
        // from its start supplies it directly.
        self.head = if from == 0 {
            buf.iter().take(HEAD).copied().collect()
        } else {
            head_of(&self.path, len).unwrap_or_default()
        };
        // A file read to its end: the last line counts even without a
        // newline, and a later append continues it.
        let mut lines = self.splitter.push(&buf);
        if let Some(rest) = self.splitter.flush() {
            lines.push(rest);
        }
        Ok(lines)
    }

    /// Open at the end of a large file (the last OPEN_BYTES), or at the
    /// start of a small one. Returns the lines and whether the start was
    /// cut.
    pub fn open(&mut self) -> std::io::Result<(Vec<String>, bool)> {
        let len = std::fs::metadata(&self.path)?.len();
        let from = len.saturating_sub(OPEN_BYTES);
        let mut lines = self.read_from(from)?;
        if from > 0 && !lines.is_empty() {
            // The first line is almost certainly a fragment.
            lines.remove(0);
        }
        Ok((lines, from > 0))
    }

    /// New lines since the last call. A shorter file or a new identity is
    /// a rotation: start over from the beginning.
    pub fn poll(&mut self) -> std::io::Result<Vec<String>> {
        let meta = match std::fs::metadata(&self.path) {
            Ok(m) => m,
            // Mid-rotation the file may be gone for a moment.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let len = meta.len();
        // Shrunk (copytruncate), or the same path now starts differently
        // (rename + create). An untouched head of the same length is the
        // same file growing.
        let rotated = len < self.pos || {
            let want = self.head.len().min(len as usize);
            want > 0 && head_of(&self.path, want as u64).is_ok_and(|h| h != self.head[..want])
        };
        if rotated {
            self.rotations += 1;
            self.pos = 0;
            self.splitter = LineSplitter::default();
            return self.read_from(0);
        }
        if len == self.pos {
            return Ok(Vec::new());
        }
        self.read_from(self.pos)
    }

    pub fn position(&self) -> u64 {
        self.pos
    }
}

/// The parser for a source: the saved one, or detected from a sample.
/// Why a log file would not open, in terms the reader can act on.
///
/// A database's log is the case that bites: MySQL and PostgreSQL on
/// Windows keep theirs under `ProgramData` with an ACL that grants only
/// the service account and the administrators group, so a normal user's
/// process is refused with a bare "Access is denied. (os error 5)" that
/// says nothing about what to do (owner's report, 2026-10-24). The raw
/// error is kept - it is the ground truth - and the remedy added after
/// it.
pub fn explain_open(path: &std::path::Path, e: &std::io::Error) -> String {
    let shown = path.display();
    match e.kind() {
        std::io::ErrorKind::PermissionDenied => format!(
            "{shown}: {e} - the file's permissions do not let this user read it. \
             Grant your account Read on the file, or start HyperStack as an \
             administrator. For a server running in a container or as a unit, \
             follow its own log instead: Add Source, source type Command."
        ),
        std::io::ErrorKind::NotFound => format!(
            "{shown}: {e} - check the path, and whether the server logs to a \
             file at all rather than to stdout or the Event Log."
        ),
        _ => format!("{shown}: {e}"),
    }
}

fn pick_format(saved: Format, sample: &[String]) -> Format {
    if saved != Format::Auto {
        return saved;
    }
    // Detection reads the same text the records will hold, escapes
    // already gone: a JSON line behind a colour code does not start
    // with `{`, and the sample would be read as plain.
    // A record's JSON trailer with the next record after its brace is
    // read as that record: such a log is not JSON lines, though most of
    // its lines start with `{` (§22).
    let clean: Vec<String> = sample
        .iter()
        .map(|l| crate::ansi::strip(l).into_owned())
        .map(|l| match parse::leading_object(&l) {
            Some(end) if !l[end..].trim().is_empty() => l[end..].to_string(),
            _ => l,
        })
        .collect();
    let refs: Vec<&str> = clean.iter().map(String::as_str).collect();
    parse::detect(&refs)
}

/// A running source. Dropping it stops the task.
pub struct Runner {
    stop: Arc<AtomicBool>,
    /// The child of a followed command, so closing the tab **ends** it.
    ///
    /// The flag alone does not: the follower is parked in a blocking
    /// `read` on the child's pipe and looks at the flag again only when
    /// a line arrives, which for a quiet source is never. A
    /// `docker logs --follow` on an idle container therefore outlived
    /// its tab, and kept the process alive at exit (owner's report,
    /// 2026-10-25). Killing the child closes the pipe, which is what
    /// the read is waiting for.
    child: Arc<Mutex<Option<std::process::Child>>>,
    /// The sources of a merged view, each with a runner of its own.
    children: Vec<Runner>,
}

impl Drop for Runner {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(c) = self.child.lock().take() {
            end_child(c, hs_core::runtime::shutting_down());
        }
    }
}

/// End a followed command: on a thread of its own while the app runs,
/// in place (`wait`) when it is closing.
///
/// A runner is dropped on the UI thread - a tab closed, a source
/// reopened, a format changed - and `kill_tree` runs `taskkill` and waits
/// for the child, which held the window for as long as that took
/// (BUG-0087). At exit there is no later: the process leaves through
/// `exit`, a thread would be cut off, and the child would outlive the
/// app, so the kill is made before `drop` returns.
fn end_child(child: std::process::Child, wait: bool) {
    if wait {
        hs_core::paths::kill_tree(child);
        return;
    }
    // The child is handed over through a slot, so it is still here to be
    // ended in place if the thread cannot be started.
    let handed = Arc::new(Mutex::new(Some(child)));
    let theirs = handed.clone();
    let started = std::thread::Builder::new()
        .name("hs-logs-end".into())
        .spawn(move || {
            if let Some(c) = theirs.lock().take() {
                hs_core::paths::kill_tree(c);
            }
        });
    if started.is_err()
        && let Some(c) = handed.lock().take()
    {
        hs_core::paths::kill_tree(c);
    }
}

/// How many lines are read in one hold of the window's lock.
const FEED_BLOCK: usize = 1_000;

fn feed(shared: &Mutex<Shared>, format: Format, lines: &[String], bytes: u64) {
    // A first read can be hundreds of thousands of lines, and the window
    // draws from the same lock: it gets its turn between blocks.
    for some in lines.chunks(FEED_BLOCK) {
        let mut sh = shared.lock();
        for l in some {
            sh.push_line(format, l);
        }
        parking_lot::MutexGuard::unlock_fair(sh);
    }
    shared.lock().bytes += bytes;
}

fn set_status(shared: &Mutex<Shared>, status: Status) {
    let mut sh = shared.lock();
    sh.status = status;
    sh.version += 1;
}

/// Start reading `spec` into `shared`. `text` is the pasted content for a
/// text source.
pub fn start(
    services: &Services,
    spec: &SourceSpec,
    saved_format: Format,
    tail_lines: u32,
    text: Option<String>,
    shared: Arc<Mutex<Shared>>,
) -> Runner {
    let stop = Arc::new(AtomicBool::new(false));
    let waker = services.runtime.waker();
    let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || waker.request_repaint());
    {
        let mut sh = shared.lock();
        *sh = Shared::default();
        sh.status = Status::Connecting;
    }
    let child_slot: Arc<Mutex<Option<std::process::Child>>> = Arc::new(Mutex::new(None));
    let mut runner = Runner {
        stop: stop.clone(),
        child: child_slot.clone(),
        children: Vec::new(),
    };
    match spec {
        SourceSpec::Merge { parts } => {
            // Each part reads into a window of its own; the merge task
            // moves what arrives into this tab's window in time order.
            let mut feeds: Vec<(String, Arc<Mutex<Shared>>)> = Vec::with_capacity(parts.len());
            for p in parts {
                let child_shared = Arc::new(Mutex::new(Shared::default()));
                runner.children.push(start(
                    services,
                    &p.spec,
                    p.format,
                    p.tail_lines,
                    None,
                    child_shared.clone(),
                ));
                feeds.push((p.label.clone(), child_shared));
            }
            {
                let mut sh = shared.lock();
                // Structured, so the `source` field can be pinned.
                sh.format = Format::Json;
                sh.status = Status::Following;
            }
            services.runtime.spawn(async move {
                merge_loop(feeds, shared, stop, wake).await;
            });
        }
        SourceSpec::Text { .. } => {
            let text = text.unwrap_or_default();
            let lines: Vec<String> = text.lines().map(|l| l.to_string()).collect();
            let format = pick_format(saved_format, &lines);
            let mut sh = shared.lock();
            sh.format = format;
            for l in &lines {
                sh.push_line(format, l);
            }
            sh.bytes = text.len() as u64;
            sh.status = Status::Done;
            sh.version += 1;
        }
        SourceSpec::LocalFile { path } => {
            let path = PathBuf::from(path);
            services.runtime.spawn(async move {
                let r = tokio::task::spawn_blocking(move || {
                    follow_local(&path, saved_format, &shared, &stop, &wake)
                })
                .await;
                if let Err(e) = r {
                    tracing::warn!("log follower ended: {e}");
                }
            });
        }
        SourceSpec::SshFile { conn_id, path } => {
            let command = format!("tail -n {tail_lines} -F {}", shell_quote(path));
            start_remote(
                services,
                conn_id,
                command,
                None,
                saved_format,
                shared,
                stop,
                wake,
            );
        }
        SourceSpec::Command {
            conn_id: Some(conn_id),
            command,
            stdin_secret,
        } => {
            start_remote(
                services,
                conn_id,
                command.clone(),
                stdin_secret.as_deref(),
                saved_format,
                shared,
                stop,
                wake,
            );
        }
        SourceSpec::Grafana {
            conn_id,
            datasource,
            datasource_type,
            query,
            follow_secs,
        } => {
            start_grafana(
                services,
                conn_id,
                datasource,
                datasource_type,
                query,
                *follow_secs,
                tail_lines,
                shared,
                stop,
                wake,
            );
        }
        SourceSpec::Http {
            url,
            file,
            follow_secs,
        } => {
            start_http(
                services,
                url,
                file,
                *follow_secs,
                saved_format,
                tail_lines,
                shared,
                stop,
                wake,
            );
        }
        SourceSpec::Elasticsearch {
            conn_id,
            index,
            query,
            time_field,
            follow_secs,
        } => {
            start_elastic(
                services,
                conn_id,
                index,
                query,
                time_field,
                *follow_secs,
                tail_lines,
                shared,
                stop,
                wake,
            );
        }
        SourceSpec::K8sPod {
            conn_id,
            namespace,
            pod,
            container,
        } => {
            start_pod(
                services,
                conn_id,
                namespace.clone(),
                pod.clone(),
                container.clone(),
                saved_format,
                tail_lines,
                shared,
                stop,
                wake,
            );
        }
        SourceSpec::Command {
            conn_id: None,
            command,
            ..
        } => {
            // An Event Log source saved before BUG-0142 or BUG-0148 runs
            // as today's command, which writes UTF-8 and says when the log
            // cannot be read.
            let command =
                crate::parse::upgrade_eventlog_command(command).unwrap_or_else(|| command.clone());
            services.runtime.spawn(async move {
                let r = tokio::task::spawn_blocking(move || {
                    run_local_command(&command, saved_format, &shared, &stop, &wake, &child_slot)
                })
                .await;
                if let Err(e) = r {
                    tracing::warn!("log command ended: {e}");
                }
            });
        }
    }
    runner
}

/// Drain every child window into the merged one, in timestamp order,
/// four times a second (docs/tools/logs.md §9).
async fn merge_loop(
    feeds: Vec<(String, Arc<Mutex<Shared>>)>,
    shared: Arc<Mutex<Shared>>,
    stop: Arc<AtomicBool>,
    wake: Arc<dyn Fn() + Send + Sync>,
) {
    // Absolute record index consumed per child (its `dropped` + offset).
    let mut consumed: Vec<u64> = vec![0; feeds.len()];
    loop {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        let mut fresh: Vec<Record> = Vec::new();
        let mut statuses: Vec<Status> = Vec::with_capacity(feeds.len());
        let mut bytes = 0u64;
        for (i, (label, child)) in feeds.iter().enumerate() {
            let ch = child.lock();
            statuses.push(ch.status.clone());
            bytes += ch.bytes;
            let abs_len = ch.dropped + ch.records.len() as u64;
            let from = consumed[i].saturating_sub(ch.dropped) as usize;
            for r in ch.records.iter().skip(from) {
                let mut r = r.clone();
                r.fields.insert(0, ("source".to_string(), label.clone()));
                fresh.push(r);
            }
            consumed[i] = abs_len;
        }
        let status = merged_status(&statuses);
        let mut sh = shared.lock();
        let changed = !fresh.is_empty()
            || std::mem::discriminant(&sh.status) != std::mem::discriminant(&status);
        for r in fresh {
            sh.max_chars = sh.max_chars.max(r.raw.chars().take(4000).count());
            insert_by_time(&mut sh.records, r);
        }
        if sh.records.len() > WINDOW {
            let extra = sh.records.len() - WINDOW;
            sh.records.cut(extra);
            sh.dropped += extra as u64;
        }
        sh.lines = sh.dropped + sh.records.len() as u64;
        sh.bytes = bytes;
        sh.status = status;
        if changed {
            sh.version += 1;
            drop(sh);
            wake();
        }
    }
}

/// The merged view follows while any source does, is done when every
/// source is, and fails only when all of them failed.
fn merged_status(statuses: &[Status]) -> Status {
    if statuses
        .iter()
        .any(|s| matches!(s, Status::Following | Status::Reading | Status::Connecting))
    {
        return Status::Following;
    }
    if statuses.iter().all(|s| matches!(s, Status::Failed(_))) {
        return statuses
            .iter()
            .find_map(|s| match s {
                Status::Failed(e) => Some(Status::Failed(e.clone())),
                _ => None,
            })
            .unwrap_or(Status::Done);
    }
    Status::Done
}

/// Records arrive nearly in order, so the right place is found by walking
/// back from the end; an undated record goes last.
fn insert_by_time<L>(records: &mut L, r: Record)
where
    L: std::ops::DerefMut<Target = [Record]> + Extend<Record>,
{
    let Some(t) = r.ts else {
        records.extend([r]);
        return;
    };
    let mut pos = records.len();
    while pos > 0 {
        match records[pos - 1].ts {
            // Undated records sit where they arrived; a dated one slots
            // in before them.
            Some(prev) if prev > t => pos -= 1,
            None => pos -= 1,
            _ => break,
        }
    }
    records.extend([r]);
    records[pos..].rotate_right(1);
}

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

fn follow_local(
    path: &Path,
    saved_format: Format,
    shared: &Mutex<Shared>,
    stop: &AtomicBool,
    wake: &Arc<dyn Fn() + Send + Sync>,
) {
    let mut follower = FileFollower::new(path);
    set_status(shared, Status::Reading);
    let (lines, cut) = match follower.open() {
        Ok(v) => v,
        Err(e) => {
            set_status(shared, Status::Failed(explain_open(path, &e)));
            wake();
            return;
        }
    };
    let format = pick_format(saved_format, &lines);
    {
        let mut sh = shared.lock();
        sh.format = format;
        sh.truncated_start = cut;
    }
    feed(shared, format, &lines, follower.position());
    set_status(shared, Status::Following);
    wake();
    while !stop.load(Ordering::Relaxed) {
        std::thread::sleep(POLL);
        match follower.poll() {
            Ok(lines) => {
                if follower.rotations > shared.lock().rotations {
                    let mut sh = shared.lock();
                    sh.rotations = follower.rotations;
                    sh.version += 1;
                }
                if !lines.is_empty() {
                    let bytes: u64 = lines.iter().map(|l| l.len() as u64 + 1).sum();
                    feed(shared, format, &lines, bytes);
                    wake();
                }
            }
            Err(e) => {
                set_status(shared, Status::Failed(e.to_string()));
                wake();
                return;
            }
        }
    }
}

fn run_local_command(
    command: &str,
    saved_format: Format,
    shared: &Mutex<Shared>,
    stop: &AtomicBool,
    wake: &Arc<dyn Fn() + Send + Sync>,
    child_slot: &Mutex<Option<std::process::Child>>,
) {
    use std::process::Stdio;
    // `background_command`, not `Command::new`: a GUI app that spawns a
    // console program flashes a console window on Windows, and a followed
    // command keeps one open for as long as the tab lives. HyperStack has
    // its own terminal; it should never put a stray one on the desktop
    // (owner's report, 2026-10-24).
    let mut cmd = if cfg!(windows) {
        let mut c = hs_core::paths::background_command("cmd");
        c.args(["/C", command]);
        c
    } else {
        let mut c = hs_core::paths::background_command("sh");
        c.args(["-c", command]);
        c
    };
    let mut child = match cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::null())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            set_status(shared, Status::Failed(e.to_string()));
            wake();
            return;
        }
    };
    set_status(shared, Status::Following);
    let mut out = child.stdout.take().expect("piped");
    let mut err = child.stderr.take().expect("piped");
    // The reader owns the pipes; the Runner owns the child, so closing
    // the tab can kill it while this thread is parked in `read`.
    *child_slot.lock() = Some(child);
    // Stderr on its own thread, so a chatty command cannot block stdout.
    let shared_err: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let err_sink = shared_err.clone();
    let err_thread = std::thread::spawn(move || {
        let mut split = LineSplitter::default();
        let mut buf = [0u8; 8192];
        loop {
            match err.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => err_sink.lock().extend(split.push(&buf[..n])),
            }
        }
    });
    let mut split = LineSplitter::default();
    let mut format: Option<Format> = None;
    let mut sample: Vec<String> = Vec::new();
    let mut buf = [0u8; 16384];
    loop {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        match out.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let lines = split.push(&buf[..n]);
                ingest(
                    &mut format,
                    &mut sample,
                    saved_format,
                    shared,
                    &lines,
                    n as u64,
                );
                let errs: Vec<String> = std::mem::take(&mut *shared_err.lock());
                if !errs.is_empty() {
                    shared.lock().stderr.extend(errs);
                }
                wake();
            }
        }
    }
    if let Some(rest) = split.flush() {
        ingest(&mut format, &mut sample, saved_format, shared, &[rest], 0);
    }
    let _ = err_thread.join();
    let errs: Vec<String> = std::mem::take(&mut *shared_err.lock());
    if !errs.is_empty() {
        shared.lock().stderr.extend(errs);
    }
    if let Some(c) = child_slot.lock().take() {
        hs_core::paths::kill_tree(c);
    }
    if !stop.load(Ordering::Relaxed) {
        set_status(shared, Status::Done);
    }
    wake();
}

/// Feed lines, detecting the format from the first ones when it is Auto.
fn ingest(
    format: &mut Option<Format>,
    sample: &mut Vec<String>,
    saved_format: Format,
    shared: &Mutex<Shared>,
    lines: &[String],
    bytes: u64,
) {
    // Settled: the sample is full, or the user pinned a parser.
    if let Some(f) = *format {
        feed(shared, f, lines, bytes);
        return;
    }
    if saved_format != Format::Auto {
        *format = Some(saved_format);
        shared.lock().format = saved_format;
        feed(shared, saved_format, lines, bytes);
        return;
    }
    // Auto, still sampling. Show the lines now with the best guess so far
    // rather than holding them back until 64 have arrived: a followed
    // source that is quiet - `journalctl -f -u docker` on an idle unit -
    // would otherwise look empty until the user picked a parser by hand
    // (owner's report, 2026-10-23).
    sample.extend(lines.iter().cloned());
    let guess = pick_format(Format::Auto, sample);
    let settled = sample.len() >= SAMPLE_LINES;
    let previous = shared.lock().format;
    if guess != previous {
        // The verdict changed, so what was already shown was parsed with
        // the wrong one. The sample is bounded, so re-reading it is cheap.
        let mut sh = shared.lock();
        sh.format = guess;
        sh.reparse(guess, sample);
        sh.bytes += bytes;
    } else {
        feed(shared, guess, lines, bytes);
    }
    if settled {
        *format = Some(guess);
        sample.clear();
    }
}

/// Lock the parser in when a stream ends before the sample filled. The
/// records are already on screen (see `ingest`); this only re-reads them
/// if the final verdict differs from the running guess.
fn settle(
    format: &mut Option<Format>,
    sample: &mut Vec<String>,
    saved_format: Format,
    shared: &Mutex<Shared>,
) {
    if format.is_some() {
        return;
    }
    let f = pick_format(saved_format, sample);
    let mut sh = shared.lock();
    if sh.format != f {
        sh.format = f;
        sh.reparse(f, sample);
    }
    drop(sh);
    *format = Some(f);
    sample.clear();
}

/// Follow one Grafana data source's log lines (docs/tools/logs.md §21).
/// Grafana has no push channel the app can rely on, so Follow polls: each
/// interval asks for what arrived since the newest line seen, drops
/// duplicates by time and line, and stops with the tab.
#[allow(clippy::too_many_arguments)]
fn start_grafana(
    services: &Services,
    conn_id: &str,
    datasource: &str,
    datasource_type: &str,
    query: &str,
    follow_secs: u32,
    tail_lines: u32,
    shared: Arc<Mutex<Shared>>,
    stop: Arc<AtomicBool>,
    wake: Arc<dyn Fn() + Send + Sync>,
) {
    // The profile, the environment's variables and the vault are read on
    // this thread, so a locked vault is a sentence in the tab at once.
    let client = match crate::grafana::client(services, conn_id) {
        Ok(c) => c,
        Err(e) => {
            set_status(&shared, Status::Failed(e));
            wake();
            return;
        }
    };
    let (ds, ds_type, expr) = (
        datasource.to_string(),
        datasource_type.to_string(),
        query.to_string(),
    );
    let max_lines = tail_lines.clamp(1, 5000) as usize;
    services.runtime.spawn(async move {
        // The newest line seen, in epoch milliseconds, and the lines
        // already taken: the next read overlaps by a millisecond so a
        // burst in one millisecond is not missed, and the set drops it.
        let mut newest: i64 = 0;
        let mut seen: HashSet<(i64, String)> = HashSet::new();
        loop {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            let to = Utc::now().timestamp_millis();
            let from = if newest > 0 {
                newest - 1
            } else {
                to - 24 * 60 * 60 * 1000
            };
            let body = if ds_type == "loki" {
                json!({
                    "expr": expr, "queryType": "range",
                    "direction": "backward", "maxLines": max_lines,
                })
            } else {
                json!({ "query": expr })
            };
            let frames = match client
                .query(
                    &ds,
                    &ds_type,
                    vec![body],
                    hs_core::grafana::Window {
                        from,
                        to,
                        max_points: 1000,
                        interval_ms: 1000,
                    },
                )
                .await
            {
                Ok(f) => f,
                Err(e) => {
                    set_status(&shared, Status::Failed(e));
                    wake();
                    return;
                }
            };
            {
                let records = crate::grafana::records_of(&frames, &mut seen, &mut newest);
                let mut sh = shared.lock();
                for rec in records {
                    sh.push_service_record(rec);
                }
                if seen.len() > 100_000 {
                    // A very long follow; the overlap costs one page at most.
                    seen.clear();
                }
            }
            set_status(&shared, Status::Following);
            wake();
            if follow_secs == 0 {
                set_status(&shared, Status::Done);
                wake();
                return;
            }
            tokio::time::sleep(Duration::from_secs(u64::from(follow_secs.max(1)))).await;
        }
    });
}

/// One page before the oldest line the window holds, for a Grafana source
/// (docs/tools/logs.md §21): the query's window ends at that line's time,
/// the page's duplicates are dropped against the window, and the page is
/// put in front of it. Returns how many lines were added.
pub async fn older_page(
    services: &Services,
    spec: &SourceSpec,
    shared: Arc<Mutex<Shared>>,
    max_lines: usize,
    stop: &AtomicBool,
) -> Result<usize, String> {
    if let SourceSpec::Http { url, file, .. } = spec {
        return older_http(url, file, shared, max_lines, stop).await;
    }
    if let SourceSpec::Elasticsearch {
        conn_id,
        index,
        query,
        time_field,
        ..
    } = spec
    {
        // The search clamps History Lines to what one search returns.
        let lines = u32::try_from(max_lines).unwrap_or(u32::MAX);
        // On the runtime already: the client, whose making reads the CA
        // file, is built here and not where the button was pressed.
        let config = crate::elastic::config(services, conn_id)?;
        let client = Arc::new(hs_core::elastic::Elastic::new(config)?);
        let search = crate::elastic::Search::new(index, query, time_field, lines)
            .map_err(|e| e.sentence(services, index))?;
        return older_elastic(&client, &search, &shared, stop)
            .await
            .map_err(|e| e.sentence(services, index));
    }
    let SourceSpec::Grafana {
        conn_id,
        datasource,
        datasource_type,
        query,
        ..
    } = spec
    else {
        return Err("Older lines are read for a Grafana source only.".into());
    };
    let (before, existing) = {
        let sh = shared.lock();
        let before = sh
            .records
            .iter()
            .filter_map(|r| r.ts)
            .map(|t| t.timestamp_millis())
            .min();
        let existing: HashSet<(i64, String)> = sh
            .records
            .iter()
            .filter_map(|r| r.ts.map(|t| (t.timestamp_millis(), r.raw.clone())))
            .collect();
        (before, existing)
    };
    let Some(before) = before else {
        return Ok(0);
    };
    let client = crate::grafana::client(services, conn_id)?;
    let body = if datasource_type == "loki" {
        json!({
            "expr": query, "queryType": "range",
            "direction": "backward", "maxLines": max_lines.max(1),
        })
    } else {
        json!({ "query": query })
    };
    let frames = client
        .query(
            datasource,
            datasource_type,
            vec![body],
            hs_core::grafana::Window {
                from: before - 24 * 60 * 60 * 1000,
                to: before,
                max_points: 1000,
                interval_ms: 1000,
            },
        )
        .await?;
    let (mut seen, mut newest) = (HashSet::new(), 0);
    let mut records = crate::grafana::records_of(&frames, &mut seen, &mut newest);
    records.retain(|r| {
        let Some(t) = r.ts else {
            return false;
        };
        let at = t.timestamp_millis();
        at <= before && !existing.contains(&(at, r.raw.clone()))
    });
    let added = records.len();
    if added > 0 {
        shared.lock().prepend(records);
    }
    Ok(added)
}

/// `fut`, unless the tab stops first: the flag is looked at five times a
/// second, and dropping the future drops the request in flight. An answer
/// that arrives after the stop is dropped too - the window it was read
/// for may already hold another file.
async fn or_stop<T>(stop: &AtomicBool, fut: impl std::future::Future<Output = T>) -> Option<T> {
    tokio::pin!(fut);
    loop {
        tokio::select! {
            out = &mut fut => return (!stop.load(Ordering::Relaxed)).then_some(out),
            _ = tokio::time::sleep(Duration::from_millis(200)) => {
                if stop.load(Ordering::Relaxed) {
                    return None;
                }
            }
        }
    }
}

/// Read and follow one file of an HTTP server (docs/tools/logs.md §22).
/// With no file picked there is nothing to read yet: the tab shows the
/// browse column and waits.
// The same nine every source's starter takes, as `start_grafana` does.
#[allow(clippy::too_many_arguments)]
fn start_http(
    services: &Services,
    url: &str,
    file: &str,
    follow_secs: u32,
    saved_format: Format,
    tail_lines: u32,
    shared: Arc<Mutex<Shared>>,
    stop: Arc<AtomicBool>,
    wake: Arc<dyn Fn() + Send + Sync>,
) {
    if file.is_empty() {
        set_status(&shared, Status::Idle);
        wake();
        return;
    }
    let target = match crate::http::file_url(url, file) {
        Ok(u) => u,
        Err(e) => {
            set_status(&shared, Status::Failed(e));
            wake();
            return;
        }
    };
    let history = tail_lines.clamp(1, 100_000) as usize;
    let rotated = services.t("logs-http-rotated");
    services.runtime.spawn(async move {
        let out = follow_http(
            target,
            follow_secs,
            saved_format,
            history,
            rotated,
            &shared,
            &stop,
            &wake,
        )
        .await;
        if let Err(e) = out
            && !stop.load(Ordering::Relaxed)
        {
            set_status(&shared, Status::Failed(e));
        }
        wake();
    });
}

/// The first read (the tail, by a suffix range) and then the poll: each
/// interval asks for the bytes added since. `Ok` is a source that ended
/// or was stopped; `Err` is the sentence for the tab's error state.
// What `start_http` was given, less the services it has finished with.
#[allow(clippy::too_many_arguments)]
async fn follow_http(
    target: reqwest::Url,
    follow_secs: u32,
    saved_format: Format,
    history: usize,
    rotated: String,
    shared: &Mutex<Shared>,
    stop: &AtomicBool,
    wake: &Arc<dyn Fn() + Send + Sync>,
) -> Result<(), String> {
    use crate::http::{self, Kind, Poll, WholePoll};
    let client = http::client()?;
    let Some(probe) = or_stop(stop, http::probe(&client, &target)).await else {
        return Ok(());
    };
    let probe = probe?;
    let Some(kind) = or_stop(stop, http::kind_of(&client, &probe)).await else {
        return Ok(());
    };
    match kind? {
        Kind::Text => {}
        Kind::Refused(why) => return Err(why),
        Kind::Folder => {
            let mut sh = shared.lock();
            if stop.load(Ordering::Relaxed) {
                return Ok(());
            }
            sh.http = Some(HttpInfo {
                folder: Some(probe.url.to_string()),
                ..Default::default()
            });
            sh.status = Status::Idle;
            sh.version += 1;
            return Ok(());
        }
    }
    set_status(shared, Status::Reading);
    wake();
    let url = probe.url;
    let Some(tail) = or_stop(stop, http::read_tail(&client, &url, history)).await else {
        return Ok(());
    };
    let tail = tail?;
    let mut ranges = tail.ranges;
    let mut offset = tail.end;
    let (mut etag, mut modified) = (tail.etag.clone(), tail.modified.clone());
    let too_big = !ranges && offset > http::READ_CAP;
    {
        // The stop flag is set before the window is given to another
        // file, so reading it under the window's lock keeps this file's
        // facts out of that one's window.
        let mut sh = shared.lock();
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        sh.http = Some(HttpInfo {
            url: url.to_string(),
            size: offset,
            oldest: tail.start,
            ranges,
            capped: tail.capped.then_some(tail.lines.len()),
            too_big,
            folder: None,
        });
    }
    let mut format = None;
    let mut sample = Vec::new();
    let mut tailer = http::Tailer::default();
    ingest(
        &mut format,
        &mut sample,
        saved_format,
        shared,
        &tail.lines,
        offset.saturating_sub(tail.start),
    );
    let last = tailer.push(&tail.pending);
    ingest(&mut format, &mut sample, saved_format, shared, &last, 0);
    if follow_secs == 0 || too_big {
        settle(&mut format, &mut sample, saved_format, shared);
        set_status(shared, Status::Done);
        return Ok(());
    }
    set_status(shared, Status::Following);
    wake();
    loop {
        let pause = tokio::time::sleep(Duration::from_secs(u64::from(follow_secs.max(1))));
        if or_stop(stop, pause).await.is_none() {
            return Ok(());
        }
        // What this read added, and whether the file started again.
        let (bytes, restarted) = if ranges {
            let Some(answer) = or_stop(stop, http::poll(&client, &url, offset)).await else {
                return Ok(());
            };
            match answer? {
                Poll::Bytes(b) => (b, false),
                Poll::Nothing => continue,
                Poll::Rotated => (Vec::new(), true),
                Poll::NoRanges => {
                    ranges = false;
                    if let Some(h) = shared.lock().http.as_mut() {
                        h.ranges = false;
                    }
                    continue;
                }
            }
        } else {
            // Each of these reads is the whole file: past the cap they
            // stop (§22), whether the file was that large when it was
            // opened, grew to it, or lost its byte ranges on the way.
            if offset > http::READ_CAP {
                if let Some(h) = shared.lock().http.as_mut() {
                    h.too_big = true;
                }
                settle(&mut format, &mut sample, saved_format, shared);
                set_status(shared, Status::Done);
                return Ok(());
            }
            let read = http::poll_whole(&client, &url, offset, &etag, &modified);
            let Some(answer) = or_stop(stop, read).await else {
                return Ok(());
            };
            match answer? {
                WholePoll::NotModified => continue,
                WholePoll::Read {
                    data,
                    total,
                    rotated,
                    etag: e,
                    modified: m,
                } => {
                    (etag, modified) = (e, m);
                    if rotated {
                        // Read from its start already: put the marker in
                        // and take the bytes as the new file's.
                        offset = total - data.len() as u64;
                    }
                    (data, rotated)
                }
            }
        };
        if restarted {
            // The window keeps what it has; a line says where the file
            // started again, and reading resumes from byte 0.
            tailer = http::Tailer::default();
            ingest(
                &mut format,
                &mut sample,
                saved_format,
                shared,
                std::slice::from_ref(&rotated),
                0,
            );
            let mut sh = shared.lock();
            sh.rotations += 1;
            if ranges {
                offset = 0;
            }
            if let Some(h) = sh.http.as_mut() {
                // Nothing older than the new file's first byte.
                h.oldest = 0;
            }
        }
        offset += bytes.len() as u64;
        let lines = tailer.push(&bytes);
        ingest(
            &mut format,
            &mut sample,
            saved_format,
            shared,
            &lines,
            bytes.len() as u64,
        );
        if let Some(h) = shared.lock().http.as_mut() {
            h.size = offset;
        }
        wake();
    }
}

/// The lines before the oldest one an HTTP source's window holds (§22):
/// the range that ends at the oldest byte held, read into records with
/// the tab's parser and put in front in the file's own order. Returns how
/// many records were added.
async fn older_http(
    url: &str,
    file: &str,
    shared: Arc<Mutex<Shared>>,
    max_lines: usize,
    stop: &AtomicBool,
) -> Result<usize, String> {
    let (oldest, ranges, format) = {
        let sh = shared.lock();
        let (oldest, ranges) = sh.http.as_ref().map_or((0, true), |h| (h.oldest, h.ranges));
        (oldest, ranges, sh.format)
    };
    if oldest == 0 {
        return Ok(0);
    }
    let target = crate::http::file_url(url, file)?;
    let client = crate::http::client()?;
    // The tab closing, or reading another file, drops the request.
    let read = async {
        if ranges {
            crate::http::read_older(&client, &target, oldest, max_lines).await
        } else {
            crate::http::read_older_whole(&client, &target, oldest, max_lines).await
        }
    };
    let Some(older) = or_stop(stop, read).await else {
        return Ok(0);
    };
    let older = older?;
    // Parsed apart from the window, so continuation lines fold and
    // trailers attach among the older lines themselves.
    let mut scratch = Shared::default();
    for line in &older.lines {
        scratch.push_line(format, line);
    }
    let added = scratch.records.len();
    let mut sh = shared.lock();
    // A file that started again while this was read has nothing older,
    // and a window given to another file is not this read's to change.
    if stop.load(Ordering::Relaxed) || sh.http.as_ref().map(|h| h.oldest) != Some(oldest) {
        return Ok(0);
    }
    sh.heal_seam(format, &mut scratch.records);
    sh.prepend_in_order(scratch.records);
    sh.bytes += oldest.saturating_sub(older.start);
    if let Some(h) = sh.http.as_mut() {
        h.oldest = older.start;
    }
    Ok(added)
}

/// Follow one Elasticsearch or OpenSearch index pattern
/// (docs/tools/elk.md §5): the newest History Lines of the last 24 hours,
/// then a poll each interval for what arrived since.
// The same nine every source's starter takes, and the time field.
#[allow(clippy::too_many_arguments)]
fn start_elastic(
    services: &Services,
    conn_id: &str,
    index: &str,
    query: &str,
    time_field: &str,
    follow_secs: u32,
    tail_lines: u32,
    shared: Arc<Mutex<Shared>>,
    stop: Arc<AtomicBool>,
    wake: Arc<dyn Fn() + Send + Sync>,
) {
    // The profile, the environment's variables and the vault are read on
    // this thread, so a locked vault is a sentence in the tab at once -
    // and so is a query that cannot be sent.
    let ready = crate::elastic::config(services, conn_id).and_then(|config| {
        crate::elastic::Search::new(index, query, time_field, tail_lines)
            .map(|search| (config, search))
            .map_err(|e| e.sentence(services, index))
    });
    let (config, search) = match ready {
        Ok(ready) => ready,
        Err(e) => {
            set_status(&shared, Status::Failed(e));
            wake();
            return;
        }
    };
    let words = services.clone();
    services.runtime.spawn(async move {
        // The client is built here, on the runtime: making it reads the
        // profile's CA file, which must not hold the window.
        let out = match hs_core::elastic::Elastic::new(config) {
            Ok(client) => {
                follow_elastic(&client, &search, follow_secs, &shared, &stop, &wake).await
            }
            Err(e) => Err(crate::elastic::Failure::Said(e)),
        };
        if let Err(e) = out {
            // Under the window's lock: a tab that stopped has given the
            // window to another read, and this is not its failure.
            let mut sh = shared.lock();
            if !stop.load(Ordering::Relaxed) {
                sh.status = Status::Failed(e.sentence(&words, &search.index));
                sh.version += 1;
            }
        }
        wake();
    });
}

/// The first read and then the poll, for a client and a search already
/// resolved. `Ok` is a source that ended or was stopped; `Err` is what
/// the tab's error state says.
///
/// Every read is raced against the tab's stop flag, so the request in
/// flight is dropped with it and an answer that comes back afterwards is
/// not fed; every write into the window looks at the flag again under the
/// window's own lock, because the tab sets it before it gives the window
/// to another read.
pub async fn follow_elastic(
    client: &hs_core::elastic::Elastic,
    search: &crate::elastic::Search,
    follow_secs: u32,
    shared: &Mutex<Shared>,
    stop: &AtomicBool,
    wake: &Arc<dyn Fn() + Send + Sync>,
) -> Result<(), crate::elastic::Failure> {
    // Feed a read's records and change what the window says of the
    // source, in one hold of its lock. `false` when the tab has stopped.
    let feed = |records: Vec<Record>, tell: &mut dyn FnMut(&mut Shared)| {
        let mut sh = shared.lock();
        if stop.load(Ordering::Relaxed) {
            return false;
        }
        for rec in records {
            sh.push_service_record(rec);
        }
        tell(&mut sh);
        sh.version += 1;
        true
    };
    if !feed(Vec::new(), &mut |sh| sh.status = Status::Reading) {
        return Ok(());
    }
    wake();
    let now = Utc::now().timestamp_millis();
    let first = crate::elastic::Tail::first(client, search, now);
    let Some(first) = or_stop(stop, first).await else {
        return Ok(());
    };
    let (mut tail, read) = first?;
    let fed = feed(read.records, &mut |sh| {
        sh.elastic = Some(ElasticInfo {
            first_from: tail.first_from,
            partial: read.partial.clone(),
            shortened: read.shortened,
            ..Default::default()
        });
        sh.status = if follow_secs == 0 {
            Status::Done
        } else {
            Status::Following
        };
    });
    if !fed || follow_secs == 0 {
        return Ok(());
    }
    wake();
    loop {
        let pause = tokio::time::sleep(Duration::from_secs(u64::from(follow_secs.max(1))));
        if or_stop(stop, pause).await.is_none() {
            return Ok(());
        }
        // One interval reads so many pages at most (10,000 documents):
        // when that is not the end of what arrived, the tab says it is
        // behind and the next interval goes on from there.
        let (mut behind, mut partial) = (true, None);
        let (mut shortened, mut passed_over) = (false, false);
        for _ in 0..crate::elastic::MAX_PAGES {
            let now = Utc::now().timestamp_millis();
            let Some(read) = or_stop(stop, tail.poll(client, search, now)).await else {
                return Ok(());
            };
            let read = read?;
            partial = partial.or(read.partial);
            shortened |= read.shortened;
            passed_over |= read.passed_over;
            let arrived = !read.records.is_empty();
            if !feed(read.records, &mut |_| {}) {
                return Ok(());
            }
            if arrived {
                wake();
            }
            if !read.more {
                behind = false;
                break;
            }
        }
        let told = feed(Vec::new(), &mut |sh| {
            if let Some(info) = sh.elastic.as_mut() {
                // A read that ended whole takes the note away; one that
                // has not ended yet only adds to it.
                if partial.is_some() || !behind {
                    info.partial = partial.clone();
                }
                info.behind = behind;
                info.shortened = shortened;
                info.passed_over |= passed_over;
            }
        });
        if !told {
            return Ok(());
        }
        wake();
    }
}

/// The page before the oldest document an Elasticsearch source's window
/// holds (docs/tools/elk.md §5), put in front of it. Returns how many
/// records were added.
pub async fn older_elastic(
    client: &Arc<hs_core::elastic::Elastic>,
    search: &crate::elastic::Search,
    shared: &Mutex<Shared>,
    stop: &AtomicBool,
) -> Result<usize, crate::elastic::Failure> {
    use crate::elastic::OlderFrom;
    let (from, held, pit) = {
        let sh = shared.lock();
        // The first read has not answered yet.
        let Some(info) = sh.elastic.as_ref() else {
            return Ok(0);
        };
        let oldest = sh
            .records
            .iter()
            .filter_map(|r| r.ts)
            .map(|t| t.timestamp_millis())
            .min();
        match oldest {
            // The documents held of the oldest millisecond are passed by
            // their number, and dropped by `_index` and `_id` should the
            // server give them again; the rest of it is read, then what
            // is before it.
            Some(at) => {
                let held: HashSet<(String, String)> = sh
                    .records
                    .iter()
                    .filter(|r| r.ts.map(|t| t.timestamp_millis()) == Some(at))
                    .filter_map(crate::elastic::key_of)
                    .collect();
                (OlderFrom::Oldest(at), held, info.pit)
            }
            // Nothing held: the first read found nothing in its window,
            // and the page before it ends where that window started.
            None => (OlderFrom::Before(info.first_from), HashSet::new(), info.pit),
        }
    };
    let read = crate::elastic::older(client, search, from, &held, pit);
    let Some(page) = or_stop(stop, read).await else {
        return Ok(0);
    };
    let page = page?;
    let added = page.records.len();
    let mut sh = shared.lock();
    // A window given to another read is not this one's to change.
    if stop.load(Ordering::Relaxed) {
        return Ok(0);
    }
    sh.prepend(page.records);
    if let Some(info) = sh.elastic.as_mut() {
        info.pit = Some(page.pit);
        if page.partial.is_some() {
            info.partial = page.partial;
        }
        info.passed_over |= page.passed_over;
    }
    sh.version += 1;
    Ok(added)
}

/// Follow one pod's log through the Kubernetes API.
///
/// The same shape as an SSH tail - a saved connection profile, a
/// stream, lines fed in as they arrive - and for the same reason this
/// crate already depends on `hs-ssh`: a *driver* library is not another
/// tool, so ADR-004 is satisfied and the Logs activity stays the one
/// place logs are read.
///
/// A pod's log ends when the pod does, and that is not a failure: the
/// stream simply stops, which is `Done` rather than an error nobody can
/// act on.
#[allow(clippy::too_many_arguments)]
fn start_pod(
    services: &Services,
    conn_id: &str,
    namespace: String,
    pod: String,
    container: String,
    saved_format: Format,
    tail_lines: u32,
    shared: Arc<Mutex<Shared>>,
    stop: Arc<AtomicBool>,
    wake: Arc<dyn Fn() + Send + Sync>,
) {
    let profile = services.connections.read().by_id(conn_id).cloned();
    let Some(profile) = profile else {
        set_status(&shared, Status::Failed(services.t("logs-no-profile")));
        wake();
        return;
    };
    let fields = hs_container::ContainerFields::from_table(&profile.fields);
    services.runtime.spawn(async move {
        use futures_util::{AsyncBufReadExt, StreamExt};
        let client = match hs_container::k8s::connect(&fields).await {
            Ok(c) => c,
            Err(e) => {
                set_status(&shared, Status::Failed(e.to_string()));
                wake();
                return;
            }
        };
        let stream = hs_container::k8s::log_stream(
            &client,
            &namespace,
            &pod,
            &container,
            tail_lines as i64,
            true,
        )
        .await;
        let stream = match stream {
            Ok(s) => s,
            Err(e) => {
                set_status(&shared, Status::Failed(e.to_string()));
                wake();
                return;
            }
        };
        set_status(&shared, Status::Following);
        wake();
        let mut lines = stream.lines();
        let mut format: Option<Format> = None;
        let mut sample: Vec<String> = Vec::new();
        loop {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            // A timeout rather than a bare await: a quiet pod would
            // otherwise hold this task past a Stop the user has already
            // pressed, and the tab would keep saying "Following".
            let next = tokio::time::timeout(Duration::from_millis(250), lines.next()).await;
            let line = match next {
                Err(_) => continue,
                Ok(None) => break,
                Ok(Some(Err(e))) => {
                    set_status(&shared, Status::Failed(e.to_string()));
                    wake();
                    return;
                }
                Ok(Some(Ok(l))) => l,
            };
            let bytes = line.len() as u64 + 1;
            ingest(
                &mut format,
                &mut sample,
                saved_format,
                &shared,
                &[line],
                bytes,
            );
            wake();
        }
        settle(&mut format, &mut sample, saved_format, &shared);
        if !stop.load(Ordering::Relaxed) {
            set_status(&shared, Status::Done);
        }
        wake();
    });
}

#[allow(clippy::too_many_arguments)]
fn start_remote(
    services: &Services,
    conn_id: &str,
    command: String,
    stdin_secret: Option<&str>,
    saved_format: Format,
    shared: Arc<Mutex<Shared>>,
    stop: Arc<AtomicBool>,
    wake: Arc<dyn Fn() + Send + Sync>,
) {
    // A sudo password (FEAT-0177), read from the vault before the task
    // starts and written to the command's input, never into its line.
    let input = match stdin_secret.map(|r| {
        hs_core::secrets::SecretRef::parse(r)
            .ok_or(hs_core::secrets::SecretError::NotFound(r.to_string()))
            .and_then(|r| services.secrets.get(&r))
    }) {
        None => None,
        Some(Ok(v)) => Some(v),
        Some(Err(hs_core::secrets::SecretError::Locked)) => {
            set_status(&shared, Status::Failed(services.t("logs-vault-locked")));
            wake();
            return;
        }
        Some(Err(e)) => {
            set_status(&shared, Status::Failed(e.to_string()));
            wake();
            return;
        }
    };
    let profile = services.connections.read().by_id(conn_id).cloned();
    let Some(profile) = profile else {
        set_status(&shared, Status::Failed(services.t("logs-no-profile")));
        wake();
        return;
    };
    let fields = SshFields::from_table(&profile.fields);
    let cfg = match config_from_fields(&fields, services.secrets.as_ref()) {
        Ok(c) => c,
        Err(e) => {
            let msg = match e {
                ConfigError::VaultLocked => services.t("logs-vault-locked"),
                ConfigError::NoPassword => services.t("logs-no-password"),
                ConfigError::Secret(e) => e,
            };
            set_status(&shared, Status::Failed(msg));
            wake();
            return;
        }
    };
    let known_hosts = Arc::new(KnownHosts::load(&services.paths.known_hosts_file()));
    let unknown_host = services.t("logs-unknown-host");
    services.runtime.spawn(async move {
        // No host-key prompt here: the host must already be trusted (open
        // it once in the SSH activity), which is what a log viewer that
        // may start at launch with a saved source should expect.
        let client = match SshClient::connect(cfg, known_hosts, None).await {
            Ok(c) => c,
            Err(hs_ssh::SshError::HostKeyRejected { .. }) => {
                set_status(&shared, Status::Failed(unknown_host));
                wake();
                return;
            }
            Err(e) => {
                set_status(&shared, Status::Failed(e.to_string()));
                wake();
                return;
            }
        };
        let line = input.as_ref().map(|s| {
            use secrecy::ExposeSecret;
            s.expose_secret().as_bytes()
        });
        let mut stream = match client.exec_with_input(&command, line).await {
            Ok(s) => s,
            Err(e) => {
                set_status(&shared, Status::Failed(e.to_string()));
                wake();
                return;
            }
        };
        set_status(&shared, Status::Following);
        wake();
        let mut split = LineSplitter::default();
        let mut err_split = LineSplitter::default();
        let mut format: Option<Format> = None;
        let mut sample: Vec<String> = Vec::new();
        loop {
            if stop.load(Ordering::Relaxed) {
                stream.stop();
                break;
            }
            let chunk = tokio::select! {
                c = stream.next() => c,
                _ = tokio::time::sleep(Duration::from_millis(250)) => continue,
            };
            match chunk {
                Some(ExecChunk::Stdout(bytes)) => {
                    let lines = split.push(&bytes);
                    ingest(
                        &mut format,
                        &mut sample,
                        saved_format,
                        &shared,
                        &lines,
                        bytes.len() as u64,
                    );
                    wake();
                }
                Some(ExecChunk::Stderr(bytes)) => {
                    let lines = err_split.push(&bytes);
                    if !lines.is_empty() {
                        let mut sh = shared.lock();
                        sh.stderr.extend(lines);
                        sh.version += 1;
                        wake();
                    }
                }
                other => {
                    let code = match other {
                        Some(ExecChunk::Exit(c)) => c,
                        _ => 0,
                    };
                    if let Some(rest) = split.flush() {
                        ingest(&mut format, &mut sample, saved_format, &shared, &[rest], 0);
                    }
                    settle(&mut format, &mut sample, saved_format, &shared);
                    if !stop.load(Ordering::Relaxed) {
                        let stderr_tail = shared.lock().stderr.last().cloned();
                        set_status(
                            &shared,
                            match (code, stderr_tail) {
                                (0, _) => Status::Done,
                                (c, Some(e)) => Status::Failed(format!("exit {c}: {e}")),
                                (c, None) => Status::Failed(format!("exit {c}")),
                            },
                        );
                    }
                    wake();
                    break;
                }
            }
        }
        client.disconnect().await;
    });
}

#[cfg(test)]
mod colour_tests {
    use super::*;

    /// The escapes have to come off **before** the parser reads the
    /// line, not on the way to the screen: they sit between the
    /// timestamp and the level, so a coloured line that still carries
    /// them is an unparsed line as well as an unreadable one.
    #[test]
    fn a_coloured_line_is_parsed_and_stored_clean() {
        let mut sh = Shared::default();
        sh.push_line(
            Format::Logfmt,
            "\u{1b}[90m2026-10-23T10:28:11Z\u{1b}[0m \u{1b}[32mlevel=info\u{1b}[0m \
             msg=\"starting HTTPS server\"",
        );
        let rec = sh.records.last().expect("one record");
        assert!(
            !rec.raw.contains('\u{1b}'),
            "no escape survives into a record: {:?}",
            rec.raw
        );
        assert!(
            rec.raw.starts_with("2026-10-23T10:28:11Z"),
            "the line begins with its timestamp again: {:?}",
            rec.raw
        );
        assert_eq!(
            rec.level,
            Some(parse::Level::Info),
            "and the level behind the colour code is read"
        );
    }

    /// Detection reads what the records will hold. A JSON line behind a
    /// colour code does not start with `{`, so a sample left coloured
    /// would be detected as plain and every field lost.
    #[test]
    fn a_coloured_sample_still_detects_its_format() {
        let sample = vec![
            "\u{1b}[2m{\"ts\":\"2026-10-23T10:28:11Z\",\"level\":\"info\",\"msg\":\"a\"}\u{1b}[0m"
                .to_string(),
            "\u{1b}[2m{\"ts\":\"2026-10-23T10:28:12Z\",\"level\":\"warn\",\"msg\":\"b\"}\u{1b}[0m"
                .to_string(),
        ];
        assert_eq!(pick_format(Format::Auto, &sample), Format::Json);
    }
}

#[cfg(test)]
mod open_error_tests {
    use super::explain_open;
    use std::io::{Error, ErrorKind};
    use std::path::Path;

    /// The bare "Access is denied. (os error 5)" a database log gives on
    /// Windows says nothing about what to do; the remedy has to be in
    /// the message, because this is the one error a reader cannot
    /// diagnose from the log tool (owner's report, 2026-10-24).
    #[test]
    fn a_refused_log_file_says_how_to_get_at_it() {
        let e = Error::new(
            ErrorKind::PermissionDenied,
            "Access is denied. (os error 5)",
        );
        let msg = explain_open(Path::new(r"C:\ProgramData\MySQL\data\host.err"), &e);
        assert!(msg.contains("host.err"), "the path is named: {msg}");
        assert!(
            msg.contains("Access is denied"),
            "the real error is kept: {msg}"
        );
        assert!(msg.contains("Read"), "it says to grant Read: {msg}");
        assert!(msg.contains("administrator"), "and the other way: {msg}");
        assert!(msg.contains("Command"), "and the way round it: {msg}");
    }

    #[test]
    fn a_missing_log_file_asks_whether_the_server_writes_one() {
        let e = Error::new(
            ErrorKind::NotFound,
            "The system cannot find the file specified.",
        );
        let msg = explain_open(Path::new("/var/log/nope.log"), &e);
        assert!(msg.contains("nope.log"));
        assert!(msg.contains("stdout"), "it names the likely reason: {msg}");
    }

    /// Any other error is passed through unchanged: inventing advice for
    /// an error we have not seen would be worse than the error.
    #[test]
    fn an_unrecognised_error_is_left_alone() {
        let e = Error::other("disk on fire");
        let msg = explain_open(Path::new("/var/log/a.log"), &e);
        assert_eq!(msg, "/var/log/a.log: disk on fire");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// BUG-0213: a file is split in one pass; moving the rest of it for
    /// each line kept a 64 MB one from opening at all.
    #[test]
    fn a_large_chunk_is_split_in_one_pass() {
        let mut chunk =
            "a line of a log file, some eighty characters long as they are, with its end\n"
                .repeat(150_000);
        chunk.push_str("unfinished");
        let started = std::time::Instant::now();
        let mut s = LineSplitter::default();
        assert_eq!(s.push(chunk.as_bytes()).len(), 150_000);
        assert!(started.elapsed().as_secs() < 5, "{:?}", started.elapsed());
        assert_eq!(s.pending(), b"unfinished");
        assert_eq!(s.push(b" no more\r\n\nx"), ["unfinished no more", ""]);
        assert_eq!(s.flush().as_deref(), Some("x"));
    }

    /// BUG-0213: the mark of what has been looked at moves on after the
    /// window is full, so a line that comes then is looked at too.
    #[test]
    fn lines_after_a_full_window_are_unread() {
        let mut sh = Shared::default();
        for i in 0..WINDOW {
            sh.push_line(Format::Plain, &format!("line {i}"));
        }
        let mark = sh.read_upto();
        assert_eq!(sh.unread_from(mark), WINDOW, "nothing new");
        sh.push_line(Format::Plain, "ERROR late");
        assert_eq!(sh.records.len(), WINDOW);
        let new = &sh.records[sh.unread_from(mark)..];
        assert_eq!(new.len(), 1);
        assert!(new[0].raw.contains("late"));
        assert_eq!(sh.unread_from(0), 0, "a mark from before the window");
    }

    /// Dropping a `Runner` must **end the read** its follower is parked
    /// in, not merely ask it to stop.
    ///
    /// The follower blocks in `read` on the child's pipe and looks at
    /// the stop flag again only when a line arrives, which for a quiet
    /// source is never: before the child was killed on drop, a
    /// `docker logs --follow` on an idle container outlived its tab and
    /// then held the whole process open at exit. The read ending is the
    /// observable form of the fix, so that is what is asserted - with a
    /// timeout, because the failure mode is a hang and a hung test
    /// tells nobody anything.
    #[test]
    fn dropping_a_runner_ends_the_read_its_follower_is_parked_in() {
        use std::io::Read;
        use std::process::Stdio;

        // A child that lives a while and writes nothing: exactly the
        // shape a follower waits on for ever.
        let mut cmd = if cfg!(windows) {
            let mut c = hs_core::paths::background_command("cmd");
            c.args(["/C", "ping -n 60 127.0.0.1 >nul"]);
            c
        } else {
            let mut c = hs_core::paths::background_command("sh");
            c.args(["-c", "sleep 60"]);
            c
        };
        let mut child = cmd
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .stdin(Stdio::null())
            .spawn()
            .expect("spawn");
        let mut out = child.stdout.take().expect("piped");
        let runner = Runner {
            stop: Arc::new(AtomicBool::new(false)),
            child: Arc::new(Mutex::new(Some(child))),
            children: Vec::new(),
        };
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut buf = [0u8; 64];
            let n = out.read(&mut buf).unwrap_or(0);
            let _ = tx.send(n);
        });
        // Parked by now, with nothing coming.
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert!(
            rx.try_recv().is_err(),
            "the child was supposed to say nothing"
        );
        drop(runner);
        let n = rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("the read never ended: the follower would hold the process open");
        assert_eq!(n, 0, "the pipe should be at end of file");
    }

    /// An Event Log Windows will not read (one that does not exist, or
    /// Security for a user who is not an administrator) must end with
    /// Windows' reason on stderr, which the tab shows - not follow an
    /// empty log for ever (BUG-0148).
    #[cfg(windows)]
    #[test]
    fn an_event_log_that_cannot_be_read_says_why() {
        let shared = Arc::new(Mutex::new(Shared::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let slot: Arc<Mutex<Option<std::process::Child>>> = Arc::new(Mutex::new(None));
        let (tx, rx) = std::sync::mpsc::channel();
        {
            let shared = shared.clone();
            let stop = stop.clone();
            let slot = slot.clone();
            std::thread::spawn(move || {
                let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(|| {});
                let command = crate::parse::eventlog_command("HyperStack No Such Log", 10);
                run_local_command(&command, Format::Auto, &shared, &stop, &wake, &slot);
                let _ = tx.send(());
            });
        }
        let ended = rx.recv_timeout(Duration::from_secs(60)).is_ok();
        stop.store(true, Ordering::Relaxed);
        // A follower still running is ended, so a failure leaves no
        // PowerShell behind.
        if let Some(c) = slot.lock().take() {
            hs_core::paths::kill_tree(c);
        }
        assert!(ended, "the follower kept following a log it cannot read");
        let sh = shared.lock();
        assert!(sh.records.is_empty());
        let said = sh.stderr.join(" ");
        assert!(
            said.contains("HyperStack No Such Log"),
            "stderr should carry Windows' reason, got {said:?}"
        );
    }

    /// At exit the kill is made in place: when `end_child(.., true)`
    /// returns the child has been waited for, so nothing is left for a
    /// thread the exit would cut off (BUG-0087).
    #[test]
    fn at_exit_the_child_is_gone_when_the_call_returns() {
        let mut cmd = if cfg!(windows) {
            let mut c = hs_core::paths::background_command("cmd");
            c.args(["/C", "ping -n 60 127.0.0.1 >nul"]);
            c
        } else {
            let mut c = hs_core::paths::background_command("sh");
            c.args(["-c", "sleep 60"]);
            c
        };
        let child = cmd
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .stdin(std::process::Stdio::null())
            .spawn()
            .expect("spawn");
        let pid = child.id();
        end_child(child, true);
        assert!(!alive(pid), "process {pid} outlived the call");
    }

    /// Whether a process with this id is running.
    fn alive(pid: u32) -> bool {
        if cfg!(windows) {
            let out = hs_core::paths::background_command("tasklist")
                .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
                .output()
                .expect("tasklist");
            String::from_utf8_lossy(&out.stdout).contains(&format!("\"{pid}\""))
        } else {
            hs_core::paths::background_command("kill")
                .args(["-0", &pid.to_string()])
                .status()
                .is_ok_and(|s| s.success())
        }
    }

    use std::io::Write;

    #[test]
    fn splitter_holds_back_a_partial_line_and_strips_cr() {
        let mut s = LineSplitter::default();
        assert_eq!(s.push(b"a\r\nb\nc"), vec!["a", "b"]);
        assert_eq!(s.push(b"d\n"), vec!["cd"]);
        assert_eq!(s.flush(), None);
        s.push(b"tail");
        assert_eq!(s.flush().as_deref(), Some("tail"));
    }

    #[test]
    fn follower_reads_appends_and_notices_truncation_and_rotation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app.log");
        std::fs::write(&path, "one\ntwo\n").unwrap();
        let mut f = FileFollower::new(&path);
        let (lines, cut) = f.open().unwrap();
        assert_eq!(lines, vec!["one", "two"]);
        assert!(!cut);
        assert_eq!(f.poll().unwrap(), Vec::<String>::new());
        // Append, including a line without a newline that is completed later.
        let mut h = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        h.write_all(b"three\nfou").unwrap();
        drop(h);
        assert_eq!(f.poll().unwrap(), vec!["three", "fou"]);
        let mut h = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        h.write_all(b"r\nfive\n").unwrap();
        drop(h);
        assert_eq!(f.poll().unwrap(), vec!["r", "five"]);
        // Truncation (copytruncate): the file shrinks, reading starts over.
        std::fs::write(&path, "fresh\n").unwrap();
        assert_eq!(f.poll().unwrap(), vec!["fresh"]);
        assert_eq!(f.rotations, 1);
        // Rename + create (logrotate): a new file at the same path.
        let rotated = dir.path().join("app.log.1");
        std::fs::rename(&path, &rotated).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        std::fs::write(&path, "newfile\nmore\n").unwrap();
        let after = f.poll().unwrap();
        assert!(
            after.ends_with(&["newfile".to_string(), "more".to_string()]),
            "{after:?}"
        );
        assert!(f.rotations >= 1);
        // The file vanishing for a moment is not an error.
        std::fs::remove_file(&path).unwrap();
        assert_eq!(f.poll().unwrap(), Vec::<String>::new());
    }

    #[test]
    fn records_window_is_bounded_and_continuations_glue() {
        let mut sh = Shared::default();
        sh.push_line(Format::Plain, "2026-10-22 14:32:01 ERROR boom");
        sh.push_line(
            Format::Plain,
            "    at com.shop.OrderSvc.charge(OrderSvc.java:212)",
        );
        sh.push_line(Format::Plain, "2026-10-22 14:32:02 INFO ok");
        assert_eq!(sh.records.len(), 2);
        assert!(sh.records[0].raw.contains("OrderSvc.java:212"));
        assert_eq!(sh.records[1].line, 3);
        for i in 0..(WINDOW + 10) {
            sh.push_line(Format::Plain, &format!("line {i}"));
        }
        assert_eq!(sh.records.len(), WINDOW);
        assert_eq!(sh.dropped, 12);
    }

    /// A load-older page goes before the window, oldest first, and the
    /// whole window is renumbered so the line column reads in order; the
    /// mapping is what the screen uses to move its bookmarks.
    #[test]
    fn older_lines_go_before_the_window_and_every_line_is_renumbered() {
        let mut sh = Shared::default();
        sh.push_line(Format::Plain, "one");
        sh.push_line(Format::Plain, "two");
        let at = |s| chrono::DateTime::<chrono::Utc>::from_timestamp(s, 0);
        sh.records[0].ts = at(100);
        sh.records[1].ts = at(200);
        let mut zero = parse::parse(Format::Plain, 0, "zero");
        zero.ts = at(50);
        sh.prepend(vec![zero]);
        assert_eq!(
            sh.records
                .iter()
                .map(|r| r.raw.as_str())
                .collect::<Vec<_>>(),
            ["zero", "one", "two"]
        );
        assert_eq!(
            sh.records.iter().map(|r| r.line).collect::<Vec<_>>(),
            [1, 2, 3]
        );
        assert_eq!(sh.renumber, vec![(1, 2), (2, 3)]);
        assert_eq!(sh.lines, 3, "the next line continues after the window");
    }

    /// An empty page changes nothing, and the bookmarks keep their lines.
    #[test]
    fn an_empty_page_changes_nothing() {
        let mut sh = Shared::default();
        sh.push_line(Format::Plain, "one");
        sh.prepend(Vec::new());
        assert_eq!(sh.records.len(), 1);
        assert_eq!(sh.records[0].line, 1);
        assert!(sh.renumber.is_empty());
    }

    /// The layout the HTTP source was designed against (§22): each record
    /// is a Spring Boot line, a line break and a JSON object with no line
    /// break after it, so the next record's time runs straight on from
    /// the closing brace.
    const SPRING_WITH_TRAILERS: [&str; 4] = [
        "2026-12-02T16:11:16.246+08:00  WARN 429685 --- [nio-8001-exec-4] o.s.a.Converter : Could not convert",
        r#"{"app_name": "orders", "app_version": "4.0.0", "hostname": "app-01"}2026-12-02T16:11:16.426+08:00 ERROR 429685 --- [nio-8001-exec-5] o.s.a.Handler : Refused"#,
        "\tat com.example.Handler.handle(Handler.java:42)",
        r#"{"app_name": "orders", "app_version": "4.0.0", "hostname": "app-02", "attempt": 3}"#,
    ];

    #[test]
    fn a_json_trailer_gives_its_keys_to_the_record_before_it() {
        let lines: Vec<String> = SPRING_WITH_TRAILERS.iter().map(|l| l.to_string()).collect();
        // Most of its lines start with `{`, and it is still not JSON lines.
        let format = pick_format(Format::Auto, &lines);
        assert_eq!(format, Format::Plain);
        let mut sh = Shared::default();
        for l in &lines {
            sh.push_line(format, l);
        }
        // Two records, not four: the trailers are not records.
        assert_eq!(sh.records.len(), 2);
        let (one, two) = (&sh.records[0], &sh.records[1]);
        assert_eq!(one.level, Some(parse::Level::Warn));
        assert_eq!(
            one.ts.map(|t| t.to_rfc3339()).as_deref(),
            Some("2026-12-02T08:11:16.246+00:00")
        );
        assert_eq!(one.field("app_name"), Some("orders"));
        assert_eq!(one.field("hostname"), Some("app-01"));
        // The second record starts after the brace: its own time and
        // level, its stack frame folded in, and the last line's object -
        // which nothing follows - as its trailer.
        assert_eq!(two.level, Some(parse::Level::Error));
        assert_eq!(
            two.ts.map(|t| t.to_rfc3339()).as_deref(),
            Some("2026-12-02T08:11:16.426+00:00")
        );
        assert!(two.message.contains("Refused"));
        assert!(two.raw.contains("Handler.java:42"));
        assert_eq!(two.field("hostname"), Some("app-02"));
        assert_eq!(two.field("attempt"), Some("3"));
        // The text keeps every line the file has.
        assert!(one.raw.ends_with(r#""hostname": "app-01"}"#));
        assert_eq!(sh.lines, 4);
        assert_eq!((one.line, two.line), (1, 2));
    }

    #[test]
    fn a_file_of_json_lines_is_left_alone() {
        let lines: Vec<String> = [
            r#"{"ts": "2026-12-02T08:11:16Z", "level": "warn", "msg": "one"}"#,
            r#"{"ts": "2026-12-02T08:11:17Z", "level": "error", "msg": "two"}"#,
        ]
        .iter()
        .map(|l| l.to_string())
        .collect();
        let format = pick_format(Format::Auto, &lines);
        assert_eq!(format, Format::Json);
        let mut sh = Shared::default();
        for l in &lines {
            sh.push_line(format, l);
        }
        assert_eq!(sh.records.len(), 2);
        assert_eq!(sh.records[1].message, "two");
        assert_eq!(sh.records[0].field("msg"), Some("one"));
    }

    #[test]
    fn an_object_with_nothing_before_it_is_a_record_of_its_own() {
        let mut sh = Shared::default();
        // The tail of a file can start on a trailer: there is no record
        // above to give its fields to.
        sh.push_line(
            Format::Plain,
            r#"{"hostname": "app-01"}2026-12-02T16:11:16.426+08:00  INFO started"#,
        );
        assert_eq!(sh.records.len(), 2);
        assert_eq!(sh.records[0].raw, r#"{"hostname": "app-01"}"#);
        assert_eq!(sh.records[1].level, Some(parse::Level::Info));
        // A brace that opens no whole object is ordinary text.
        sh.push_line(Format::Plain, "{not json} 2026-12-02 plain text");
        assert_eq!(sh.records.len(), 3);
        assert_eq!(parse::leading_object(r#"{"a": "}"}tail"#), Some(10));
        assert_eq!(parse::leading_object(r#"{"a": {"b": 1}}"#), Some(15));
        assert_eq!(parse::leading_object(r#"{"a": 1"#), None);
        assert_eq!(parse::leading_object("plain"), None);
    }

    /// Older lines of a file go in front in the file's own order: a line
    /// without a time stays where the file has it (a Grafana page is
    /// sorted by time instead).
    #[test]
    fn older_file_lines_keep_their_order() {
        let mut sh = Shared::default();
        sh.push_line(Format::Plain, "2026-12-02T16:11:18Z INFO newest");
        let mut scratch = Shared::default();
        for l in [
            "2026-12-02T16:11:16Z INFO first",
            "logback status line without a time",
            "2026-12-02T16:11:17Z INFO third",
        ] {
            scratch.push_line(Format::Plain, l);
        }
        sh.prepend_in_order(scratch.records);
        let order: Vec<&str> = sh.records.iter().map(|r| r.message.as_str()).collect();
        assert_eq!(
            order,
            vec![
                "INFO first",
                "logback status line without a time",
                "INFO third",
                "INFO newest"
            ]
        );
        let numbers: Vec<u64> = sh.records.iter().map(|r| r.line).collect();
        assert_eq!(numbers, vec![1, 2, 3, 4]);
        assert_eq!(sh.renumber, vec![(1, 4)]);
    }

    /// A read that comes back after its tab stopped is dropped: the
    /// window may hold another file by then.
    #[test]
    fn an_answer_that_arrives_after_the_stop_is_not_handed_on() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let stop = AtomicBool::new(false);
        assert_eq!(rt.block_on(or_stop(&stop, async { 7 })), Some(7));
        stop.store(true, Ordering::Relaxed);
        assert_eq!(rt.block_on(or_stop(&stop, async { 7 })), None);
    }

    /// A tail cut between a line and its trailer starts with the trailer
    /// alone. It is a record of its own, numbered apart from the line
    /// that shares its row, until Load Older reads the line it belongs
    /// to; then it is that line's fields, and no record.
    #[test]
    fn a_trailer_cut_from_its_line_goes_back_when_the_line_is_read() {
        let mut sh = Shared::default();
        sh.push_line(
            Format::Plain,
            r#"{"order": 7}2026-12-02T16:11:18Z INFO newest"#,
        );
        let numbers: Vec<u64> = sh.records.iter().map(|r| r.line).collect();
        assert_eq!(numbers, vec![1, 2]);
        let mut scratch = Shared::default();
        scratch.push_line(Format::Plain, "2026-12-02T16:11:17Z INFO older");
        sh.heal_seam(Format::Plain, &mut scratch.records);
        sh.prepend_in_order(scratch.records);
        let order: Vec<&str> = sh.records.iter().map(|r| r.message.as_str()).collect();
        assert_eq!(order, vec!["INFO older", "INFO newest"]);
        assert!(
            sh.records[0]
                .fields
                .iter()
                .any(|(k, v)| k == "order" && v == "7")
        );
        // A window that starts with an ordinary line is left alone.
        let mut scratch = Shared::default();
        scratch.push_line(Format::Plain, "2026-12-02T16:11:16Z INFO oldest");
        sh.heal_seam(Format::Plain, &mut scratch.records);
        assert_eq!(sh.records.len(), 2);
    }
}

#[cfg(test)]
mod merge_tests {
    use super::*;

    fn rec(secs: Option<i64>, msg: &str) -> Record {
        Record {
            line: 1,
            raw: msg.into(),
            ts: secs.and_then(|s| chrono::DateTime::<chrono::Utc>::from_timestamp(s, 0)),
            level: None,
            message: msg.into(),
            fields: Vec::new(),
        }
    }

    #[test]
    fn merged_records_are_in_time_order() {
        let mut v = Vec::new();
        insert_by_time(&mut v, rec(Some(10), "a"));
        insert_by_time(&mut v, rec(Some(30), "c"));
        insert_by_time(&mut v, rec(Some(20), "b"));
        insert_by_time(&mut v, rec(None, "z"));
        insert_by_time(&mut v, rec(Some(25), "bc"));
        let order: Vec<&str> = v.iter().map(|r| r.message.as_str()).collect();
        assert_eq!(order, vec!["a", "b", "bc", "c", "z"]);
    }

    #[test]
    fn merged_status_follows_the_sources() {
        assert!(matches!(
            merged_status(&[Status::Done, Status::Following]),
            Status::Following
        ));
        assert!(matches!(
            merged_status(&[Status::Done, Status::Done]),
            Status::Done
        ));
        assert!(matches!(
            merged_status(&[Status::Failed("x".into()), Status::Done]),
            Status::Done
        ));
        assert!(matches!(
            merged_status(&[Status::Failed("x".into()), Status::Failed("y".into())]),
            Status::Failed(_)
        ));
    }
}
