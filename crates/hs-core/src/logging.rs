//! `tracing` setup: a daily rolling file in `logs/`, an in-memory ring buffer
//! for the Output panel, and redaction of every secret value currently known.

use std::collections::VecDeque;
use std::io::Write;
use std::sync::Arc;

use parking_lot::{Mutex, RwLock};
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

/// Values to replace with `***` in every log line.
#[derive(Clone, Default)]
pub struct Redactor {
    values: Arc<RwLock<Vec<String>>>,
    /// Another redactor whose values are replaced too: the log starts
    /// before the vault that knows the secrets does.
    also: Arc<RwLock<Option<Box<Redactor>>>>,
}

impl Redactor {
    pub fn add(&self, value: &str) {
        if value.len() >= 4 {
            let mut v = self.values.write();
            if !v.iter().any(|x| x == value) {
                // Longest first: a secret that starts with another one is
                // replaced whole, not down to its tail.
                let at = v.partition_point(|x| x.len() >= value.len());
                v.insert(at, value.to_string());
            }
        }
    }
    pub fn clear(&self) {
        self.values.write().clear();
    }
    /// Replace what `other` knows as well, now and later.
    pub fn follow(&self, other: &Redactor) {
        *self.also.write() = Some(Box::new(other.clone()));
    }
    pub fn apply(&self, text: &str) -> String {
        let out = crate::secrets::redact(text, &self.values.read());
        match self.also.read().as_ref() {
            Some(other) => other.apply(&out),
            None => out,
        }
    }
}

/// The last N log lines, for the Output dock.
#[derive(Clone, Default)]
pub struct LogBuffer {
    lines: Arc<Mutex<LogLines>>,
}

#[derive(Default)]
struct LogLines {
    lines: VecDeque<String>,
    /// Every line ever pushed, so a reader can tell which of its cached
    /// lines were trimmed off the front.
    pushed: usize,
}

impl LogBuffer {
    /// The lines, plus how many lines were ever pushed; the first line's
    /// running index is `pushed - lines.len()`.
    pub fn snapshot_counted(&self) -> (Vec<String>, usize) {
        let g = self.lines.lock();
        (g.lines.iter().cloned().collect(), g.pushed)
    }
    pub fn clear(&self) {
        self.lines.lock().lines.clear();
    }
}

struct TeeWriter {
    file: Option<tracing_appender::non_blocking::NonBlocking>,
    buffer: LogBuffer,
    redactor: Redactor,
}

impl Write for TeeWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let text = self.redactor.apply(&String::from_utf8_lossy(buf));
        if let Some(f) = &mut self.file {
            let _ = f.write_all(text.as_bytes());
        }
        let mut guard = self.buffer.lines.lock();
        let buf_lines = &mut *guard;
        for l in text.lines() {
            buf_lines.lines.push_back(l.to_string());
            buf_lines.pushed += 1;
        }
        while buf_lines.lines.len() > 5000 {
            buf_lines.lines.pop_front();
        }
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        if let Some(f) = &mut self.file {
            f.flush()?;
        }
        Ok(())
    }
}

#[derive(Clone)]
struct TeeMaker {
    file: Option<tracing_appender::non_blocking::NonBlocking>,
    buffer: LogBuffer,
    redactor: Redactor,
}

impl<'a> MakeWriter<'a> for TeeMaker {
    type Writer = TeeWriter;
    fn make_writer(&'a self) -> Self::Writer {
        TeeWriter {
            file: self.file.clone(),
            buffer: self.buffer.clone(),
            redactor: self.redactor.clone(),
        }
    }
}

type FilterHandle =
    tracing_subscriber::reload::Handle<tracing_subscriber::EnvFilter, tracing_subscriber::Registry>;

pub struct Logging {
    pub buffer: LogBuffer,
    pub redactor: Redactor,
    /// The level filter, swappable at run time (Settings → General →
    /// Behaviour → Log Level). `None` when another subscriber was
    /// installed first (tests).
    filter: Option<FilterHandle>,
    _guard: Option<tracing_appender::non_blocking::WorkerGuard>,
}

impl Logging {
    /// Write out whatever the file appender still holds.
    ///
    /// The appender writes on its own thread and its guard flushes when
    /// dropped - which at exit never happens, because the process now
    /// leaves through `std::process::exit` rather than by unwinding out
    /// of `main` (that is what stopped the tokio runtime's `Drop` from
    /// hanging the close). Dropping the guard here keeps the last lines
    /// of the log.
    pub fn flush(&mut self) {
        self._guard.take();
    }

    /// Replace the level filter: `error`, `warn`, `info`, `debug`, `trace`,
    /// or a full `EnvFilter` directive.
    pub fn set_filter(&self, filter: &str) -> bool {
        let Some(handle) = &self.filter else {
            return false;
        };
        let Ok(new) = tracing_subscriber::EnvFilter::try_new(directives(filter)) else {
            return false;
        };
        handle.reload(new).is_ok()
    }
}

/// A bare level becomes the app's directive set: that level for HyperStack's
/// own crates, and only errors from the UI and GPU libraries, whose debug
/// builds warn on every frame ("widget rect changed id between passes")
/// and would drown the Logs dock. A directive string with `=` is used as
/// written.
pub fn directives(filter: &str) -> String {
    let f = filter.trim();
    if f.is_empty() {
        return "info,egui=error,eframe=error,wgpu=error,naga=error,winit=error".into();
    }
    if f.contains('=') || f.contains(',') {
        return f.to_string();
    }
    format!("{f},egui=error,eframe=error,wgpu=error,naga=error,winit=error")
}

/// Initialise once. `logs_dir = None` keeps logs in memory only (tests, self-test).
pub fn init(logs_dir: Option<&std::path::Path>, filter: &str) -> Logging {
    let buffer = LogBuffer::default();
    let redactor = Redactor::default();
    let (file, guard) = match logs_dir {
        Some(dir) => {
            let appender = tracing_appender::rolling::daily(dir, "hyperstack.log");
            let (nb, guard) = tracing_appender::non_blocking(appender);
            (Some(nb), Some(guard))
        }
        None => (None, None),
    };
    let maker = TeeMaker {
        file,
        buffer: buffer.clone(),
        redactor: redactor.clone(),
    };
    let env_filter = tracing_subscriber::EnvFilter::try_new(directives(filter))
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(directives("info")));
    let (reloadable, handle) = tracing_subscriber::reload::Layer::new(env_filter);
    let installed = tracing_subscriber::registry()
        .with(reloadable)
        .with(
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_target(true)
                .with_writer(maker),
        )
        .try_init()
        .is_ok();
    Logging {
        buffer,
        redactor,
        filter: installed.then_some(handle),
        _guard: guard,
    }
}

/// The level a log line carries, from the `fmt` layer's layout
/// (`<time>  LEVEL target: message`). Only the app's own level column
/// counts: an uppercase level word between spaces in the head of the line.
/// A continuation line ("Caused by: ... error ...") has no level.
pub fn line_level(line: &str) -> Option<tracing::Level> {
    let end = line.char_indices().nth(48).map_or(line.len(), |(i, _)| i);
    let head = &line[..end];
    for (token, level) in [
        (" ERROR ", tracing::Level::ERROR),
        (" WARN ", tracing::Level::WARN),
        (" INFO ", tracing::Level::INFO),
        (" DEBUG ", tracing::Level::DEBUG),
        (" TRACE ", tracing::Level::TRACE),
    ] {
        if head.contains(token) {
            return Some(level);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_are_read_from_formatted_lines() {
        assert_eq!(
            line_level("2026-10-22T13:00:00.123456Z ERROR hyperstack::ui: boom"),
            Some(tracing::Level::ERROR)
        );
        assert_eq!(
            line_level("2026-10-22T13:00:00.123456Z  INFO hs_core::ai: ok"),
            Some(tracing::Level::INFO)
        );
        assert_eq!(
            line_level(
                "    at com.shop.OrderSvc.charge(OrderSvc.java:212) - a frame, no level; WARN far down"
            ),
            None
        );
        assert_eq!(
            line_level("Caused by: Access is denied. (os error 5) - error writing the file"),
            None
        );
    }

    #[test]
    fn redactor_masks_known_values() {
        let r = Redactor::default();
        r.add("hunter22");
        r.add("ab"); // too short, ignored
        assert_eq!(r.apply("password=hunter22 user=ab"), "password=*** user=ab");
        r.add("hunter22-too");
        assert_eq!(r.apply("hunter22-too, hunter22"), "***, ***");
    }

    #[test]
    fn a_redactor_that_follows_another_knows_what_it_learns_later() {
        let (log, vault) = (Redactor::default(), Redactor::default());
        log.follow(&vault);
        vault.add("hunter22");
        assert_eq!(log.apply("password=hunter22"), "password=***");
        assert_eq!(vault.apply("hunter22"), "***");
    }

    /// BUG-0197: no code told the redactor a secret, so one in a log line
    /// was written as it is. The vault does now, on a write and on a read.
    #[test]
    fn a_secret_of_the_vault_is_masked_in_the_log_file() {
        use crate::secrets::{KdfParams, SecretStore, VaultStore};
        use secrecy::SecretString;
        let tmp = tempfile::tempdir().expect("a folder");
        let path = tmp.path().join("vault.hsv");
        let master = SecretString::from("correct horse".to_string());
        let vault = VaultStore::new(&path, KdfParams::FAST);
        vault.initialize(&master).expect("a vault");
        let secret = SecretString::from("hunter22-long".to_string());
        let kept = vault.create("db password", &secret).expect("kept");
        // Another start of the app: this one only reads it.
        let again = VaultStore::new(&path, KdfParams::FAST);
        again.unlock(&master).expect("unlocked");
        again.get(&kept).expect("read");

        for (name, vault) in [("wrote.log", &vault), ("read.log", &again)] {
            let redactor = Redactor::default();
            redactor.follow(vault.redactor());
            let at = tmp.path().join(name);
            let file = std::fs::File::create(&at).expect("a log");
            let (file, guard) = tracing_appender::non_blocking(file);
            let maker = TeeMaker {
                file: Some(file),
                buffer: LogBuffer::default(),
                redactor,
            };
            maker
                .make_writer()
                .write_all(b"connect ana:hunter22-long@db failed\n")
                .expect("a line");
            drop(guard);
            let text = std::fs::read_to_string(at).expect("the log");
            assert_eq!(text, "connect ana:***@db failed\n");
            let shown = maker.buffer.snapshot_counted().0;
            assert!(!shown[0].contains("hunter22"), "the dock's list too");
        }
    }
}
