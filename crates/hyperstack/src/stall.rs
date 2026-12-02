//! The stall watch (FEAT-0160): the shell times what it runs on the UI
//! thread and writes a log line for anything that holds a frame.
//!
//! The rule is that the UI thread never blocks, and a rule nobody measures
//! is a hope. A tool that reads a folder, starts a process or parses a
//! large file inside `ui()` or its constructor does not fail a test: the
//! window just stops answering for a moment, and for long enough Windows
//! offers to close it. So every call the shell makes into a tool goes
//! through [`timed`], each frame is bracketed by a [`Frame`], and the log
//! names the call that was slow:
//!
//! ```text
//! WARN stall: the UI thread was held 412 ms by etl create
//! WARN stall: a frame took 431 ms; its slowest call was etl create (412 ms)
//! ```
//!
//! A frame that is slow with no slow call in it is the shell's own work.

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// A call or a frame this long is a hitch a user sees: six frames at 60 Hz.
pub const HELD: Duration = Duration::from_millis(100);
/// From here a call is written at debug level, for a measuring session
/// (Settings → General → Log Level).
const NOTED: Duration = Duration::from_millis(30);
/// One line per call site in this long, so a call that is slow on every
/// frame says so a few times a minute instead of sixty times a second.
const QUIET: Duration = Duration::from_secs(5);

/// What a duration amounts to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Fine,
    Noted,
    Held,
}

pub fn verdict(took: Duration) -> Verdict {
    if took >= HELD {
        Verdict::Held
    } else if took >= NOTED {
        Verdict::Noted
    } else {
        Verdict::Fine
    }
}

thread_local! {
    /// The slowest timed call of the frame under way.
    static SLOWEST: RefCell<Option<(String, Duration)>> = const { RefCell::new(None) };
    /// When each call site last wrote its line, the warning and the
    /// debug note apart: a pane that is noted every few seconds must not
    /// use up the quiet time of the warning it earns when it does hold
    /// the window.
    static SAID: RefCell<HashMap<(String, bool), Instant>> = RefCell::new(HashMap::new());
}

/// Run `f`, and note it if it was slow. `who` is the tool (its factory id)
/// or `shell`; `what` is the call: `create`, `pane`, `sidebar`, `toolbar`,
/// `open`, `command`, `event`, `save state`.
pub fn timed<T>(who: &str, what: &str, f: impl FnOnce() -> T) -> T {
    let started = Instant::now();
    let out = f();
    note(who, what, started.elapsed());
    out
}

fn note(who: &str, what: &str, took: Duration) {
    let verdict = verdict(took);
    // Nothing is allocated for a call that was quick, which is every call
    // of every frame when all is well.
    if verdict == Verdict::Fine {
        return;
    }
    let name = format!("{who} {what}");
    SLOWEST.with(|s| {
        let mut s = s.borrow_mut();
        if s.as_ref().is_none_or(|(_, slowest)| took > *slowest) {
            *s = Some((name.clone(), took));
        }
    });
    let held = verdict == Verdict::Held;
    if !may_say(&name, held) {
        return;
    }
    let line = call_line(&name, took);
    if held {
        tracing::warn!(target: "stall", "{line}");
    } else {
        tracing::debug!(target: "stall", "{line}");
    }
}

/// Whether `name` may write a line of this kind (`held`: the warning; else
/// the debug note) now: not within [`QUIET`] of its last of that kind.
fn may_say(name: &str, held: bool) -> bool {
    SAID.with(|said| {
        let mut said = said.borrow_mut();
        let now = Instant::now();
        let key = (name.to_string(), held);
        if said
            .get(&key)
            .is_some_and(|last| now.duration_since(*last) < QUIET)
        {
            return false;
        }
        said.insert(key, now);
        true
    })
}

fn call_line(name: &str, took: Duration) -> String {
    format!("the UI thread was held {} ms by {name}", took.as_millis())
}

/// The line for a whole frame, when it held the window; `None` for a frame
/// that did not.
fn frame_line(took: Duration, slowest: Option<&(String, Duration)>) -> Option<String> {
    if verdict(took) != Verdict::Held {
        return None;
    }
    Some(match slowest {
        Some((name, call)) => format!(
            "a frame took {} ms; its slowest call was {name} ({} ms)",
            took.as_millis(),
            call.as_millis()
        ),
        None => format!(
            "a frame took {} ms with no slow call in it: the shell's own work",
            took.as_millis()
        ),
    })
}

/// One frame of the window. Made at the top of the frame function; when it
/// goes out of scope the frame is over and is reported if it was slow.
pub struct Frame(Instant);

impl Frame {
    pub fn start() -> Self {
        SLOWEST.with(|s| s.borrow_mut().take());
        Self(Instant::now())
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        let took = self.0.elapsed();
        let slowest = SLOWEST.with(|s| s.borrow_mut().take());
        if let Some(line) = frame_line(took, slowest.as_ref())
            && may_say("frame", true)
        {
            tracing::warn!(target: "stall", "{line}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slow_call_is_reported_and_a_quick_one_is_not() {
        assert_eq!(verdict(Duration::from_millis(2)), Verdict::Fine);
        assert_eq!(verdict(Duration::from_millis(29)), Verdict::Fine);
        assert_eq!(verdict(Duration::from_millis(30)), Verdict::Noted);
        assert_eq!(verdict(Duration::from_millis(99)), Verdict::Noted);
        assert_eq!(verdict(Duration::from_millis(100)), Verdict::Held);
        assert_eq!(
            call_line("etl create", Duration::from_millis(412)),
            "the UI thread was held 412 ms by etl create"
        );
    }

    #[test]
    fn the_frame_names_its_slowest_call() {
        // A quick call leaves nothing behind; a slow one is the frame's,
        // and of several the slowest.
        drop(Frame::start());
        timed("etl", "pane", || ());
        assert!(SLOWEST.with(|s| s.borrow().is_none()));
        note("etl", "create", Duration::from_millis(40));
        note("etl", "pane", Duration::from_millis(70));
        note("etl", "sidebar", Duration::from_millis(35));
        let slowest = SLOWEST.with(|s| s.borrow().clone()).expect("a slow call");
        assert_eq!(slowest, ("etl pane".to_string(), Duration::from_millis(70)));

        assert_eq!(frame_line(Duration::from_millis(60), Some(&slowest)), None);
        let line = frame_line(
            Duration::from_millis(431),
            Some(&("etl create".to_string(), Duration::from_millis(412))),
        )
        .expect("a held frame");
        assert_eq!(
            line,
            "a frame took 431 ms; its slowest call was etl create (412 ms)"
        );
        let own = frame_line(Duration::from_millis(250), None).expect("a held frame");
        assert!(own.contains("the shell's own work"), "{own}");
    }

    #[test]
    fn a_call_site_says_its_line_once_in_a_while() {
        assert!(may_say("test only: a site", true));
        assert!(!may_say("test only: a site", true));
        assert!(may_say("test only: another site", true));
        // A site that was only noted still gets its warning at once.
        assert!(may_say("test only: a noted site", false));
        assert!(!may_say("test only: a noted site", false));
        assert!(may_say("test only: a noted site", true));
    }
}
