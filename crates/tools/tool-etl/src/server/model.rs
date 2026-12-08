//! What a Hop Server answers (`docs/tools/etl.md` §4.9.2), read
//! tolerantly: the web services were never a published contract, so a
//! field that is missing or shaped differently is a fact about the
//! server's version, not an error. Nothing here touches the network.

use std::io::Read;

use base64::Engine;
use chrono::{DateTime, Utc};
use serde_json::Value;

/// A pipeline or a workflow.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Pipeline,
    Workflow,
}

impl Kind {
    /// The kind a project file is run as, by its extension.
    pub fn of_path(path: &str) -> Option<Kind> {
        let lower = path.to_ascii_lowercase();
        if lower.ends_with(".hpl") {
            Some(Kind::Pipeline)
        } else if lower.ends_with(".hwf") {
            Some(Kind::Workflow)
        } else {
            None
        }
    }
}

/// How a run stands, from the server's flags first and its words second:
/// the words are free text ("Finished (with errors)", "Stopped").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Waiting,
    Running,
    Paused,
    Finished,
    Failed,
    Stopped,
    Unknown,
}

impl State {
    /// Whether the run is over.
    pub fn ended(self) -> bool {
        matches!(self, State::Finished | State::Failed | State::Stopped)
    }
}

/// One pipeline or workflow the server holds.
#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    pub kind: Kind,
    pub id: String,
    pub name: String,
    /// The server's own words for the status.
    pub status: String,
    pub state: State,
    pub error: String,
    pub started: Option<DateTime<Utc>>,
    pub ended: Option<DateTime<Utc>>,
    pub errors: u64,
}

/// `/hop/status`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ServerStatus {
    pub status: String,
    pub runs: Vec<Run>,
    pub memory_free: Option<u64>,
    pub memory_total: Option<u64>,
    pub cpu_cores: Option<u64>,
    pub load_avg: Option<f64>,
    pub uptime_ms: Option<u64>,
    pub threads: Option<u64>,
    pub os: String,
}

/// One row of a run's own table: a pipeline's transform or a workflow's
/// action. The figures are kept as the server wrote them.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Part {
    pub name: String,
    pub copy: String,
    pub read: u64,
    pub written: u64,
    pub input: u64,
    pub output: u64,
    pub updated: u64,
    pub rejected: u64,
    pub errors: u64,
    pub status: String,
    pub seconds: String,
    pub speed: String,
}

/// `/hop/pipelineStatus` or `/hop/workflowStatus`.
#[derive(Debug, Clone, PartialEq)]
pub struct RunDetail {
    pub run: Run,
    pub parts: Vec<Part>,
    /// The log lines this answer carried, decoded.
    pub log: String,
    /// The line number to ask from next time.
    pub next_line: u64,
}

/// The `webresult` an exec or a stop answers with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebResult {
    pub ok: bool,
    pub message: String,
    pub id: String,
}

/// Why an answer could not be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unreadable {
    /// The server answered something that is not JSON: an older server's
    /// HTML page, or its "could not be found" page.
    NotJson(String),
    /// JSON, but not the object this call returns.
    Shape,
}

fn object(body: &str) -> Result<Value, Unreadable> {
    match serde_json::from_str::<Value>(body) {
        Ok(v) if v.is_object() => Ok(v),
        Ok(_) => Err(Unreadable::Shape),
        Err(_) => Err(Unreadable::NotJson(plain(body))),
    }
}

/// An HTML or XML answer as the sentence it holds, short enough to show.
pub fn plain(body: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for c in body.chars() {
        match c {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                out.push(' ');
            }
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    sentence(
        &out.replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&amp;", "&"),
    )
}

/// A server's message on one line, without the Java stack trace that
/// follows it, short enough to show.
fn sentence(message: &str) -> String {
    let flat = message.split_whitespace().collect::<Vec<_>>().join(" ");
    let cut = flat.split(" at org.").next().unwrap_or(&flat).trim();
    cut.chars().take(400).collect()
}

fn text(v: &Value, key: &str) -> String {
    match v.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

fn number(v: &Value, key: &str) -> Option<u64> {
    match v.get(key)? {
        Value::Number(n) => n.as_u64().or_else(|| n.as_f64().map(|f| f.max(0.0) as u64)),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn flag(v: &Value, key: &str) -> bool {
    matches!(v.get(key), Some(Value::Bool(true)))
}

fn date(v: &Value, key: &str) -> Option<DateTime<Utc>> {
    let s = v.get(key)?.as_str()?;
    DateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S%.f%z")
        .or_else(|_| DateTime::parse_from_rfc3339(s))
        .ok()
        .map(|d| d.with_timezone(&Utc))
}

fn state(v: &Value, status: &str, errors: u64) -> State {
    let words = status.to_ascii_lowercase();
    if flag(v, "stopped") || words.contains("stopped") || words.contains("halt") {
        State::Stopped
    } else if flag(v, "paused") || words.contains("paused") {
        State::Paused
    } else if flag(v, "finished") || words.contains("finished") {
        if errors > 0 || words.contains("error") {
            State::Failed
        } else {
            State::Finished
        }
    } else if flag(v, "running") || words.contains("running") {
        State::Running
    } else if flag(v, "waiting") || words.contains("waiting") {
        State::Waiting
    } else if words.contains("error") || words.contains("fail") {
        State::Failed
    } else {
        State::Unknown
    }
}

fn run(kind: Kind, v: &Value) -> Run {
    let name = match kind {
        Kind::Pipeline => text(v, "pipelineName"),
        Kind::Workflow => text(v, "workflowName"),
    };
    let status = text(v, "statusDescription");
    let errors = number(v, "nrTransformErrors")
        .or_else(|| v.get("result").and_then(|r| number(r, "nrErrors")))
        .unwrap_or(0);
    Run {
        kind,
        id: text(v, "id"),
        name,
        state: state(v, &status, errors),
        status,
        error: text(v, "errorDescription"),
        started: date(v, "executionStartDate"),
        ended: date(v, "executionEndDate"),
        errors,
    }
}

fn list<'a>(v: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    v.get(key).and_then(Value::as_array).into_iter().flatten()
}

/// `/hop/status/?json=Y`, newest run first.
pub fn status(body: &str) -> Result<ServerStatus, Unreadable> {
    let v = object(body)?;
    if v.get("statusDescription").is_none() {
        return Err(Unreadable::Shape);
    }
    let mut runs: Vec<Run> = list(&v, "pipelineStatusList")
        .map(|p| run(Kind::Pipeline, p))
        .chain(list(&v, "workflowStatusList").map(|w| run(Kind::Workflow, w)))
        .collect();
    runs.sort_by(|a, b| b.started.cmp(&a.started).then_with(|| a.name.cmp(&b.name)));
    let os = [text(&v, "osName"), text(&v, "osArchitecture")]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    Ok(ServerStatus {
        status: text(&v, "statusDescription"),
        runs,
        memory_free: number(&v, "memoryFree"),
        memory_total: number(&v, "memoryTotal"),
        cpu_cores: number(&v, "cpuCores"),
        load_avg: v.get("loadAvg").and_then(Value::as_f64),
        uptime_ms: number(&v, "uptime"),
        threads: number(&v, "threadCount"),
        os,
    })
}

/// The log a status answer carries: gzip, then base64. An answer with no
/// log, or one that will not decode, is an empty log.
pub fn decode_log(encoded: &str) -> String {
    let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(encoded.trim()) else {
        return String::new();
    };
    let mut out = String::new();
    // A log is text; a server that sent something else gets nothing shown.
    let _ = flate2::read::GzDecoder::new(bytes.as_slice()).read_to_string(&mut out);
    out
}

/// `/hop/pipelineStatus` or `/hop/workflowStatus` with `json=Y`.
pub fn run_detail(kind: Kind, body: &str) -> Result<RunDetail, Unreadable> {
    let v = object(body)?;
    if v.get("statusDescription").is_none() {
        return Err(Unreadable::Shape);
    }
    let parts = match kind {
        Kind::Pipeline => list(&v, "transformStatusList")
            .map(|t| Part {
                name: text(t, "transformName"),
                copy: text(t, "copy"),
                read: number(t, "linesRead").unwrap_or(0),
                written: number(t, "linesWritten").unwrap_or(0),
                input: number(t, "linesInput").unwrap_or(0),
                output: number(t, "linesOutput").unwrap_or(0),
                updated: number(t, "linesUpdated").unwrap_or(0),
                rejected: number(t, "linesRejected").unwrap_or(0),
                errors: number(t, "errors").unwrap_or(0),
                status: text(t, "statusDescription"),
                seconds: text(t, "seconds"),
                speed: text(t, "speed").trim().to_string(),
            })
            .collect(),
        Kind::Workflow => list(&v, "actionStatusList")
            .map(|a| {
                let r = a.get("result").cloned().unwrap_or(Value::Null);
                Part {
                    name: text(a, "name"),
                    read: number(&r, "nrLinesRead").unwrap_or(0),
                    written: number(&r, "nrLinesWritten").unwrap_or(0),
                    input: number(&r, "nrLinesInput").unwrap_or(0),
                    output: number(&r, "nrLinesOutput").unwrap_or(0),
                    updated: number(&r, "nrLinesUpdated").unwrap_or(0),
                    rejected: number(&r, "nrLinesRejected").unwrap_or(0),
                    errors: number(&r, "nrErrors").unwrap_or(0),
                    status: text(a, "status"),
                    ..Default::default()
                }
            })
            .collect(),
    };
    Ok(RunDetail {
        run: run(kind, &v),
        parts,
        log: v
            .get("loggingString")
            .and_then(Value::as_str)
            .map(decode_log)
            .unwrap_or_default(),
        next_line: number(&v, "lastLoggingLineNr").unwrap_or(0),
    })
}

/// An exec's or a stop's answer. A run that failed answers the same
/// object with HTTP 500 and a stack trace in its message; anything that
/// is not that object is a failure in the server's own words.
pub fn web_result(body: &str) -> WebResult {
    match serde_json::from_str::<Value>(body) {
        Ok(v) if v.is_object() => WebResult {
            ok: text(&v, "result").eq_ignore_ascii_case("OK"),
            message: sentence(&text(&v, "message")),
            id: text(&v, "id"),
        },
        _ => WebResult {
            ok: false,
            message: plain(body),
            id: String::new(),
        },
    }
}

/// A list of names from the JSON API (`/hop/api/v1/metadata/list/...`),
/// sorted; anything else is no list.
pub fn names(body: &str) -> Vec<String> {
    let mut out: Vec<String> = serde_json::from_str::<Vec<String>>(body).unwrap_or_default();
    out.sort_by_key(|s| s.to_lowercase());
    out
}

/// The run that appeared since `before` was taken: the one of `kind`
/// and, when the server names runs after their file, of `name` - how a
/// run is found when the call that started it returns no id (§4.9.4).
pub fn new_run<'a>(
    before: &[String],
    now: &'a [Run],
    kind: Kind,
    name: Option<&str>,
) -> Option<&'a Run> {
    let fresh = |r: &&Run| r.kind == kind && !before.contains(&r.id);
    name.and_then(|n| now.iter().filter(fresh).find(|r| r.name == n))
        .or_else(|| now.iter().find(fresh))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> String {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/hop-server")
            .join(name);
        std::fs::read_to_string(path).expect("the recorded answer")
    }

    #[test]
    fn the_status_page_lists_pipelines_and_workflows_newest_first() {
        let s = status(&fixture("status.json")).expect("a status");
        assert_eq!(s.status, "Online");
        assert!(s.cpu_cores.is_some() && s.memory_total > s.memory_free);
        assert_eq!(s.os, "Linux amd64");
        let kinds: Vec<Kind> = s.runs.iter().map(|r| r.kind).collect();
        assert!(kinds.contains(&Kind::Pipeline) && kinds.contains(&Kind::Workflow));
        assert!(s.runs.iter().all(|r| r.state == State::Finished));
        assert!(
            s.runs
                .iter()
                .all(|r| !r.id.is_empty() && r.started.is_some())
        );
        assert!(
            s.runs.windows(2).all(|w| w[0].started >= w[1].started),
            "newest first"
        );
        assert_eq!(s.runs[0].name, "add-constants");
    }

    #[test]
    fn a_pipeline_run_has_its_transforms_and_its_log_decoded() {
        let d = run_detail(Kind::Pipeline, &fixture("pipeline-status.json")).expect("a run");
        assert_eq!(d.run.name, "add-constants");
        assert_eq!(d.run.state, State::Finished);
        assert_eq!(d.parts.len(), 2);
        assert_eq!(d.parts[1].name, "add constants");
        assert_eq!((d.parts[1].read, d.parts[1].written), (1, 1));
        assert_eq!(d.parts[1].speed, "250", "the padding is trimmed");
        assert!(
            d.log
                .contains("Execution started for pipeline [add-constants]")
        );
        assert!(d.next_line > 0);
        // Asked from a later line, only the lines after it come back.
        let rest =
            run_detail(Kind::Pipeline, &fixture("pipeline-status-from.json")).expect("a run");
        assert!(!rest.log.contains("Execution started"));
        assert!(rest.log.contains("Pipeline duration"));
        assert_eq!(rest.next_line, d.next_line);
    }

    #[test]
    fn a_workflow_run_has_its_actions() {
        let d = run_detail(Kind::Workflow, &fixture("workflow-status.json")).expect("a run");
        assert_eq!(d.run.kind, Kind::Workflow);
        assert_eq!(d.run.name, "parallel-workflow");
        assert_eq!(d.parts[0].name, "Start");
        assert_eq!(d.parts[0].status, "FINISHED");
        assert!(d.parts.iter().any(|p| p.read == 100 && p.written == 100));
        assert!(d.log.contains("parallel-workflow"));
    }

    /// Version gating (§4.9.2): an answer that is not the JSON this call
    /// returns is told apart, in words a user can read, and never a panic.
    #[test]
    fn an_answer_that_is_not_json_is_a_fact_about_the_server() {
        let not_found = fixture("not-found.html");
        assert_eq!(
            run_detail(Kind::Pipeline, &not_found),
            Err(Unreadable::NotJson(
                "Pipeline [nope] could not be found. Back to the status page".into()
            ))
        );
        assert!(matches!(
            status(&fixture("unauthorised.html")),
            Err(Unreadable::NotJson(_))
        ));
        assert_eq!(status("[]"), Err(Unreadable::Shape));
        assert_eq!(status("{\"something\":\"else\"}"), Err(Unreadable::Shape));
        // Fields that are missing or of another type read as empty.
        let odd = status("{\"statusDescription\":\"Online\",\"pipelineStatusList\":[{\"id\":7}],\"memoryFree\":\"12\"}")
            .expect("still a status");
        assert_eq!(odd.runs[0].id, "7");
        assert_eq!(odd.runs[0].state, State::Unknown);
        assert_eq!(odd.memory_free, Some(12));
        assert_eq!(decode_log("not base64 at all"), "");
    }

    #[test]
    fn a_state_follows_the_flags_and_then_the_words() {
        let s = |json: &str| {
            let v: Value = serde_json::from_str(json).expect("json");
            run(Kind::Pipeline, &v).state
        };
        assert_eq!(
            s(r#"{"statusDescription":"Running","running":true}"#),
            State::Running
        );
        assert_eq!(
            s(r#"{"statusDescription":"Stopped","stopped":true,"finished":true}"#),
            State::Stopped
        );
        assert_eq!(
            s(r#"{"statusDescription":"Finished (with errors)","finished":true}"#),
            State::Failed
        );
        assert_eq!(
            s(r#"{"statusDescription":"Finished","finished":true,"nrTransformErrors":2}"#),
            State::Failed
        );
        assert_eq!(
            s(r#"{"statusDescription":"Paused","paused":true,"running":true}"#),
            State::Paused
        );
        assert_eq!(s(r#"{"statusDescription":"Waiting"}"#), State::Waiting);
        assert!(State::Stopped.ended() && !State::Running.ended());
    }

    #[test]
    fn an_exec_and_a_stop_answer_ok_or_error() {
        let ok = web_result(&fixture("exec-pipeline.json"));
        assert!(ok.ok);
        assert_eq!(ok.message, "Pipeline executed successfully");
        assert_eq!(ok.id, "", "an exec names no run");
        let stop = web_result(&fixture("stop-pipeline.json"));
        assert!(stop.ok && !stop.id.is_empty());
        let gone = web_result(&fixture("stop-missing.json"));
        assert!(!gone.ok);
        assert_eq!(gone.message, "Pipeline [nope] could not be found.");
        // A failed run answers with a stack trace; only its sentence is kept.
        let failed = web_result(&fixture("exec-missing.json"));
        assert!(!failed.ok);
        assert!(
            failed.message.contains("transforms/nope.hpl is invalid"),
            "{}",
            failed.message
        );
        assert!(
            !failed.message.contains("PipelineMeta.java"),
            "{}",
            failed.message
        );
        let page = web_result(&fixture("unauthorised.html"));
        assert!(!page.ok && !page.message.contains('<'), "{}", page.message);
    }

    #[test]
    fn the_run_an_exec_started_is_the_one_that_was_not_there() {
        let s = status(&fixture("status.json")).expect("a status");
        let all: Vec<String> = s.runs.iter().map(|r| r.id.clone()).collect();
        assert!(new_run(&all, &s.runs, Kind::Pipeline, Some("add-constants")).is_none());
        let pipeline = s
            .runs
            .iter()
            .find(|r| r.kind == Kind::Pipeline)
            .expect("one");
        let before: Vec<String> = all.iter().filter(|i| **i != pipeline.id).cloned().collect();
        assert_eq!(
            new_run(&before, &s.runs, Kind::Pipeline, Some("add-constants")).map(|r| &r.id),
            Some(&pipeline.id)
        );
        // A name the server did not use still finds the new run of the kind.
        assert_eq!(
            new_run(&before, &s.runs, Kind::Pipeline, Some("other")).map(|r| &r.id),
            Some(&pipeline.id)
        );
        assert!(new_run(&before, &s.runs, Kind::Workflow, None).is_none());
    }

    #[test]
    fn the_json_api_lists_names() {
        assert!(names(&fixture("api-v1.json")).contains(&"pipeline-run-configuration".to_string()));
        assert!(names("{\"error\":\"HTTP 404 Not Found\"}").is_empty());
        assert_eq!(names("[\"local\",\"Direct\"]"), vec!["Direct", "local"]);
    }
}
