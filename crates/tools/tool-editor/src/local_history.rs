//! Earlier versions of a file, kept on save (docs/tools/editor.md,
//! FEAT-0253). A folder per file, named by a hash of its path, and in it a
//! copy per version named by its time. The copies are plain, so what may
//! hold a secret is left out before anything is written.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

use hs_core::Services;
use hs_core::logging::Redactor;
use hs_ui::dialog::DialogResult;
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::theme::Theme;
use hs_ui::tip::TipExt;
use parking_lot::Mutex;

use crate::git_view::{DiffSlot, GitResult, Pending, counts_label, diff_body, header, mode_toggle};

/// A larger file is not kept.
pub const MAX_FILE: u64 = 5 * 1024 * 1024;

const DAY: i64 = 24 * 60 * 60 * 1000;

/// Why a file has no history.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeftOut {
    Secret,
    Large,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    /// Milliseconds since 1970.
    pub at: i64,
    pub size: u64,
    file: PathBuf,
}

impl Version {
    pub fn read(&self) -> std::io::Result<Vec<u8>> {
        std::fs::read(&self.file)
    }
}

/// Where the versions are, and how many may stay.
#[derive(Clone)]
pub struct LocalHistory {
    dir: PathBuf,
    days: u32,
    max_bytes: u64,
    secrets: Redactor,
}

/// The bytes kept under a folder, once counted, and what went wrong last.
/// One lock for all of it: two saves of one file must not meet.
#[derive(Default)]
struct Held {
    bytes: Option<u64>,
    error: Option<String>,
}

static HELD: LazyLock<Mutex<HashMap<PathBuf, Held>>> = LazyLock::new(Mutex::default);

impl LocalHistory {
    pub fn new(s: &Services) -> Self {
        let st = s.settings.read();
        Self {
            dir: s.paths.root().join("local-history"),
            days: st.editor.local_history_days,
            max_bytes: u64::from(st.editor.local_history_mb) * 1024 * 1024,
            secrets: s.audit.redactor().clone(),
        }
    }

    /// The history, when it is on and `path` is not left out by its name.
    pub fn for_save(s: &Services, path: &Path) -> Option<Self> {
        (s.settings.read().editor.local_history && !secret_name(path)).then(|| Self::new(s))
    }

    /// Keep `after`, just saved to `path`, and before it `before`, which was
    /// on disk, when the newest version is not that.
    pub fn keep(&self, path: &Path, before: Option<&[u8]>, after: &[u8], now: i64) {
        let mut held = HELD.lock();
        let held = held.entry(self.dir.clone()).or_default();
        let r = self.add(path, before, after, now, held);
        held.error = r.err().map(|e| {
            tracing::warn!("local history not written: {e}");
            e.to_string()
        });
    }

    fn add(
        &self,
        path: &Path,
        before: Option<&[u8]>,
        after: &[u8],
        now: i64,
        held: &mut Held,
    ) -> std::io::Result<()> {
        let folder = self.folder(path);
        let mut at = now;
        for bytes in [before, Some(after)].into_iter().flatten() {
            if self.left_out(path, bytes).is_some() {
                continue;
            }
            let newest = list(&folder)?.into_iter().next();
            if let Some(v) = &newest {
                if v.size == bytes.len() as u64 && v.read()? == bytes {
                    continue;
                }
                at = at.max(v.at + 1);
            }
            std::fs::create_dir_all(&folder)?;
            hs_core::storage::write_atomic(&folder.join(at.to_string()), bytes)
                .map_err(std::io::Error::other)?;
            if let Some(n) = &mut held.bytes {
                *n += bytes.len() as u64;
            }
        }
        if held.bytes.is_none_or(|n| n > self.max_bytes) {
            held.bytes = Some(self.prune(now)?);
        }
        Ok(())
    }

    /// Remove what is too old, then the oldest until the rest fits. The
    /// bytes that stay.
    fn prune(&self, now: i64) -> std::io::Result<u64> {
        let mut all = Vec::new();
        for d in std::fs::read_dir(&self.dir)? {
            let d = d?.path();
            if d.is_dir() {
                all.extend(list(&d)?);
            }
        }
        all.sort_by_key(|v| v.at);
        let mut bytes: u64 = all.iter().map(|v| v.size).sum();
        let oldest = now - i64::from(self.days) * DAY;
        for v in all {
            if v.at >= oldest && bytes <= self.max_bytes {
                break;
            }
            std::fs::remove_file(&v.file)?;
            bytes -= v.size;
            if let Some(folder) = v.file.parent() {
                // Only an empty folder goes.
                let _ = std::fs::remove_dir(folder);
            }
        }
        Ok(bytes)
    }

    /// The versions of `path`, newest first, and what went wrong when the
    /// last one was to be written.
    pub fn versions(&self, path: &Path) -> std::io::Result<(Vec<Version>, Option<String>)> {
        let held = HELD.lock();
        let error = held.get(&self.dir).and_then(|h| h.error.clone());
        Ok((list(&self.folder(path))?, error))
    }

    pub fn clear(&self, path: &Path) -> std::io::Result<()> {
        let mut held = HELD.lock();
        // Counted again at the next save.
        held.remove(&self.dir);
        match std::fs::remove_dir_all(self.folder(path)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }

    pub fn left_out(&self, path: &Path, bytes: &[u8]) -> Option<LeftOut> {
        if secret_name(path) {
            return Some(LeftOut::Secret);
        }
        if bytes.len() as u64 > MAX_FILE {
            return Some(LeftOut::Large);
        }
        let text = String::from_utf8_lossy(bytes);
        let key = text
            .lines()
            .any(|l| l.contains("-----BEGIN ") && l.contains("PRIVATE KEY"));
        (key || self.secrets.apply(&text) != text).then_some(LeftOut::Secret)
    }

    fn folder(&self, path: &Path) -> PathBuf {
        let mut name = path.to_string_lossy().replace('\\', "/");
        if cfg!(windows) {
            name = name.to_lowercase();
        }
        let hash = hs_core::objstore::sigv4::sha256_hex(name.as_bytes());
        self.dir.join(&hash[..32])
    }
}

/// The versions in one file's folder, newest first. Anything not named by a
/// time (a copy that was cut short) is none.
fn list(folder: &Path) -> std::io::Result<Vec<Version>> {
    let entries = match std::fs::read_dir(folder) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut out = Vec::new();
    for e in entries {
        let e = e?;
        if let Some(at) = e.file_name().to_str().and_then(|n| n.parse().ok()) {
            out.push(Version {
                at,
                size: e.metadata()?.len(),
                file: e.path(),
            });
        }
    }
    out.sort_by_key(|v| std::cmp::Reverse(v.at));
    Ok(out)
}

/// Whether a file holds secrets by its name: an environment file, a key, a
/// key store, or one a program keeps its credentials in.
fn secret_name(path: &Path) -> bool {
    const ENDS: [&str; 14] = [
        "env", "pem", "key", "pfx", "p12", "jks", "keystore", "kdbx", "ppk", "asc", "gpg", "hsv",
        "tfvars", "tfstate",
    ];
    const NAMES: [&str; 14] = [
        ".npmrc",
        ".pypirc",
        ".netrc",
        "_netrc",
        ".pgpass",
        "pgpass.conf",
        ".my.cnf",
        ".git-credentials",
        "credentials",
        "credentials.json",
        "credentials.toml",
        ".dockercfg",
        ".htpasswd",
        "kubeconfig",
    ];
    let Some(name) = path.file_name() else {
        return false;
    };
    let name = name.to_string_lossy().to_lowercase();
    let parent = path
        .parent()
        .and_then(Path::file_name)
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    name.starts_with(".env")
        || name.starts_with("id_") && !name.contains('.')
        || NAMES.contains(&name.as_str())
        || matches!(
            parent.as_str(),
            ".ssh" | ".aws" | ".kube" | ".docker" | ".gnupg"
        )
        || name
            .rsplit_once('.')
            .is_some_and(|(_, end)| ENDS.contains(&end))
}

/// What the pane shows: the versions of one file, and the picked one beside
/// the text in the editor.
pub(crate) struct LocalPane {
    pub path: PathBuf,
    /// The document's text when the pane was opened, which it covers.
    now: Arc<String>,
    store: LocalHistory,
    off: bool,
    loading: Pending<GitResult<Loaded>>,
    loaded: Option<GitResult<Loaded>>,
    selected: Option<usize>,
    diff: Option<DiffSlot>,
    restoring: Pending<GitResult<String>>,
    clearing: Pending<GitResult<()>>,
    ask_clear: bool,
}

struct Loaded {
    versions: Vec<Version>,
    /// Why the last save was not kept.
    error: Option<String>,
    left_out: Option<LeftOut>,
    /// The one to show first. The newest is usually what is in the editor:
    /// the one before it is what one comes for.
    first: usize,
}

fn decoded(v: &Version) -> GitResult<String> {
    let bytes = v.read().map_err(|e| e.to_string())?;
    Ok(hs_editor::Buffer::from_bytes(&bytes).text())
}

impl LocalPane {
    pub fn new(path: PathBuf, text: String, s: &Services) -> Self {
        let mut pane = Self {
            path,
            now: Arc::new(text),
            store: LocalHistory::new(s),
            off: !s.settings.read().editor.local_history,
            loading: Pending::none(),
            loaded: None,
            selected: None,
            diff: None,
            restoring: Pending::none(),
            clearing: Pending::none(),
            ask_clear: false,
        };
        pane.load(s);
        pane
    }

    fn load(&mut self, s: &Services) {
        let (store, path, now) = (self.store.clone(), self.path.clone(), self.now.clone());
        self.selected = None;
        self.diff = None;
        self.loading = Pending::start(s, move || {
            let (versions, error) = store.versions(&path).map_err(|e| e.to_string())?;
            let same = match versions.first() {
                Some(v) => versions.len() > 1 && decoded(v)? == *now,
                None => false,
            };
            Ok(Loaded {
                first: usize::from(same),
                versions,
                error,
                left_out: store.left_out(&path, now.as_bytes()),
            })
        });
    }

    fn version(&self, i: usize) -> Option<&Version> {
        self.loaded.as_ref()?.as_ref().ok()?.versions.get(i)
    }

    fn select(&mut self, i: usize, s: &Services) {
        let Some(v) = self.version(i).cloned() else {
            return;
        };
        if self.selected == Some(i) {
            return;
        }
        self.selected = Some(i);
        let (now, name) = (self.now.clone(), self.path.display().to_string());
        self.diff = Some(DiffSlot::load(s, move || {
            Ok(hs_git::diff::between(&name, &decoded(&v)?, &now))
        }));
    }

    pub fn poll(&mut self, s: &Services) {
        if let Some(r) = self.loading.take() {
            self.loaded = Some(r);
            if let Some(Ok(l)) = &self.loaded {
                self.select(l.first, s);
            }
        }
        if let Some(d) = &mut self.diff {
            d.poll();
        }
    }

    /// The text to put into the editor, once Restore has read it.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        s: &Services,
        theme: &Theme,
        back: &mut bool,
        side_by_side: &mut bool,
        font_size: f32,
    ) -> Option<GitResult<String>> {
        if let Some(r) = self.clearing.take() {
            match r {
                Ok(()) => self.load(s),
                Err(e) => self.loaded = Some(Err(e)),
            }
        }
        let name = self
            .path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let counts = self.diff.as_ref().and_then(DiffSlot::counts);
        let busy = self.restoring.busy();
        let (some, picked) = (self.version(0).is_some(), self.selected.is_some());
        let mut restore = false;
        header(
            ui,
            s,
            theme,
            back,
            |ui| {
                ui.label(
                    egui::RichText::new(format!(
                        "{} {}",
                        ph::CLOCK_COUNTER_CLOCKWISE,
                        s.i18n.t_args("editor-local-history-of", &[("name", &name)])
                    ))
                    .strong(),
                );
                counts_label(ui, theme, counts);
            },
            |ui| {
                let (label, tip) = (
                    s.t("editor-local-history-restore"),
                    s.t("editor-local-history-restore-tip"),
                );
                restore = ui
                    .add_enabled(picked && !busy, |ui: &mut egui::Ui| {
                        form::button(ui, theme, ph::ARROW_COUNTER_CLOCKWISE, &label)
                    })
                    .tip(tip)
                    .clicked();
                let label = s.t("editor-local-history-clear");
                if ui
                    .add_enabled(some, |ui: &mut egui::Ui| {
                        form::button(ui, theme, ph::BROOM, &label)
                    })
                    .clicked()
                {
                    self.ask_clear = true;
                }
                mode_toggle(ui, s, side_by_side);
            },
        );
        if restore && let Some(v) = self.selected.and_then(|i| self.version(i)).cloned() {
            self.restoring = Pending::start(s, move || decoded(&v));
        }
        self.confirm(ui, s, theme, &name);
        self.body(ui, s, theme, *side_by_side, font_size);
        self.restoring.take()
    }

    fn confirm(&mut self, ui: &mut egui::Ui, s: &Services, theme: &Theme, name: &str) {
        if !self.ask_clear {
            return;
        }
        let answer = hs_ui::dialog::confirm(
            ui.ctx(),
            theme,
            "editor-local-history-clear",
            &s.t("editor-local-history-clear"),
            &s.i18n
                .t_args("editor-local-history-clear-body", &[("name", name)]),
            &s.t("editor-local-history-clear"),
            &s.t("cancel"),
            true,
        );
        if answer == DialogResult::Open {
            return;
        }
        self.ask_clear = false;
        if answer == DialogResult::Ok {
            let (store, path) = (self.store.clone(), self.path.clone());
            self.clearing =
                Pending::start(s, move || store.clear(&path).map_err(|e| e.to_string()));
        }
    }

    fn body(
        &mut self,
        ui: &mut egui::Ui,
        s: &Services,
        theme: &Theme,
        side_by_side: bool,
        font_size: f32,
    ) {
        ui.add_space(form::PANE_GAP);
        let l = match &self.loaded {
            None => {
                ui.label(egui::RichText::new(s.t("git-loading")).weak());
                return;
            }
            Some(Err(e)) => {
                form::note(ui, theme, ph::WARNING_CIRCLE, e);
                return;
            }
            Some(Ok(l)) => l,
        };
        let why = match l.left_out {
            _ if self.off => Some("editor-local-history-off"),
            Some(LeftOut::Secret) => Some("editor-local-history-secret"),
            Some(LeftOut::Large) => Some("editor-local-history-large"),
            None if l.versions.is_empty() => Some("editor-local-history-empty"),
            None => None,
        };
        if let Some(key) = why {
            form::note(ui, theme, ph::INFO, &s.t(key));
            ui.add_space(form::PANE_GAP);
        }
        if let Some(e) = &l.error {
            let text = s
                .i18n
                .t_args("editor-local-history-failed", &[("error", e)]);
            form::note(ui, theme, ph::WARNING_CIRCLE, &text);
            ui.add_space(form::PANE_GAP);
        }
        if l.versions.is_empty() {
            return;
        }
        let n = l.versions.len();
        let mut pick = None;
        let keys_free = !ui.ctx().egui_wants_keyboard_input();
        if keys_free && let Some(at) = self.selected {
            let (up, down) = ui.input(|i| {
                (
                    i.key_pressed(egui::Key::ArrowUp),
                    i.key_pressed(egui::Key::ArrowDown),
                )
            });
            if up {
                pick = Some(at.saturating_sub(1));
            } else if down {
                pick = Some((at + 1).min(n - 1));
            }
        }
        egui::Panel::left(egui::Id::new("editor-local-history"))
            .default_size(260.0)
            .size_range(200.0..=(ui.available_width() * 0.5).max(200.0))
            .resizable(true)
            .show(ui, |ui| {
                let row = form::field_height(ui);
                egui::ScrollArea::vertical()
                    .id_salt("editor-local-history")
                    .auto_shrink([false, false])
                    .show_rows(ui, row, n, |ui, range| {
                        for i in range {
                            let v = &l.versions[i];
                            let text = format!(
                                "{} {}  \u{00b7}  {}",
                                ph::CLOCK,
                                time(v.at),
                                crate::human_size(v.size)
                            );
                            let width = ui.available_width();
                            let on = self.selected == Some(i);
                            let label = egui::Button::selectable(on, text)
                                .truncate()
                                .min_size(egui::vec2(width, row));
                            if form::add_selectable(ui, label).clicked() {
                                pick = Some(i);
                            }
                        }
                    });
            });
        if let Some(slot) = &self.diff {
            diff_body(
                ui,
                s,
                theme,
                slot,
                side_by_side,
                font_size,
                "editor-local-history-diff",
                None,
                &mut None,
            );
        }
        if let Some(i) = pick {
            self.select(i, s);
        }
    }
}

fn time(ms: i64) -> String {
    use chrono::TimeZone;
    chrono::Local
        .timestamp_millis_opt(ms)
        .earliest()
        .map(|t| t.format("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000_000;

    fn history(dir: &Path) -> LocalHistory {
        LocalHistory {
            dir: dir.join("local-history"),
            days: 30,
            max_bytes: 1024 * 1024,
            secrets: Redactor::default(),
        }
    }

    fn texts(h: &LocalHistory, path: &Path) -> Vec<String> {
        let list = h.versions(path).unwrap().0;
        list.iter()
            .map(|v| String::from_utf8(v.read().unwrap()).unwrap())
            .collect()
    }

    #[test]
    fn a_save_keeps_its_text_and_first_what_was_there() {
        let tmp = tempfile::tempdir().unwrap();
        let (h, f) = (history(tmp.path()), Path::new("/w/a.rs"));
        h.keep(f, Some(b"one"), b"two", NOW);
        assert_eq!(texts(&h, f), ["two", "one"]);
        // Nothing new, then a change made outside the editor in between.
        h.keep(f, Some(b"two"), b"two", NOW + 1);
        assert_eq!(texts(&h, f).len(), 2);
        h.keep(f, Some(b"outside"), b"three", NOW + 2);
        assert_eq!(texts(&h, f), ["three", "outside", "two", "one"]);
        assert!(texts(&h, Path::new("/w/b.rs")).is_empty());
        h.clear(f).unwrap();
        assert!(texts(&h, f).is_empty());
        h.clear(f).unwrap();
    }

    #[test]
    fn a_new_file_has_only_what_was_saved() {
        let tmp = tempfile::tempdir().unwrap();
        let (h, f) = (history(tmp.path()), Path::new("/w/new.rs"));
        h.keep(f, None, b"first", NOW);
        assert_eq!(texts(&h, f), ["first"]);
    }

    #[test]
    fn the_old_go_and_then_the_oldest_until_it_fits() {
        let tmp = tempfile::tempdir().unwrap();
        let mut h = history(tmp.path());
        let (a, b) = (Path::new("/w/a.txt"), Path::new("/w/b.txt"));
        h.keep(a, None, b"long ago", NOW - 40 * DAY);
        h.keep(a, None, &[b'1'; 400], NOW - 3);
        h.keep(b, None, &[b'2'; 400], NOW - 2);
        // The count is made anew when the app starts.
        HELD.lock().remove(&h.dir);
        h.keep(a, None, &[b'3'; 400], NOW);
        assert_eq!(texts(&h, a).len(), 2, "forty days is too old");
        h.max_bytes = 1000;
        h.keep(b, None, &[b'4'; 400], NOW + 1);
        assert_eq!(texts(&h, a), ["3".repeat(400)]);
        assert_eq!(texts(&h, b), ["4".repeat(400)]);
    }

    #[test]
    fn what_may_hold_a_secret_is_never_written() {
        let tmp = tempfile::tempdir().unwrap();
        let h = history(tmp.path());
        h.secrets.add("hunter2-from-the-vault");
        for name in [
            "/w/.env",
            "/w/.env.local",
            "/w/prod.env",
            "/w/server.KEY",
            "/w/id_ed25519",
            "/w/.npmrc",
            "/home/me/.aws/config",
            "/w/store.jks",
        ] {
            h.keep(Path::new(name), Some(b"needle-9"), b"needle-9b", NOW);
        }
        let plain = Path::new("/w/app.yaml");
        h.keep(
            plain,
            None,
            b"password: hunter2-from-the-vault # needle-9",
            NOW,
        );
        h.keep(
            plain,
            None,
            b"-----BEGIN RSA PRIVATE KEY-----\nneedle-9\n",
            NOW,
        );
        h.keep(plain, None, &vec![b'x'; MAX_FILE as usize + 1], NOW);
        assert!(!h.dir.exists(), "not even a folder");
        for name in ["/w/env.rs", "/w/keyboard.rs", "/w/id_map.py", "/w/a.toml"] {
            assert!(!secret_name(Path::new(name)), "{name}");
        }
    }
}
