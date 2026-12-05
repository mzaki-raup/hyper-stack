//! The native file dialogs, asked without holding the frame (BUG-0098).
//!
//! `rfd::FileDialog` waits for the answer where it is called. Called from
//! the frame, the window is not painted for as long as the dialog is up -
//! a job's percentage stands still, a toast does not appear - and the
//! stall watch logs the whole minute as a hold. So nothing outside this
//! module names `rfd`: a dialog is asked for here, through
//! `rfd::AsyncFileDialog`, the frame that asked returns at once, and the
//! answer is taken on a later frame.
//!
//! Two ways to ask, for the two shapes of code that ask:
//!
//! - **Code drawn on every frame** (a Browse button beside a field) uses
//!   [`one`] / [`many`]: `start` is the click, and the same line gives the
//!   answer on the frame it arrives.
//! - **Code run once** (a command, a menu item, an effect) keeps a
//!   [`FileAsk`] with what it was going to do, asks, and takes the answer
//!   with that context at the start of a frame.
//!
//! **One dialog at a time, for the whole app.** While one is up a second
//! ask is refused (it returns `false` and makes nothing), so an action is
//! never asked twice, and the shell drops clicks and keys for the main
//! window ([`is_open`]) as the waiting call used to - the window goes on
//! painting, it does not take input.

use std::future::Future;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use parking_lot::Mutex;

use crate::runtime::AppRuntime;

/// A dialog being described: `rfd`'s builder under the names the call
/// sites already used.
#[derive(Default)]
pub struct Dialog(rfd::AsyncFileDialog);

impl Dialog {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_title(self, title: impl Into<String>) -> Self {
        Self(self.0.set_title(title))
    }

    pub fn set_file_name(self, name: impl Into<String>) -> Self {
        Self(self.0.set_file_name(name))
    }

    pub fn set_directory(self, dir: impl AsRef<std::path::Path>) -> Self {
        Self(self.0.set_directory(dir))
    }

    pub fn add_filter(self, name: impl Into<String>, extensions: &[impl ToString]) -> Self {
        Self(self.0.add_filter(name, extensions))
    }

    /// Open the dialog for one existing file.
    pub fn pick_file(self) -> Request {
        let picking = self.0.pick_file();
        Request(Box::pin(async move {
            picking
                .await
                .map(|f| f.path().to_path_buf())
                .into_iter()
                .collect()
        }))
    }

    /// Open the dialog for any number of existing files.
    pub fn pick_files(self) -> Request {
        let picking = self.0.pick_files();
        Request(Box::pin(async move {
            picking
                .await
                .unwrap_or_default()
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        }))
    }

    /// Open the dialog for one folder.
    pub fn pick_folder(self) -> Request {
        let picking = self.0.pick_folder();
        Request(Box::pin(async move {
            picking
                .await
                .map(|f| f.path().to_path_buf())
                .into_iter()
                .collect()
        }))
    }

    /// Open the dialog for a file to write.
    pub fn save_file(self) -> Request {
        let picking = self.0.save_file();
        Request(Box::pin(async move {
            picking
                .await
                .map(|f| f.path().to_path_buf())
                .into_iter()
                .collect()
        }))
    }
}

/// A dialog that is up: what it will answer, nothing for a cancel.
pub struct Request(Pin<Box<dyn Future<Output = Vec<PathBuf>> + Send>>);

impl Future for Request {
    type Output = Vec<PathBuf>;

    fn poll(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Self::Output> {
        self.0.as_mut().poll(cx)
    }
}

/// Work to do with what was picked, off the UI thread, before the answer
/// is given (a download's write).
pub type Then = Box<dyn FnOnce(&[PathBuf]) -> Result<(), String> + Send>;

/// What a dialog answered: the paths (none for a cancel) and how the work
/// asked to follow it went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub paths: Vec<PathBuf>,
    pub done: Result<(), String>,
}

struct Open {
    key: u64,
    /// The dialog itself is on screen. It is gone before the work that
    /// follows a pick starts, so a long write does not keep the window
    /// deaf; the answer is not there until that work is done.
    up: Arc<AtomicBool>,
    slot: Arc<Mutex<Option<Outcome>>>,
}

/// The one place a dialog can be up. The app has one ([`ask`], [`answer`]);
/// a test makes its own.
pub struct Desk {
    open: Mutex<Option<Open>>,
}

impl Default for Desk {
    fn default() -> Self {
        Self::new()
    }
}

impl Desk {
    pub const fn new() -> Self {
        Self {
            open: Mutex::new(None),
        }
    }

    /// Whether a dialog is up: asked for and not closed yet. Work that
    /// follows the pick (a download's write) is not the dialog: the
    /// window takes input again while it runs.
    pub fn is_open(&self) -> bool {
        self.open
            .lock()
            .as_ref()
            .is_some_and(|o| o.up.load(Ordering::Acquire))
    }

    /// Put a dialog up for `key` and return at once. `false`, with
    /// `build` not called, while another is up. An answer nobody took (its
    /// tab was closed) does not stand in the way: it is dropped.
    ///
    /// `build` runs here, on the calling thread, because macOS makes its
    /// panel on the main thread; only the wait is on the runtime.
    pub fn ask<F>(
        &self,
        rt: &AppRuntime,
        key: u64,
        build: impl FnOnce() -> F,
        then: Option<Then>,
    ) -> bool
    where
        F: Future<Output = Vec<PathBuf>> + Send + 'static,
    {
        let mut open = self.open.lock();
        if open.as_ref().is_some_and(|o| o.slot.lock().is_none()) {
            return false;
        }
        let slot = Arc::new(Mutex::new(None));
        let up = Arc::new(AtomicBool::new(true));
        *open = Some(Open {
            key,
            up: up.clone(),
            slot: slot.clone(),
        });
        let picking = build();
        let pool = rt.handle();
        // The slot is filled before `spawn` wakes the UI.
        rt.spawn(async move {
            let paths = picking.await;
            let done = match then {
                Some(then) if !paths.is_empty() => {
                    // The dialog is closed; only its work is left.
                    up.store(false, Ordering::Release);
                    let picked = paths.clone();
                    pool.spawn_blocking(move || then(&picked))
                        .await
                        .unwrap_or_else(|e| Err(e.to_string()))
                }
                _ => Ok(()),
            };
            // The answer first, so "no dialog up" never comes before it
            // when there was no work to wait for.
            *slot.lock() = Some(Outcome { paths, done });
            up.store(false, Ordering::Release);
        });
        true
    }

    /// `key`'s answer, once: `None` while its dialog is up, when the
    /// dialog up is someone else's, and ever after it was taken.
    pub fn take(&self, key: u64) -> Option<Outcome> {
        let mut open = self.open.lock();
        let outcome = match open.as_ref() {
            Some(o) if o.key == key => o.slot.lock().take()?,
            _ => return None,
        };
        *open = None;
        Some(outcome)
    }
}

static DESK: Desk = Desk::new();
static RUNTIME: OnceLock<AppRuntime> = OnceLock::new();

/// Give the dialogs the app's runtime (and through it the waker that
/// repaints when an answer arrives). The shell calls this once at start;
/// without it no dialog opens, which is what a test wants.
pub fn install(rt: AppRuntime) {
    let _ = RUNTIME.set(rt);
}

/// Whether a native dialog is up. The shell drops the main window's
/// clicks and keys while it is.
pub fn is_open() -> bool {
    DESK.is_open()
}

fn key_of(key: impl Hash) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    key.hash(&mut h);
    h.finish()
}

/// Put a dialog up for `key`; `false` when one is up already.
pub fn ask(key: impl Hash, build: impl FnOnce() -> Request) -> bool {
    ask_then(key, build, None)
}

/// [`ask`], with work for the blocking pool once something is picked;
/// read how it went with [`outcome`].
pub fn ask_then(key: impl Hash, build: impl FnOnce() -> Request, then: Option<Then>) -> bool {
    let Some(rt) = RUNTIME.get() else {
        return false;
    };
    DESK.ask(rt, key_of(key), build, then)
}

/// `key`'s answer with how its follow-up work went, once.
pub fn outcome(key: impl Hash) -> Option<Outcome> {
    DESK.take(key_of(key))
}

/// The paths `key`'s dialog answered, once; empty for a cancel.
pub fn answer(key: impl Hash) -> Option<Vec<PathBuf>> {
    outcome(key).map(|o| o.paths)
}

/// For code drawn on every frame: ask when `start` (the click), and give
/// the path on the frame the answer arrives. A cancel gives nothing.
pub fn one(key: impl Hash, start: bool, build: impl FnOnce() -> Request) -> Option<PathBuf> {
    many(key, start, build)?.into_iter().next()
}

/// [`one`] for a dialog that may answer several files.
pub fn many(key: impl Hash, start: bool, build: impl FnOnce() -> Request) -> Option<Vec<PathBuf>> {
    let key = key_of(key);
    if start {
        ask(key, build);
    }
    answer(key).filter(|paths| !paths.is_empty())
}

static NEXT_OWNER: AtomicU64 = AtomicU64::new(1);

/// A number no other owner of a dialog key has: what tells two tabs of
/// one tool apart in a key.
pub fn owner() -> u64 {
    NEXT_OWNER.fetch_add(1, Ordering::Relaxed)
}

/// For code run once: the dialog it asked for and what it was going to do
/// with the answer (`C`), until a later frame takes both.
pub struct FileAsk<C> {
    id: u64,
    context: Option<C>,
}

impl<C> Default for FileAsk<C> {
    fn default() -> Self {
        Self {
            id: owner(),
            context: None,
        }
    }
}

impl<C> FileAsk<C> {
    /// Put the dialog up and keep `context` for its answer; `false`, with
    /// nothing kept, when a dialog is up already.
    pub fn ask(&mut self, context: C, build: impl FnOnce() -> Request) -> bool {
        let asked = ask(("file-ask", self.id), build);
        if asked {
            self.context = Some(context);
        }
        asked
    }

    /// The answer and its context, once; no paths for a cancel.
    pub fn take(&mut self) -> Option<(C, Vec<PathBuf>)> {
        self.context.as_ref()?;
        let paths = answer(("file-ask", self.id))?;
        Some((self.context.take()?, paths))
    }

    /// [`take`](Self::take) for an answer that is only wanted when
    /// something was picked: a cancel gives nothing and forgets the
    /// context.
    pub fn take_many(&mut self) -> Option<(C, Vec<PathBuf>)> {
        self.take().filter(|(_, paths)| !paths.is_empty())
    }

    /// [`take_many`](Self::take_many) for a dialog that answers one path.
    pub fn take_one(&mut self) -> Option<(C, PathBuf)> {
        let (context, paths) = self.take_many()?;
        Some((context, paths.into_iter().next()?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::NoopWaker;

    fn wait_for(desk: &Desk, key: u64) -> Outcome {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            if let Some(o) = desk.take(key) {
                return o;
            }
            assert!(std::time::Instant::now() < deadline, "no answer");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    /// BUG-0098. The dialog here is one the test holds open, so "not
    /// picked yet" is certain and not a matter of timing: the call that
    /// asks returns while it is up, a second ask is refused and opens
    /// nothing, and the answer is given once, to the key that asked.
    #[test]
    fn the_frame_that_asks_for_a_file_returns_before_one_is_picked() {
        let rt = AppRuntime::new(Arc::new(NoopWaker)).expect("runtime");
        let desk = Desk::new();
        let (pick, picked) = tokio::sync::oneshot::channel::<Vec<PathBuf>>();
        let asked = desk.ask(
            &rt,
            1,
            move || async move { picked.await.unwrap_or_default() },
            None,
        );
        assert!(asked, "nothing was up");
        // The call returned and the user has not answered.
        assert!(desk.is_open());
        assert_eq!(desk.take(1), None, "nothing is picked yet");

        let mut built = false;
        let again = desk.ask(
            &rt,
            1,
            || {
                built = true;
                async { Vec::new() }
            },
            None,
        );
        assert!(!again, "the action that asked is not asked twice");
        assert!(!desk.ask(&rt, 2, || async { Vec::new() }, None));
        assert!(!built, "a refused ask opens no dialog");

        pick.send(vec![PathBuf::from("picked.txt")])
            .expect("the dialog is up");
        assert_eq!(desk.take(2), None, "another key is not answered");
        let got = wait_for(&desk, 1);
        assert_eq!(got.paths, [PathBuf::from("picked.txt")]);
        assert!(!desk.is_open());
        assert_eq!(desk.take(1), None, "an answer is given once");
    }

    /// The work that follows a pick runs before the answer is there, not
    /// at all for a cancel, and an answer nobody took does not stop the
    /// next dialog.
    #[test]
    fn work_after_a_pick_is_done_when_the_answer_arrives() {
        let rt = AppRuntime::new(Arc::new(NoopWaker)).expect("runtime");
        let desk = Desk::new();
        let wrote = Arc::new(Mutex::new(Vec::new()));
        let w = wrote.clone();
        let then: Then = Box::new(move |paths| {
            w.lock().extend(paths.to_vec());
            Err("disk full".to_string())
        });
        assert!(desk.ask(
            &rt,
            1,
            || async { vec![PathBuf::from("a.bin")] },
            Some(then)
        ));
        let got = wait_for(&desk, 1);
        assert_eq!(*wrote.lock(), [PathBuf::from("a.bin")]);
        assert_eq!(got.done, Err("disk full".to_string()));

        let then: Then = Box::new(|_| Err("never run".to_string()));
        assert!(desk.ask(&rt, 2, || async { Vec::new() }, Some(then)));
        // Not taken: key 2's owner is gone. Wait until it has answered.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while desk.is_open() {
            assert!(std::time::Instant::now() < deadline, "no answer");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(desk.ask(&rt, 3, || async { vec![PathBuf::from("b")] }, None));
        assert_eq!(desk.take(2), None, "the answer nobody took was dropped");
        let got = wait_for(&desk, 3);
        assert_eq!(got.done, Ok(()), "a cancel ran no work, and this had none");
    }

    /// The window is deaf only while the dialog is on screen. A write
    /// that follows the pick (held here by the test) does not keep it so,
    /// though the answer waits for the write and a second ask is refused
    /// until then.
    #[test]
    fn the_window_takes_input_again_while_the_work_after_a_pick_runs() {
        let rt = AppRuntime::new(Arc::new(NoopWaker)).expect("runtime");
        let desk = Desk::new();
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let then: Then = Box::new(move |_| {
            let _ = wait.recv();
            Ok(())
        });
        assert!(desk.ask(
            &rt,
            1,
            || async { vec![PathBuf::from("big.bin")] },
            Some(then)
        ));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while desk.is_open() {
            assert!(
                std::time::Instant::now() < deadline,
                "the dialog is closed and only the write is left, yet input is still dropped"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(desk.take(1), None, "the write is not done");
        assert!(
            !desk.ask(&rt, 2, || async { Vec::new() }, None),
            "one ask at a time until the write is done"
        );
        go.send(()).expect("the write is waiting");
        assert_eq!(wait_for(&desk, 1).done, Ok(()));
    }

    /// Nothing outside this module names `rfd`: a call anywhere else is a
    /// dialog that waits inside a frame again.
    #[test]
    fn no_file_dialog_is_asked_for_outside_this_module() {
        fn walk(dir: &std::path::Path, found: &mut Vec<String>) {
            let needle = ["rfd", "::"].concat();
            for entry in std::fs::read_dir(dir).expect("a source folder").flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk(&path, found);
                } else if path.extension().is_some_and(|e| e == "rs")
                    && !path.ends_with("hs-core/src/file_dialog.rs")
                {
                    let text = std::fs::read_to_string(&path).unwrap_or_default();
                    for (n, line) in text.lines().enumerate() {
                        if line.contains(&needle) {
                            found.push(format!("{}:{}", path.display(), n + 1));
                        }
                    }
                }
            }
        }
        let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut found = Vec::new();
        for entry in std::fs::read_dir(&crates).expect("crates/").flatten() {
            // `target` folders are not under crates/; every crate's `src`
            // and `tests` are.
            walk(&entry.path(), &mut found);
        }
        assert!(
            found.is_empty(),
            "native dialogs go through hs_core::file_dialog:\n{}",
            found.join("\n")
        );
    }
}
