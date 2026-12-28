//! A server tab's session (`docs/tools/etl.md` §4.9.3, §4.9.4): what the
//! server last answered, kept behind one lock the UI reads at frame
//! start, and the work that fills it - a refresh, a run's log followed
//! from the last line held, a Run and a Stop as Jobs with cancel.
//! Nothing here blocks the UI thread; the guard is asked by the caller
//! before a run verb is sent.

use std::sync::Arc;
use std::time::Duration;

use hs_core::jobs::{JobHandle, Jobs};
use hs_core::runtime::AppRuntime;
use parking_lot::Mutex;
use tokio::sync::OnceCell;
use tokio_util::sync::CancellationToken;

use super::client::{Client, Failure, RunRequest, run_name};
use super::model::{Kind, Part, Run, ServerStatus, new_run};
use super::profile::ConnectConfig;

/// The most log lines a run's view holds; older ones drop with a note.
pub const LOG_CAP: usize = 20_000;

/// How often a Run or a Stop asks the server how the run stands.
const TICK: Duration = Duration::from_secs(1);

/// How long a Stop waits for the server to say the run has ended.
const STOP_WAIT: u32 = 60;

/// A run's log as it is held: the newest [`LOG_CAP`] lines.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Log {
    pub lines: Vec<String>,
    /// How many older lines were dropped to stay under the cap.
    pub dropped: u64,
}

impl Log {
    pub fn push(&mut self, text: &str) {
        self.lines.extend(text.lines().map(str::to_string));
        if self.lines.len() > LOG_CAP {
            let extra = self.lines.len() - LOG_CAP;
            self.lines.drain(..extra);
            self.dropped += extra as u64;
        }
    }
}

/// The picked run: its table and its log so far.
#[derive(Debug, Clone, PartialEq)]
pub struct Detail {
    pub kind: Kind,
    pub id: String,
    pub name: String,
    pub run: Option<Run>,
    pub parts: Vec<Part>,
    pub log: Log,
    /// The line to ask from next.
    pub next_line: u64,
    pub error: Option<Failure>,
    pub loading: bool,
    /// Bumped by every answer, so the UI rebuilds its rows only then.
    pub version: u64,
}

/// What a Job has to tell the user, said by the tab in the user's
/// language.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Note {
    /// A run ended: its name, whether the server said OK, its message.
    RunEnded {
        name: String,
        ok: bool,
        message: String,
    },
    Stopped(String),
    /// The server would not stop it (its words).
    StopRefused(String),
    /// Cancelled before the server showed the run: nothing to stop.
    NothingToStop(String),
    /// The server did not say the run ended in the time a Stop waits.
    StillRunning(String),
    Failed(String),
}

#[derive(Default)]
pub struct Shared {
    pub status: Option<ServerStatus>,
    /// Bumped with every status taken.
    pub status_version: u64,
    pub error: Option<Failure>,
    pub loading: bool,
    /// Whether `/hop/api/v1` answers; `None` until asked.
    pub json_api: Option<bool>,
    pub pipeline_configs: Vec<String>,
    pub workflow_configs: Vec<String>,
    pub detail: Option<Detail>,
    pub notes: Vec<Note>,
    /// A run a Job found, for the tab to pick: kind, id, name.
    pub select: Option<(Kind, String, String)>,
}

#[derive(Clone)]
pub struct Session {
    runtime: AppRuntime,
    cfg: Arc<ConnectConfig>,
    client: Arc<OnceCell<Result<Client, String>>>,
    pub shared: Arc<Mutex<Shared>>,
}

impl Session {
    /// Start a session and ask for the server's status.
    pub fn connect(runtime: &AppRuntime, cfg: ConnectConfig) -> Session {
        let session = Session {
            runtime: runtime.clone(),
            cfg: Arc::new(cfg),
            client: Arc::default(),
            shared: Arc::default(),
        };
        session.refresh();
        session
    }

    /// The client, built once, on the runtime (it reads the CA file).
    async fn client(&self) -> Result<Client, Failure> {
        self.client
            .get_or_init(|| async { Client::new(&self.cfg) })
            .await
            .clone()
            .map_err(Failure::Other)
    }

    async fn read_status(&self) -> Result<ServerStatus, Failure> {
        self.client().await?.status().await
    }

    fn take_status(&self, answer: Result<ServerStatus, Failure>) {
        let mut sh = self.shared.lock();
        match answer {
            Ok(status) => {
                sh.status = Some(status);
                sh.status_version += 1;
                sh.error = None;
            }
            Err(e) => sh.error = Some(e),
        }
    }

    fn note(&self, note: Note) {
        self.shared.lock().notes.push(note);
    }

    /// Ask for the status again, and for the picked run's new log lines.
    /// One refresh at a time: a second ask while one is out is dropped.
    pub fn refresh(&self) {
        {
            let mut sh = self.shared.lock();
            if sh.loading {
                return;
            }
            sh.loading = true;
        }
        let me = self.clone();
        self.runtime.spawn(async move {
            let answer = me.read_status().await;
            let reached = answer.is_ok();
            me.take_status(answer);
            me.shared.lock().loading = false;
            if !reached {
                return;
            }
            me.follow_detail().await;
            // Once per session: whether the JSON API answers, and the
            // run configurations it lists for the Run dialog.
            if me.shared.lock().json_api.is_none()
                && let Ok(client) = me.client().await
            {
                let api = client.has_json_api().await;
                let (pipeline, workflow) = if api {
                    (
                        client.run_configurations(Kind::Pipeline).await,
                        client.run_configurations(Kind::Workflow).await,
                    )
                } else {
                    Default::default()
                };
                let mut sh = me.shared.lock();
                sh.json_api = Some(api);
                sh.pipeline_configs = pipeline;
                sh.workflow_configs = workflow;
            }
        });
    }

    /// Show a run beside the list: its table, and its log from the start.
    pub fn pick(&self, kind: Kind, id: &str, name: &str) {
        {
            let mut sh = self.shared.lock();
            if sh
                .detail
                .as_ref()
                .is_some_and(|d| d.kind == kind && d.id == id)
            {
                return;
            }
            sh.detail = Some(Detail {
                kind,
                id: id.to_string(),
                name: name.to_string(),
                run: None,
                parts: Vec::new(),
                log: Log::default(),
                next_line: 0,
                error: None,
                loading: false,
                version: 0,
            });
        }
        let me = self.clone();
        self.runtime.spawn(async move { me.follow_detail().await });
    }

    pub fn unpick(&self) {
        self.shared.lock().detail = None;
    }

    /// Fetch the picked run's table and the log lines after the last one
    /// held (§4.9.3): never the whole log again.
    async fn follow_detail(&self) {
        let ask = {
            let mut sh = self.shared.lock();
            sh.detail.as_mut().filter(|d| !d.loading).map(|d| {
                d.loading = true;
                (d.kind, d.id.clone(), d.name.clone(), d.next_line)
            })
        };
        let Some((kind, id, name, from)) = ask else {
            return;
        };
        let answer = match self.client().await {
            Ok(client) => client.run_detail(kind, &name, &id, from).await,
            Err(e) => Err(e),
        };
        let mut sh = self.shared.lock();
        // The pick may have moved on while the answer was on its way.
        let Some(d) = sh.detail.as_mut().filter(|d| d.kind == kind && d.id == id) else {
            return;
        };
        d.loading = false;
        d.version += 1;
        match answer {
            Ok(a) => {
                d.run = Some(a.run);
                d.parts = a.parts;
                // A server that answers the same last line again has
                // nothing new: its lines are not taken twice.
                if a.next_line > from || from == 0 {
                    d.log.push(&a.log);
                    d.next_line = a.next_line;
                }
                d.error = None;
            }
            Err(e) => d.error = Some(e),
        }
    }

    /// Run a file as a Job (§4.9.4). The call that starts a run answers
    /// only when the run has ended and names no run, so the Job notes the
    /// runs the server holds, sends the call, and meanwhile asks the
    /// status until a run appears that was not there: that one is shown,
    /// and Cancel sends the server its stop.
    pub fn run(
        &self,
        jobs: &Jobs,
        request: RunRequest,
        title: String,
        audit: hs_core::audit::Scope,
    ) -> JobHandle {
        let me = self.clone();
        jobs.spawn(title, "etl", move |h| async move {
            let kind = request.kind;
            let name = run_name(&request.file);
            let fail = |me: &Session, e: Failure| {
                let said = e.to_string();
                me.note(Note::Failed(said.clone()));
                said
            };
            let client = me.client().await.map_err(|e| fail(&me, e))?;
            let before: Vec<String> = client
                .status()
                .await
                .map_err(|e| fail(&me, e))?
                .runs
                .into_iter()
                .map(|r| r.id)
                .collect();
            let token = h.cancel_token();
            // Recorded when it is sent: how the run ends is the server's
            // story, and a long one may outlive this app.
            audit.done("run", &request.file, "", &Ok::<_, String>(()));
            let exec = client.exec(&request);
            tokio::pin!(exec);
            let mut found: Option<Run> = None;
            let mut tick = tokio::time::interval(TICK);
            tick.tick().await;
            let ended = loop {
                tokio::select! {
                    answer = &mut exec => break Some(answer),
                    _ = token.cancelled() => break None,
                    _ = tick.tick() => {
                        me.watch(&client, &before, kind, &name, &mut found).await;
                        if let Some(run) = &found {
                            h.set_message(run.status.clone());
                        }
                    }
                }
            };
            match ended {
                Some(Ok(web)) => {
                    // A run faster than one tick is found now.
                    me.watch(&client, &before, kind, &name, &mut found).await;
                    me.note(Note::RunEnded {
                        name,
                        ok: web.ok,
                        message: web.message.clone(),
                    });
                    if web.ok { Ok(()) } else { Err(web.message) }
                }
                Some(Err(e)) => Err(fail(&me, e)),
                None => {
                    // Cancel: dropping the call does not end the run on
                    // the server, so it is told to stop - once it has
                    // shown the run there is something to tell.
                    me.watch(&client, &before, kind, &name, &mut found).await;
                    match found {
                        Some(run) => {
                            me.stop_and_wait(&client, &run, &CancellationToken::new())
                                .await?;
                            Err("Cancelled: the run was stopped on the server".to_string())
                        }
                        None => {
                            me.note(Note::NothingToStop(name));
                            Err("Cancelled before the server showed the run".to_string())
                        }
                    }
                }
            }
        })
    }

    /// One look at the server while a run is out: the list is kept
    /// current, the run is picked once it appears, and its log follows.
    async fn watch(
        &self,
        client: &Client,
        before: &[String],
        kind: Kind,
        name: &str,
        found: &mut Option<Run>,
    ) {
        let Ok(status) = client.status().await else {
            return;
        };
        let seen = match found.as_ref() {
            Some(run) => status
                .runs
                .iter()
                .find(|r| r.kind == kind && r.id == run.id),
            None => new_run(before, &status.runs, kind, Some(name)),
        }
        .cloned();
        if let Some(run) = seen {
            if found.is_none() {
                self.shared.lock().select = Some((kind, run.id.clone(), run.name.clone()));
            }
            *found = Some(run);
        }
        self.take_status(Ok(status));
        self.follow_detail().await;
    }

    /// Stop a run as a Job: the server is told, then asked until it says
    /// the run has ended. Cancelling the Job stops the waiting only.
    pub fn stop(
        &self,
        jobs: &Jobs,
        run: Run,
        title: String,
        audit: hs_core::audit::Scope,
    ) -> JobHandle {
        let me = self.clone();
        jobs.spawn(title, "etl", move |h| async move {
            let client = me.client().await.map_err(|e| e.to_string())?;
            let r = me.stop_and_wait(&client, &run, &h.cancel_token()).await;
            audit.through("stop", &run.name, "", r)
        })
    }

    async fn stop_and_wait(
        &self,
        client: &Client,
        run: &Run,
        token: &CancellationToken,
    ) -> Result<(), String> {
        let web = match client.stop(run.kind, &run.name, &run.id).await {
            Ok(web) => web,
            Err(e) => {
                let said = e.to_string();
                self.note(Note::StopRefused(said.clone()));
                return Err(said);
            }
        };
        if !web.ok {
            self.note(Note::StopRefused(web.message.clone()));
            return Err(web.message);
        }
        for _ in 0..STOP_WAIT {
            if let Ok(status) = client.status().await {
                let ended = status
                    .runs
                    .iter()
                    .find(|r| r.kind == run.kind && r.id == run.id)
                    .is_none_or(|r| r.state.ended());
                self.take_status(Ok(status));
                self.follow_detail().await;
                if ended {
                    self.note(Note::Stopped(run.name.clone()));
                    return Ok(());
                }
            }
            tokio::select! {
                _ = token.cancelled() => return Err("Cancelled".to_string()),
                _ = tokio::time::sleep(TICK) => {}
            }
        }
        self.note(Note::StillRunning(run.name.clone()));
        Err("The server did not say the run has ended".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_log_keeps_its_newest_lines_and_counts_the_rest() {
        let mut log = Log::default();
        log.push("one\ntwo\n");
        log.push("three");
        assert_eq!(log.lines, vec!["one", "two", "three"]);
        assert_eq!(log.dropped, 0);
        let many: String = (0..LOG_CAP).map(|i| format!("line {i}\n")).collect();
        log.push(&many);
        assert_eq!(log.lines.len(), LOG_CAP);
        assert_eq!(log.dropped, 3);
        assert_eq!(log.lines[0], "line 0");
        assert_eq!(log.lines[LOG_CAP - 1], format!("line {}", LOG_CAP - 1));
    }
}
