//! Background jobs: anything slower than ~200 ms gets an id, a title, progress,
//! a cancel token and a place in the Jobs panel.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use tokio_util::sync::CancellationToken;

use crate::runtime::AppRuntime;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct JobId(pub u64);

#[derive(Debug, Clone, PartialEq)]
pub enum Progress {
    Indeterminate,
    Fraction(f32),
    Bytes {
        done: u64,
        total: Option<u64>,
    },
    /// Up until it is stopped (a mock server): it is not under way to an
    /// end, so the status bar names it without calling it loading.
    Serving,
}

impl Progress {
    /// How far along, 0 to 100, when the job says: a fraction, or bytes of
    /// a known total. `None` for a job that cannot tell.
    pub fn percent(&self) -> Option<u8> {
        let part = match *self {
            Self::Indeterminate | Self::Serving => return None,
            Self::Fraction(f) if f.is_finite() => f64::from(f),
            Self::Fraction(_) => return None,
            Self::Bytes { total: None, .. } | Self::Bytes { total: Some(0), .. } => return None,
            Self::Bytes {
                done,
                total: Some(total),
            } => done as f64 / total as f64,
        };
        Some((part.clamp(0.0, 1.0) * 100.0).round() as u8)
    }
}

/// What is under way, for the status bar: the job started last, how far
/// along it says it is, and how many more are running beside it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Running {
    pub title: String,
    pub percent: Option<u8>,
    pub others: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobStatus {
    Running,
    Succeeded,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone)]
pub struct JobInfo {
    pub id: JobId,
    pub title: String,
    pub tool: String,
    pub started: Instant,
    pub finished: Option<Instant>,
    pub status: JobStatus,
    pub progress: Progress,
    pub message: Option<String>,
    pub log: Vec<String>,
}

/// Work that has come to its end, for the shell to tell the user about when
/// they are in another window (FEAT-0231).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finished {
    pub kind: FinishedKind,
    /// The tool it belongs to, by its factory id.
    pub tool: String,
    pub title: String,
    /// The tab it ran in, where one is known.
    pub tab: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FinishedKind {
    /// It ran for this long, and whether it did what it was asked.
    Work { took: Duration, ok: bool },
    /// A shell rang its bell: how long it worked is not known.
    Bell,
}

/// The most ends kept for a shell that does not collect them (a test).
const FINISHED_KEPT: usize = 100;

struct Shared {
    info: Mutex<JobInfo>,
    cancel: CancellationToken,
    finished: Arc<Mutex<Vec<Finished>>>,
}

fn push_finished(list: &Mutex<Vec<Finished>>, f: Finished) {
    let mut list = list.lock();
    if list.len() < FINISHED_KEPT {
        list.push(f);
    }
}

/// Handed to the running task so it can report progress and check for cancel.
#[derive(Clone)]
pub struct JobHandle {
    shared: Arc<Shared>,
}

impl JobHandle {
    pub fn id(&self) -> JobId {
        self.shared.info.lock().id
    }
    pub fn set_progress(&self, p: Progress) {
        self.shared.info.lock().progress = p;
    }
    pub fn set_message(&self, m: impl Into<String>) {
        self.shared.info.lock().message = Some(m.into());
    }
    pub fn log(&self, line: impl Into<String>) {
        let mut i = self.shared.info.lock();
        i.log.push(line.into());
        if i.log.len() > 2000 {
            i.log.drain(..1000);
        }
    }
    pub fn is_cancelled(&self) -> bool {
        self.shared.cancel.is_cancelled()
    }
    pub fn cancel_token(&self) -> CancellationToken {
        self.shared.cancel.clone()
    }
    fn finish(&self, status: JobStatus, message: Option<String>) {
        let mut i = self.shared.info.lock();
        i.status = status;
        i.finished = Some(Instant::now());
        if message.is_some() {
            i.message = message;
        }
        // What the user stopped, and what was only up until it was stopped,
        // is no news to them.
        if status == JobStatus::Cancelled || i.progress == Progress::Serving {
            return;
        }
        let f = Finished {
            kind: FinishedKind::Work {
                took: i.started.elapsed(),
                ok: status == JobStatus::Succeeded,
            },
            tool: i.tool.clone(),
            title: i.title.clone(),
            tab: None,
        };
        // Under the job's lock: who sees it ended finds its end here.
        push_finished(&self.shared.finished, f);
    }
}

/// The registry the Jobs panel reads.
#[derive(Clone)]
pub struct Jobs {
    next: Arc<AtomicU64>,
    jobs: Arc<Mutex<Vec<Arc<Shared>>>>,
    finished: Arc<Mutex<Vec<Finished>>>,
    runtime: AppRuntime,
}

impl Jobs {
    pub fn new(runtime: AppRuntime) -> Self {
        Self {
            next: Arc::new(AtomicU64::new(1)),
            jobs: Arc::new(Mutex::new(Vec::new())),
            finished: Arc::default(),
            runtime,
        }
    }

    /// Register a job and run `f` with its handle. The future's `Result`
    /// decides success or failure; cancellation is reported when the token was
    /// triggered and the future returned an error.
    pub fn spawn<F, Fut>(
        &self,
        title: impl Into<String>,
        tool: impl Into<String>,
        f: F,
    ) -> JobHandle
    where
        F: FnOnce(JobHandle) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = Result<(), String>> + Send + 'static,
    {
        let id = JobId(self.next.fetch_add(1, Ordering::Relaxed));
        let shared = Arc::new(Shared {
            info: Mutex::new(JobInfo {
                id,
                title: title.into(),
                tool: tool.into(),
                started: Instant::now(),
                finished: None,
                status: JobStatus::Running,
                progress: Progress::Indeterminate,
                message: None,
                log: Vec::new(),
            }),
            cancel: CancellationToken::new(),
            finished: self.finished.clone(),
        });
        self.jobs.lock().push(shared.clone());
        let handle = JobHandle { shared };
        let h2 = handle.clone();
        self.runtime.spawn(async move {
            match f(h2.clone()).await {
                Ok(()) => h2.finish(JobStatus::Succeeded, None),
                Err(e) if h2.is_cancelled() => h2.finish(JobStatus::Cancelled, Some(e)),
                Err(e) => h2.finish(JobStatus::Failed, Some(e)),
            }
        });
        handle
    }

    /// Say that work which is not a job (a query, a shell's bell) has ended.
    pub fn report(&self, f: Finished) {
        push_finished(&self.finished, f);
        self.runtime.waker().request_repaint();
    }

    /// What has ended since the last call.
    pub fn take_finished(&self) -> Vec<Finished> {
        std::mem::take(&mut *self.finished.lock())
    }

    pub fn cancel(&self, id: JobId) {
        if let Some(j) = self.jobs.lock().iter().find(|j| j.info.lock().id == id) {
            j.cancel.cancel();
        }
    }

    pub fn snapshot(&self) -> Vec<JobInfo> {
        self.jobs
            .lock()
            .iter()
            .map(|j| j.info.lock().clone())
            .collect()
    }

    pub fn running_count(&self) -> usize {
        self.jobs
            .lock()
            .iter()
            .filter(|j| j.info.lock().status == JobStatus::Running)
            .count()
    }

    /// The running job started last, with the count of the others; `None`
    /// when nothing runs. Read every frame by the status bar, so it clones
    /// one title and nothing else.
    pub fn front(&self) -> Option<Running> {
        let jobs = self.jobs.lock();
        let mut front: Option<Running> = None;
        let mut running = 0;
        // Jobs are kept in the order they started: the last running one
        // is the newest.
        for job in jobs.iter().rev() {
            let info = job.info.lock();
            if info.status != JobStatus::Running || info.progress == Progress::Serving {
                continue;
            }
            running += 1;
            if front.is_none() {
                front = Some(Running {
                    title: info.title.clone(),
                    percent: info.progress.percent(),
                    others: 0,
                });
            }
        }
        front.map(|f| Running {
            others: running - 1,
            ..f
        })
    }

    /// The title of the newest job that is up until it is stopped.
    pub fn serving(&self) -> Option<String> {
        let jobs = self.jobs.lock();
        jobs.iter().rev().find_map(|j| {
            let info = j.info.lock();
            let up = info.status == JobStatus::Running && info.progress == Progress::Serving;
            up.then(|| info.title.clone())
        })
    }

    /// Drop finished jobs older than `keep` entries.
    pub fn prune(&self, keep: usize) {
        let mut jobs = self.jobs.lock();
        let finished: Vec<usize> = jobs
            .iter()
            .enumerate()
            .filter(|(_, j)| j.info.lock().status != JobStatus::Running)
            .map(|(i, _)| i)
            .collect();
        if finished.len() > keep {
            for i in finished[..finished.len() - keep].iter().rev() {
                jobs.remove(*i);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::NoopWaker;

    #[test]
    fn job_runs_reports_and_finishes() {
        let rt = AppRuntime::new(Arc::new(NoopWaker)).unwrap();
        let jobs = Jobs::new(rt.clone());
        let h = jobs.spawn("copy", "test", |h| async move {
            h.set_progress(Progress::Fraction(0.5));
            h.log("half way");
            Ok(())
        });
        let start = Instant::now();
        while jobs.snapshot()[0].status == JobStatus::Running {
            assert!(start.elapsed().as_secs() < 5, "job never finished");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let info = jobs.snapshot().remove(0);
        assert_eq!(info.id, h.id());
        assert_eq!(info.status, JobStatus::Succeeded);
        assert_eq!(info.log, vec!["half way".to_string()]);
    }

    #[test]
    fn an_end_is_handed_over_once_and_a_stopped_job_is_none() {
        let jobs = Jobs::new(AppRuntime::new(Arc::new(NoopWaker)).unwrap());
        jobs.spawn("Export", "db", |_| async { Ok(()) });
        wait_until(&jobs, 1);
        jobs.spawn("Import", "db", |_| async { Err("no space".into()) });
        wait_until(&jobs, 2);
        let server = jobs.spawn("Mock server", "api", |h| async move {
            h.set_progress(Progress::Serving);
            Ok(())
        });
        wait_until(&jobs, 3);
        let stopped = jobs.spawn("Copy", "s3", |h| async move {
            h.cancel_token().cancelled().await;
            Err("stopped".into())
        });
        jobs.cancel(stopped.id());
        wait_until(&jobs, 4);
        assert_ne!(server.id(), stopped.id());
        let ends: Vec<(String, bool)> = jobs
            .take_finished()
            .into_iter()
            .map(|f| match f.kind {
                FinishedKind::Work { ok, .. } => (f.title, ok),
                FinishedKind::Bell => panic!("no bell was rung"),
            })
            .collect();
        assert_eq!(ends, [("Export".into(), true), ("Import".into(), false)]);
        assert!(jobs.take_finished().is_empty(), "handed over once");
    }

    /// Until `n` jobs have ended.
    fn wait_until(jobs: &Jobs, n: usize) {
        let start = Instant::now();
        while jobs
            .snapshot()
            .iter()
            .filter(|j| j.status != JobStatus::Running)
            .count()
            < n
        {
            assert!(start.elapsed() < Duration::from_secs(10), "still running");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn a_percentage_only_where_the_job_can_tell() {
        assert_eq!(Progress::Indeterminate.percent(), None);
        assert_eq!(Progress::Fraction(0.0).percent(), Some(0));
        assert_eq!(Progress::Fraction(0.424).percent(), Some(42));
        assert_eq!(Progress::Fraction(1.7).percent(), Some(100));
        assert_eq!(Progress::Fraction(-1.0).percent(), Some(0));
        assert_eq!(Progress::Fraction(f32::NAN).percent(), None);
        let bytes = |done, total| Progress::Bytes { done, total };
        assert_eq!(bytes(512, Some(2048)).percent(), Some(25));
        assert_eq!(bytes(512, None).percent(), None);
        assert_eq!(bytes(0, Some(0)).percent(), None);
        assert_eq!(bytes(9, Some(3)).percent(), Some(100));
    }

    #[test]
    fn the_status_bar_is_told_the_newest_running_job_and_the_rest() {
        let rt = AppRuntime::new(Arc::new(NoopWaker)).unwrap();
        let jobs = Jobs::new(rt.clone());
        assert_eq!(jobs.front(), None);
        let wait = |h: JobHandle| async move {
            h.cancel_token().cancelled().await;
            Err("stopped".to_string())
        };
        let first = jobs.spawn("Reading the project", "test", wait);
        first.set_progress(Progress::Fraction(0.5));
        assert_eq!(
            jobs.front(),
            Some(Running {
                title: "Reading the project".into(),
                percent: Some(50),
                others: 0,
            })
        );
        let second = jobs.spawn("Listing the bucket", "test", wait);
        let front = jobs.front().expect("two run");
        assert_eq!(front.title, "Listing the bucket");
        assert_eq!((front.percent, front.others), (None, 1));
        // A finished job is not what is under way.
        jobs.cancel(second.id());
        let start = Instant::now();
        while jobs.running_count() > 1 {
            assert!(start.elapsed().as_secs() < 5);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(jobs.front().expect("one runs").title, "Reading the project");
        jobs.cancel(first.id());
    }

    #[test]
    fn a_job_that_serves_is_named_apart_from_the_work_under_way() {
        let rt = AppRuntime::new(Arc::new(NoopWaker)).unwrap();
        let jobs = Jobs::new(rt.clone());
        let wait = |h: JobHandle| async move {
            h.cancel_token().cancelled().await;
            Ok(())
        };
        let work = jobs.spawn("Reading the project", "test", wait);
        let server = jobs.spawn("Mock server", "test", wait);
        server.set_progress(Progress::Serving);
        let front = jobs.front().expect("the work");
        assert_eq!(
            (front.title.as_str(), front.others),
            ("Reading the project", 0)
        );
        assert_eq!(jobs.serving().as_deref(), Some("Mock server"));
        assert_eq!(jobs.running_count(), 2);
        jobs.cancel(server.id());
        let start = Instant::now();
        while jobs.running_count() > 1 {
            assert!(start.elapsed().as_secs() < 5);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(jobs.serving(), None);
        jobs.cancel(work.id());
    }

    #[test]
    fn cancelled_job_is_marked_cancelled() {
        let rt = AppRuntime::new(Arc::new(NoopWaker)).unwrap();
        let jobs = Jobs::new(rt.clone());
        let h = jobs.spawn("slow", "test", |h| async move {
            h.cancel_token().cancelled().await;
            Err("stopped".to_string())
        });
        jobs.cancel(h.id());
        let start = Instant::now();
        while jobs.snapshot()[0].status == JobStatus::Running {
            assert!(start.elapsed().as_secs() < 5);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(jobs.snapshot()[0].status, JobStatus::Cancelled);
    }
}
