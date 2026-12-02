//! The shell's own files written off the UI thread, in order (BUG-0091).
//!
//! The layout, the window's place and the settings are each written with
//! an fsync - a second after a tab changes, every time the window moves,
//! and whenever a tool's saved state differs from what is on disk. Those
//! writes were made in the frame, and an fsync is as long as the disk
//! makes it: 32 ms measured on a fast one at startup, far more on a busy
//! or a network one.
//!
//! They go through one queue now and are written one at a time, in the
//! order they were asked for. The order matters twice: a later layout must
//! never be overwritten by an earlier one that was slow, and two writes of
//! the same file must never run together - `write_atomic`'s temporary file
//! has one name per target. Closing the app waits for the queue
//! ([`Saver::flush`]), so what is on disk at exit is the last thing asked
//! for.

use std::sync::mpsc;
use std::time::Duration;

use hs_core::runtime::AppRuntime;

type Job = Box<dyn FnOnce() + Send + 'static>;

pub(crate) struct Saver {
    /// Not bounded, on purpose. A full queue would leave two choices and
    /// both are wrong: drop a write, or make it in place - out of order,
    /// and perhaps beside the worker's write of the same file. The writes
    /// are asked for seconds apart and each is one small file, so the
    /// queue holds one or two.
    tx: tokio::sync::mpsc::UnboundedSender<Job>,
}

impl Saver {
    pub fn new(runtime: &AppRuntime) -> Self {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Job>();
        runtime.handle().spawn(async move {
            while let Some(job) = rx.recv().await {
                // One at a time: the next is taken when this one is done.
                let _ = tokio::task::spawn_blocking(job).await;
            }
        });
        Self { tx }
    }

    /// Queue `job` behind the writes already asked for and come straight
    /// back. If the worker is gone - the runtime has stopped - there is
    /// nothing left to be out of order with, and the job runs here.
    pub fn soon(&self, job: impl FnOnce() + Send + 'static) {
        if let Err(refused) = self.tx.send(Box::new(job)) {
            (refused.0)();
        }
    }

    /// Wait until everything queued so far has been written, or `wait` has
    /// passed. For the moments the files must be on disk before going on:
    /// the app closing, a workspace being left. `false` if it timed out.
    pub fn flush(&self, wait: Duration) -> bool {
        let (done, is_done) = mpsc::channel::<()>();
        self.soon(move || {
            let _ = done.send(());
        });
        is_done.recv_timeout(wait).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hs_core::runtime::NoopWaker;
    use parking_lot::Mutex;
    use std::sync::Arc;

    /// A write is asked for and the call comes back before it is made;
    /// the writes are made one at a time in the order asked; and `flush`
    /// returns only when all of them have been.
    #[test]
    fn writes_are_queued_made_in_order_and_waited_for_by_flush() {
        let rt = AppRuntime::new(Arc::new(NoopWaker)).expect("runtime");
        let saver = Saver::new(&rt);
        let made: Arc<Mutex<Vec<u32>>> = Arc::default();
        let (go, wait_for_go) = mpsc::channel::<()>();
        {
            // The first write waits for the test: nothing can be made
            // before it lets go.
            let made = made.clone();
            saver.soon(move || {
                wait_for_go.recv().expect("released");
                made.lock().push(1);
            });
        }
        for n in 2..=5 {
            let made = made.clone();
            saver.soon(move || made.lock().push(n));
        }
        assert!(made.lock().is_empty(), "asked for, not made yet");
        assert!(
            !saver.flush(Duration::from_millis(50)),
            "flush does not return while a write is still to be made"
        );
        go.send(()).expect("the first write is waiting");
        assert!(saver.flush(Duration::from_secs(30)));
        assert_eq!(*made.lock(), [1, 2, 3, 4, 5]);
    }
}
