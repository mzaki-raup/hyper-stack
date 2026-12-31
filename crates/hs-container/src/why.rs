//! Why a container restarted (docs/tools/containers.md, FEAT-0251): how
//! its last run ended, what it wrote before that, the events around it and
//! the memory it may have, read from Kubernetes or from an engine and put
//! into one answer.
//!
//! The answer ([`cause`]) is a pure function of what was read, so the
//! cases a healthy cluster does not have can be tested.

use k8s_openapi::api::core::v1::{ContainerStateTerminated, ContainerStatus, Pod, Probe};
use k8s_openapi::jiff::Timestamp;

use crate::cli::Engine;
use crate::k8s::{self, EventRow};
use crate::model::ContainerEvent;
use crate::run;

/// Lines of the log before the end, and the most bytes of them.
const LOG_LINES: u32 = 200;
const LOG_BYTES: usize = 256 * 1024;

/// The most a cluster is asked for: it cuts the end off, not the start,
/// so this is well past [`LOG_BYTES`].
const LOG_ASKED: i64 = 4 << 20;

/// How much earlier than a run's start an event may be stamped and still
/// be of that run: events carry whole seconds.
const SLACK: i64 = 5;

/// How a run ended. Times are Unix seconds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Exit {
    /// `None` when the engine no longer says.
    pub code: Option<i64>,
    /// The runtime's word for it: `OOMKilled`, `Error`, `StartError`.
    pub reason: String,
    pub message: String,
    pub started: Option<i64>,
    pub finished: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cause {
    /// No run of it has ended.
    Never,
    OutOfMemory,
    /// A liveness or startup probe failed; what it said.
    Probe(String),
    /// Killed, and an earlier run was killed because a probe failed: most
    /// likely this one too, though its own event was not kept.
    ProbeBefore(String),
    /// Its command could not be started: the runtime's reason.
    NotStarted(String),
    /// Asked to stop, or killed, by someone or something else.
    Killed,
    /// Its command ended by itself, with 0 or with an error.
    Ended(i64),
    Unknown,
}

/// One container's answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct One {
    pub name: String,
    pub restarts: i64,
    pub cause: Cause,
    pub exit: Option<Exit>,
    /// As written (`64Mi`); empty for no limit.
    pub memory: String,
    /// The probe that may restart it, or an engine's restart policy.
    pub probe: String,
    pub policy: String,
    /// An engine's health check: its state and what it said last.
    pub health: String,
    /// What the run that ended wrote last.
    pub log: Result<String, String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Why {
    pub containers: Vec<One>,
    /// Newest first.
    pub events: Vec<EventRow>,
    /// Why there are no events, when they could not be read.
    pub events_error: Option<String>,
}

/// The end of `text`, from the start of a line.
fn tail(text: String) -> String {
    if text.len() <= LOG_BYTES {
        return text;
    }
    let from = text.ceil_char_boundary(text.len() - LOG_BYTES);
    let end = &text[from..];
    end.split_once('\n').map_or(end, |(_, rest)| rest).into()
}

// --- Kubernetes --------------------------------------------------------

fn exit_of(t: &ContainerStateTerminated) -> Exit {
    Exit {
        code: Some(t.exit_code.into()),
        reason: t.reason.clone().unwrap_or_default(),
        message: t.message.clone().unwrap_or_default(),
        started: t.started_at.as_ref().map(|t| t.0.as_second()),
        finished: t.finished_at.as_ref().map(|t| t.0.as_second()),
    }
}

/// The run that ended last, and whether it is the one before the present
/// run (its log is then asked for as the previous one).
fn last_exit(c: &ContainerStatus) -> Option<(Exit, bool)> {
    let ended = |s: &Option<k8s_openapi::api::core::v1::ContainerState>| {
        s.as_ref()?.terminated.as_ref().map(exit_of)
    };
    ended(&c.state)
        .map(|e| (e, false))
        .or_else(|| ended(&c.last_state).map(|e| (e, true)))
}

/// Why container `name` of a pod ended, from how it ended and the pod's
/// events.
pub fn cause(name: &str, exit: Option<&Exit>, waiting: Option<&str>, events: &[EventRow]) -> Cause {
    let Some(exit) = exit else {
        return match waiting {
            Some(why) if !matches!(why, "ContainerCreating" | "PodInitializing") => {
                Cause::NotStarted(why.into())
            }
            _ => Cause::Never,
        };
    };
    if exit.reason == "OOMKilled" {
        return Cause::OutOfMemory;
    }
    // The kubelet's own words, of the run that ended: an event older than
    // its start is about an earlier one.
    let of_this_run = |e: &EventRow| match (e.at, exit.started) {
        (Some(at), Some(started)) => at >= started - SLACK,
        _ => true,
    };
    let by_probe = |e: &&EventRow| {
        e.reason == "Killing"
            && e.message.contains(&format!("Container {name} failed"))
            && e.message.contains("probe")
    };
    let kills = || events.iter().filter(by_probe);
    let said = |this_run: bool| {
        let mut all = events.iter().filter(|e| !this_run || of_this_run(e));
        all.find(|e| e.reason == "Unhealthy" && !e.message.starts_with("Readiness"))
            .map(|e| e.message.clone())
            .unwrap_or_default()
    };
    if kills().any(of_this_run) {
        return Cause::Probe(said(true));
    }
    match by_code(exit) {
        // The kubelet stops writing an event that repeats too often, so
        // after some restarts the last kill is no longer on record.
        Cause::Killed if kills().next().is_some() => Cause::ProbeBefore(said(false)),
        other => other,
    }
}

/// What the exit code and the runtime's word say by themselves.
fn by_code(exit: &Exit) -> Cause {
    if matches!(
        exit.reason.as_str(),
        "StartError" | "ContainerCannotRun" | "RunContainerError"
    ) {
        return Cause::NotStarted(exit.reason.clone());
    }
    match exit.code {
        // What a shell and the runtimes give for a command that is not
        // there or may not be run.
        Some(126 | 127) => Cause::NotStarted(exit.reason.clone()),
        Some(137 | 143) => Cause::Killed,
        Some(code) => Cause::Ended(code),
        None => Cause::Unknown,
    }
}

fn probe_text(what: &str, p: &Probe) -> String {
    use k8s_openapi::apimachinery::pkg::util::intstr::IntOrString;
    let port = |p: &IntOrString| match p {
        IntOrString::Int(n) => n.to_string(),
        IntOrString::String(s) => s.clone(),
    };
    let how = if let Some(h) = &p.http_get {
        format!(
            "GET {} :{}",
            h.path.as_deref().unwrap_or("/"),
            port(&h.port)
        )
    } else if let Some(t) = &p.tcp_socket {
        format!("TCP :{}", port(&t.port))
    } else if let Some(g) = &p.grpc {
        format!("gRPC :{}", g.port)
    } else if p.exec.is_some() {
        // Not its command line, which may carry a password.
        "exec".into()
    } else {
        String::new()
    };
    format!(
        "{what}: {how} · {}s × {}, {}s",
        p.period_seconds.unwrap_or(10),
        p.failure_threshold.unwrap_or(3),
        p.timeout_seconds.unwrap_or(1)
    )
}

/// Every container of a pod, in the pod's order, without its log.
pub fn of_pod(pod: &Pod, events: &[EventRow]) -> Vec<(One, Option<bool>)> {
    let Some(spec) = &pod.spec else {
        return Vec::new();
    };
    let status = pod.status.as_ref();
    let statuses = || {
        let of =
            |f: fn(&k8s_openapi::api::core::v1::PodStatus) -> &Option<Vec<ContainerStatus>>| {
                status.and_then(|s| f(s).as_ref()).into_iter().flatten()
            };
        of(|s| &s.init_container_statuses).chain(of(|s| &s.container_statuses))
    };
    let all = spec
        .init_containers
        .iter()
        .flatten()
        .chain(&spec.containers);
    all.map(|c| {
        let st = statuses().find(|s| s.name == c.name);
        let ended = st.and_then(last_exit);
        let waiting = st.and_then(|s| s.state.as_ref()?.waiting.as_ref()?.reason.as_deref());
        let probes = [
            ("Liveness", &c.liveness_probe),
            ("Startup", &c.startup_probe),
        ];
        let (exit, before) = match ended {
            Some((e, b)) => (Some(e), Some(b)),
            None => (None, None),
        };
        // An init container that did its work has nothing to explain.
        let done = spec
            .init_containers
            .iter()
            .flatten()
            .any(|i| i.name == c.name)
            && exit.as_ref().is_some_and(|e| e.code == Some(0));
        let one = One {
            name: c.name.clone(),
            restarts: st.map_or(0, |s| s.restart_count.into()),
            cause: if done {
                Cause::Never
            } else {
                cause(&c.name, exit.as_ref(), waiting, events)
            },
            memory: c
                .resources
                .as_ref()
                .and_then(|r| Some(r.limits.as_ref()?.get("memory")?.0.clone()))
                .unwrap_or_default(),
            probe: probes
                .iter()
                .filter_map(|(what, p)| Some(probe_text(what, p.as_ref()?)))
                .collect::<Vec<_>>()
                .join("; "),
            policy: spec.restart_policy.clone().unwrap_or_default(),
            health: String::new(),
            exit,
            log: Ok(String::new()),
        };
        (one, before)
    })
    .collect()
}

/// Read a pod's answer. The pod itself has to be readable; events or a log
/// that is not says so in its place.
pub async fn pod(client: &kube::Client, ns: &str, name: &str) -> k8s::Result<Why> {
    let (pod, events) = futures_util::join!(
        k8s::pod(client, ns, name),
        k8s::pod_events(client, ns, name)
    );
    let pod = pod?;
    let (events, events_error) = match events {
        Ok(e) => (e, None),
        Err(e) => (Vec::new(), Some(e.to_string())),
    };
    let reads = of_pod(&pod, &events)
        .into_iter()
        .map(|(mut one, before)| async move {
            if let Some(before) = before {
                one.log = k8s::log_before(
                    client,
                    ns,
                    name,
                    &one.name,
                    before,
                    LOG_LINES.into(),
                    LOG_ASKED,
                )
                .await
                .map(tail)
                .map_err(|e| e.to_string());
            }
            one
        });
    Ok(Why {
        containers: futures_util::future::join_all(reads).await,
        events,
        events_error,
    })
}

// --- Docker and Podman -------------------------------------------------

/// What `inspect` is asked for. Never the whole document: it holds the
/// container's environment, and with it its passwords.
pub(crate) const INSPECT: &str = "{{json .State}} {{json .RestartCount}} {{json .HostConfig.Memory}} {{json .HostConfig.RestartPolicy}}";

/// An engine's `0001-01-01T00:00:00Z` is a time that never was.
fn seconds(v: &serde_json::Value, key: &str) -> Option<i64> {
    let t: Timestamp = v.get(key)?.as_str()?.parse().ok()?;
    Some(t.as_second()).filter(|t| *t > 0)
}

fn bytes_text(n: i64) -> String {
    const MIB: i64 = 1 << 20;
    match n {
        0 => String::new(),
        n if n % MIB == 0 => format!("{} MiB", n / MIB),
        n => format!("{n} B"),
    }
}

/// The answer in what an engine said: `inspected` is the output of
/// [`INSPECT`], `events` the container's, oldest first.
pub fn of_container(name: &str, inspected: &str, events: &[ContainerEvent]) -> Option<One> {
    let mut parts = serde_json::Deserializer::from_str(inspected).into_iter();
    let mut next = || -> Option<serde_json::Value> { parts.next()?.ok() };
    let (state, restarts, memory, policy) = (next()?, next()?, next()?, next()?);
    let word = |v: &serde_json::Value, key: &str| -> String {
        v.get(key).and_then(|v| v.as_str()).unwrap_or("").into()
    };
    let running = matches!(word(&state, "Status").as_str(), "running" | "paused");
    let finished = seconds(&state, "FinishedAt");
    // A running container's state is of this run: how the last one ended
    // is only in its events.
    let died = events.iter().rposition(|e| e.action == "die");
    let since = |i: usize| {
        let from = events[..i].iter().rposition(|e| e.action == "start");
        &events[from.unwrap_or(0)..i]
    };
    let run = died.map(since).unwrap_or_default();
    let had = |what: &str| run.iter().any(|e| e.action == what);
    let oom = had("oom") || (!running && state["OOMKilled"].as_bool() == Some(true));
    let code = if running {
        died.and_then(|i| events[i].exit_code)
    } else {
        state["ExitCode"].as_i64()
    };
    let exit = finished.map(|finished| Exit {
        code,
        reason: if oom {
            "OOMKilled".into()
        } else {
            String::new()
        },
        message: word(&state, "Error"),
        started: if running {
            None
        } else {
            seconds(&state, "StartedAt")
        },
        finished: Some(finished),
    });
    let created = word(&state, "Status") == "created";
    let cause = match &exit {
        None if created && !word(&state, "Error").is_empty() => {
            Cause::NotStarted(word(&state, "Error"))
        }
        None => Cause::Never,
        Some(_) if oom => Cause::OutOfMemory,
        // `stop`, `restart` and `kill` send a signal, and say so before
        // the end; a program may well answer it with 0.
        Some(_) if had("kill") => Cause::Killed,
        Some(e) if !e.message.is_empty() => Cause::NotStarted(e.message.clone()),
        Some(e) => by_code(e),
    };
    let health = state.get("Health").filter(|h| !h.is_null());
    let said = health
        .and_then(|h| h.get("Log")?.as_array()?.last()?.get("Output")?.as_str())
        .map(|t| t.trim().chars().take(500).collect::<String>())
        .unwrap_or_default();
    let health = health.map(|h| word(h, "Status")).unwrap_or_default();
    let retries = policy["MaximumRetryCount"].as_i64().unwrap_or(0);
    Some(One {
        name: name.into(),
        restarts: restarts.as_i64().unwrap_or(0),
        cause,
        exit,
        memory: bytes_text(memory.as_i64().unwrap_or(0)),
        probe: String::new(),
        policy: match (word(&policy, "Name"), retries) {
            (name, 0) => name,
            (name, n) => format!("{name}:{n}"),
        },
        health: match (health.as_str(), said.as_str()) {
            ("none", _) => String::new(),
            (_, "") => health,
            _ => format!("{health}: {said}"),
        },
        log: Ok(String::new()),
    })
}

/// Read a container's answer from its engine. Waits for the engine: never
/// on the UI thread.
pub fn container(engine: &Engine, id: &str, name: &str) -> run::Result<Why> {
    let env = engine.env();
    let inspected = run::output(&engine.inspect_run(id), &env)?;
    let now = Timestamp::now().as_second();
    // An engine keeps its newest events only, whatever is asked for.
    let read = run::output(&engine.events_of(id, now - 7 * 24 * 3600, now), &env)
        .map(|t| crate::model::parse_container_events(&t));
    let (events, events_error) = match read {
        Ok(e) => (e, None),
        Err(e) => (Vec::new(), Some(e.to_string())),
    };
    let Some(mut one) = of_container(name, &inspected, &events) else {
        return Err(run::Error::Refused(inspected.chars().take(300).collect()));
    };
    let run = one.exit.as_ref();
    if let Some((start, end)) = run.and_then(|e| Some((e.started, e.finished?))) {
        // Its log goes on across restarts: up to the end of that run, and
        // from its start where that is still known.
        let log = engine.log_between(id, start.unwrap_or(0), end + 1, LOG_LINES);
        one.log = run::output_with_stderr(&log, &env)
            .map(tail)
            .map_err(|e| e.to_string());
    }
    let rows = events
        .iter()
        .rev()
        .filter(|e| !e.action.starts_with("exec_"))
        .take(100)
        .map(|e| {
            let at = e.at_ms / 1000;
            let code = e.exit_code.map(|c| format!("exit code {c}"));
            EventRow {
                reason: e.action.clone(),
                message: code.unwrap_or_default(),
                object: e.name.clone(),
                count: 1,
                age: k8s::short_age((now - at).max(1)),
                at: Some(at),
                warning: matches!(e.action.as_str(), "die" | "oom" | "kill"),
                ..Default::default()
            }
        })
        .collect();
    Ok(Why {
        containers: vec![one],
        events: rows,
        events_error,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(at: i64, reason: &str, message: &str) -> EventRow {
        EventRow {
            at: Some(at),
            reason: reason.into(),
            message: message.into(),
            ..Default::default()
        }
    }

    fn pod_yaml(last: &str) -> Pod {
        serde_json::from_value(serde_json::json!({
            "spec": {
                "restartPolicy": "Always",
                "initContainers": [{ "name": "prepare" }],
                "containers": [
                    { "name": "web",
                      "resources": { "limits": { "memory": "64Mi" } },
                      "livenessProbe": { "httpGet": { "path": "/up", "port": 8080 }, "periodSeconds": 5 } },
                    { "name": "side" },
                ],
            },
            "status": {
                "initContainerStatuses": [{
                    "name": "prepare", "ready": true, "restartCount": 0, "image": "", "imageID": "",
                    "state": { "terminated": { "exitCode": 0, "reason": "Completed" } },
                }],
                "containerStatuses": [
                    { "name": "web", "ready": false, "restartCount": 4, "image": "", "imageID": "",
                      "state": { "waiting": { "reason": "CrashLoopBackOff" } },
                      "lastState": { "terminated": serde_json::from_str::<serde_json::Value>(last).unwrap() } },
                    { "name": "side", "ready": true, "restartCount": 0, "image": "", "imageID": "",
                      "state": { "running": {} } },
                ],
            },
        }))
        .unwrap()
    }

    #[test]
    fn a_pod_that_ran_out_of_memory() {
        let pod = pod_yaml(r#"{ "exitCode": 137, "reason": "OOMKilled" }"#);
        let all = of_pod(&pod, &[]);
        let names: Vec<_> = all.iter().map(|(o, _)| o.name.as_str()).collect();
        assert_eq!(names, ["prepare", "web", "side"]);
        let (web, before) = &all[1];
        assert_eq!((&web.cause, *before), (&Cause::OutOfMemory, Some(true)));
        assert_eq!((web.memory.as_str(), web.restarts), ("64Mi", 4));
        assert_eq!(web.probe, "Liveness: GET /up :8080 · 5s × 3, 1s");
        // The others have nothing to explain.
        assert_eq!(
            (&all[0].0.cause, &all[2].0.cause),
            (&Cause::Never, &Cause::Never)
        );
    }

    #[test]
    fn a_pod_whose_command_fails() {
        for (code, want) in [
            (3, Cause::Ended(3)),
            (0, Cause::Ended(0)),
            (127, Cause::NotStarted("Error".into())),
            (137, Cause::Killed),
        ] {
            let pod = pod_yaml(&format!(r#"{{ "exitCode": {code}, "reason": "Error" }}"#));
            assert_eq!(of_pod(&pod, &[])[1].0.cause, want);
        }
    }

    #[test]
    fn a_pod_whose_probe_fails() {
        let last = r#"{ "exitCode": 137, "reason": "Error",
            "startedAt": "2026-12-30T10:00:00Z", "finishedAt": "2026-12-30T10:01:00Z" }"#;
        let started = 1_798_624_800;
        let killing = "Container web failed liveness probe, will be restarted";
        let said = "Liveness probe failed: HTTP probe failed with statuscode: 500";
        let events = [
            event(started + 30, "Killing", killing),
            event(started + 29, "Unhealthy", "Readiness probe failed: x"),
            event(started + 28, "Unhealthy", said),
        ];
        let pod = pod_yaml(last);
        let exit = of_pod(&pod, &events)[1].0.exit.clone().unwrap();
        assert_eq!(exit.started, Some(started));
        assert_eq!(of_pod(&pod, &events)[1].0.cause, Cause::Probe(said.into()));
        // The same words about a run before this one only make it likely,
        // and those about another container say nothing.
        let old = [event(started - 60, "Killing", killing)];
        assert_eq!(
            of_pod(&pod, &old)[1].0.cause,
            Cause::ProbeBefore(String::new())
        );
        let other = [event(
            started + 30,
            "Killing",
            "Container side failed liveness probe",
        )];
        assert_eq!(of_pod(&pod, &other)[1].0.cause, Cause::Killed);
    }

    #[test]
    fn a_pod_that_never_started_says_what_it_waits_for() {
        let waits = |w| cause("web", None, Some(w), &[]);
        assert_eq!(
            waits("ErrImagePull"),
            Cause::NotStarted("ErrImagePull".into())
        );
        assert_eq!(waits("ContainerCreating"), Cause::Never);
    }

    fn engine_event(action: &str, exit_code: Option<i64>) -> ContainerEvent {
        ContainerEvent {
            action: action.into(),
            exit_code,
            ..Default::default()
        }
    }

    const RUNNING: &str = r#"{"Status":"running","OOMKilled":false,"ExitCode":0,"Error":"",
        "StartedAt":"2026-12-30T10:02:00.5Z","FinishedAt":"2026-12-30T10:01:59.1Z"}
        4 67108864 {"Name":"on-failure","MaximumRetryCount":5}"#;

    #[test]
    fn a_container_an_engine_restarted() {
        let start = || engine_event("start", None);
        for (events, want, code) in [
            (
                vec![
                    start(),
                    engine_event("oom", None),
                    engine_event("die", Some(137)),
                    start(),
                ],
                Cause::OutOfMemory,
                Some(137),
            ),
            (
                vec![start(), engine_event("die", Some(3)), start()],
                Cause::Ended(3),
                Some(3),
            ),
            // `docker restart`, of a program that ends well when asked.
            (
                vec![
                    start(),
                    engine_event("kill", None),
                    engine_event("die", Some(0)),
                    start(),
                ],
                Cause::Killed,
                Some(0),
            ),
            // Out of memory a run earlier than the last.
            (
                vec![
                    start(),
                    engine_event("oom", None),
                    engine_event("die", Some(137)),
                    start(),
                    engine_event("die", Some(1)),
                ],
                Cause::Ended(1),
                Some(1),
            ),
            (vec![], Cause::Unknown, None),
        ] {
            let one = of_container("web", RUNNING, &events).unwrap();
            assert_eq!((one.cause, one.exit.unwrap().code), (want, code));
            assert_eq!((one.restarts, one.memory.as_str()), (4, "64 MiB"));
            assert_eq!(one.policy, "on-failure:5");
        }
    }

    #[test]
    fn a_container_that_ended_says_so_itself() {
        let ended = r#"{"Status":"exited","OOMKilled":true,"ExitCode":137,"Error":"",
            "StartedAt":"2026-12-30T10:00:00Z","FinishedAt":"2026-12-30T10:01:00Z",
            "Health":{"Status":"unhealthy","Log":[{"Output":"old"},{"Output":"refused\n"}]}}
            0 0 {"Name":"no","MaximumRetryCount":0}"#;
        let one = of_container("web", ended, &[]).unwrap();
        assert_eq!((one.cause, one.memory.as_str()), (Cause::OutOfMemory, ""));
        assert_eq!(one.health, "unhealthy: refused");
        let never = r#"{"Status":"created","ExitCode":127,"Error":"exec: \"x\": not found",
            "StartedAt":"0001-01-01T00:00:00Z","FinishedAt":"0001-01-01T00:00:00Z"} 0 0 {}"#;
        let one = of_container("web", never, &[]).unwrap();
        assert_eq!(
            one.cause,
            Cause::NotStarted("exec: \"x\": not found".into())
        );
        assert!(of_container("web", "Error: No such object", &[]).is_none());
    }

    #[test]
    fn a_long_log_keeps_its_end() {
        let text = format!("{}\nlast", "é".repeat(LOG_BYTES));
        assert_eq!(tail(text), "last");
    }
}
