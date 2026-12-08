//! The calls a Hop Server answers (`docs/tools/etl.md` §4.9.2). Every
//! call is a GET on the web services under `/hop`; the answers are read
//! by [`super::model`]. Built and used on the runtime, never on the UI
//! thread.

use std::time::Duration;

use hs_core::service_auth::TokenAs;
use hs_core::service_http::{Http, seg, transport_error};
use reqwest::{Method, StatusCode};

use super::model::{self, Kind, RunDetail, ServerStatus, Unreadable, WebResult};
use super::profile::{ConnectConfig, TIMEOUT};

/// `execPipeline` answers only when the run has ended, so its request
/// waits as long as a run may take; Cancel is what ends it sooner.
const RUN_TIMEOUT: Duration = Duration::from_secs(24 * 60 * 60);

/// Hop's log levels, as the server names them; Basic is the default.
pub const LOG_LEVELS: &[&str] = &[
    "Nothing", "Error", "Minimal", "Basic", "Detailed", "Debug", "Rowlevel",
];

/// Why a call gave nothing to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// 401: the credential is missing or wrong.
    Unauthorised,
    /// The server answered, but not in the JSON this call returns: an
    /// older server, or its own "could not be found" page (its words).
    NotJson(String),
    /// The server could not be reached, or refused (in words).
    Other(String),
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Failure::Unauthorised => f.write_str(
                "the server refused the sign-in (401); check the user name and password",
            ),
            Failure::NotJson(said) if said.is_empty() => {
                f.write_str("the server did not answer in JSON")
            }
            Failure::NotJson(said) => f.write_str(said),
            Failure::Other(e) => f.write_str(e),
        }
    }
}

impl From<Unreadable> for Failure {
    fn from(u: Unreadable) -> Self {
        match u {
            Unreadable::NotJson(said) => Failure::NotJson(said),
            Unreadable::Shape => Failure::NotJson(String::new()),
        }
    }
}

/// What Test Connection found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tested {
    pub status: String,
    pub pipelines: usize,
    pub workflows: usize,
    pub json_api: bool,
}

/// What Run sends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunRequest {
    pub kind: Kind,
    /// A path inside the server's project, or one that already starts
    /// with a variable or at the root.
    pub file: String,
    pub run_config: String,
    pub level: String,
    pub params: Vec<(String, String)>,
}

/// The file as the server is told it: its own copy, under the project
/// the server was started with (§4.9.4).
pub fn server_path(file: &str) -> String {
    let file = file.trim().replace('\\', "/");
    if file.starts_with("${") || file.starts_with('/') {
        file
    } else {
        format!("${{PROJECT_HOME}}/{file}")
    }
}

/// The name the server gives a run: the file's name without its extension.
pub fn run_name(file: &str) -> String {
    let file = file.trim().replace('\\', "/");
    let base = file.rsplit('/').next().unwrap_or(&file);
    base.rsplit_once('.')
        .map_or(base, |(stem, _)| stem)
        .to_string()
}

impl RunRequest {
    /// The call's path and query. Parameters travel as query parameters
    /// of their own; one named like a field of the call is left out
    /// rather than change the call.
    pub fn call(&self) -> (&'static str, Vec<(String, String)>) {
        let (path, file_key) = match self.kind {
            Kind::Pipeline => ("/hop/execPipeline/", "pipeline"),
            Kind::Workflow => ("/hop/execWorkflow/", "workflow"),
        };
        let mut query = vec![(file_key.to_string(), server_path(&self.file))];
        if !self.run_config.trim().is_empty() {
            query.push(("runConfig".into(), self.run_config.trim().to_string()));
        }
        if !self.level.trim().is_empty() {
            query.push(("level".into(), self.level.trim().to_string()));
        }
        query.push(("json".into(), "Y".into()));
        const RESERVED: &[&str] = &["pipeline", "workflow", "runconfig", "level", "json"];
        for (k, v) in &self.params {
            let k = k.trim();
            if !k.is_empty() && !RESERVED.contains(&k.to_ascii_lowercase().as_str()) {
                query.push((k.to_string(), v.clone()));
            }
        }
        (path, query)
    }
}

#[derive(Clone)]
pub struct Client {
    http: Http,
    /// The same client with a run's timeout.
    slow: Http,
}

impl Client {
    /// Reads the CA file, so it is called on the runtime.
    pub fn new(cfg: &ConnectConfig) -> Result<Client, String> {
        let make = |timeout| {
            Http::with_tls(
                &cfg.url,
                cfg.auth.clone(),
                TokenAs::Bearer,
                timeout,
                &cfg.tls,
            )
        };
        Ok(Client {
            http: make(TIMEOUT)?,
            slow: make(RUN_TIMEOUT)?,
        })
    }

    /// One GET, its status and body whatever the status: a failed run
    /// answers 500 with the reason in its body.
    async fn get(
        http: &Http,
        path: &str,
        query: &[(String, String)],
    ) -> Result<(StatusCode, String), Failure> {
        let resp = http
            .request(Method::GET, &with_query(path, query))
            .send()
            .await
            .map_err(|e| Failure::Other(transport_error(&e)))?;
        let status = resp.status();
        if status == StatusCode::UNAUTHORIZED {
            return Err(Failure::Unauthorised);
        }
        let body = resp
            .text()
            .await
            .map_err(|e| Failure::Other(transport_error(&e)))?;
        Ok((status, body))
    }

    /// A read: anything but success is the server's refusal in words.
    async fn read(&self, path: &str, query: &[(String, String)]) -> Result<String, Failure> {
        let (status, body) = Client::get(&self.http, path, query).await?;
        if status.is_success() {
            Ok(body)
        } else {
            Err(Failure::Other(hs_core::service_http::status_error(
                status,
                &model::plain(&body),
            )))
        }
    }

    pub async fn status(&self) -> Result<ServerStatus, Failure> {
        let body = self.read("/hop/status/", &[json()]).await?;
        Ok(model::status(&body)?)
    }

    /// A run's table and the log from line `from` on.
    pub async fn run_detail(
        &self,
        kind: Kind,
        name: &str,
        id: &str,
        from: u64,
    ) -> Result<RunDetail, Failure> {
        let path = match kind {
            Kind::Pipeline => "/hop/pipelineStatus/",
            Kind::Workflow => "/hop/workflowStatus/",
        };
        let query = [
            ("name".to_string(), name.to_string()),
            ("id".to_string(), id.to_string()),
            ("from".to_string(), from.to_string()),
            json(),
        ];
        let body = self.read(path, &query).await?;
        Ok(model::run_detail(kind, &body)?)
    }

    /// Run, answered when the run has ended. A run that failed is an
    /// answer (`ok` false), not a failure of the call.
    pub async fn exec(&self, request: &RunRequest) -> Result<WebResult, Failure> {
        let (path, query) = request.call();
        let (_, body) = Client::get(&self.slow, path, &query).await?;
        Ok(model::web_result(&body))
    }

    pub async fn stop(&self, kind: Kind, name: &str, id: &str) -> Result<WebResult, Failure> {
        let path = match kind {
            Kind::Pipeline => "/hop/stopPipeline/",
            Kind::Workflow => "/hop/stopWorkflow/",
        };
        let query = [
            ("name".to_string(), name.to_string()),
            ("id".to_string(), id.to_string()),
            json(),
        ];
        let (_, body) = Client::get(&self.http, path, &query).await?;
        Ok(model::web_result(&body))
    }

    /// What Test Connection says (§4.9.1): the status page read, and
    /// whether the JSON API answered beside it.
    pub async fn test(&self) -> Result<Tested, Failure> {
        let status = self.status().await?;
        let count = |kind| status.runs.iter().filter(|r| r.kind == kind).count();
        Ok(Tested {
            pipelines: count(Kind::Pipeline),
            workflows: count(Kind::Workflow),
            status: status.status,
            json_api: self.has_json_api().await,
        })
    }

    /// Whether the JSON API answers, and the run configurations it
    /// lists for `kind` (none when it does not).
    pub async fn run_configurations(&self, kind: Kind) -> Vec<String> {
        let key = match kind {
            Kind::Pipeline => "pipeline-run-configuration",
            Kind::Workflow => "workflow-run-configuration",
        };
        match self
            .read(&format!("/hop/api/v1/metadata/list/{key}"), &[])
            .await
        {
            Ok(body) => model::names(&body),
            Err(_) => Vec::new(),
        }
    }

    /// Whether the JSON API (`/hop/api/v1`) answers on this server.
    pub async fn has_json_api(&self) -> bool {
        self.read("/hop/api/v1/metadata/types", &[])
            .await
            .is_ok_and(|body| !model::names(&body).is_empty())
    }
}

/// `path?k=v&...`, each name and value percent-encoded.
fn with_query(path: &str, query: &[(String, String)]) -> String {
    let mut out = path.to_string();
    for (i, (k, v)) in query.iter().enumerate() {
        out.push(if i == 0 { '?' } else { '&' });
        out.push_str(&seg(k));
        out.push('=');
        out.push_str(&seg(v));
    }
    out
}

fn json() -> (String, String) {
    ("json".to_string(), "Y".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_names_the_servers_own_copy() {
        assert_eq!(
            server_path("transforms\\add-constants.hpl"),
            "${PROJECT_HOME}/transforms/add-constants.hpl"
        );
        assert_eq!(
            server_path(" ${PROJECT_HOME}/a.hpl "),
            "${PROJECT_HOME}/a.hpl"
        );
        assert_eq!(server_path("/files/a.hwf"), "/files/a.hwf");
        assert_eq!(run_name("transforms/add-constants.hpl"), "add-constants");
        assert_eq!(run_name("${PROJECT_HOME}/a.b.hwf"), "a.b");
        assert_eq!(run_name("plain"), "plain");
    }

    #[test]
    fn a_run_request_is_one_call_with_its_parameters() {
        let r = RunRequest {
            kind: Kind::Pipeline,
            file: "transforms/add-constants.hpl".into(),
            run_config: "local".into(),
            level: "Basic".into(),
            params: vec![
                ("ROWS".into(), "10".into()),
                (" ".into(), "dropped".into()),
                ("Level".into(), "Debug".into()),
                ("pipeline".into(), "other.hpl".into()),
            ],
        };
        let (path, query) = r.call();
        assert_eq!(path, "/hop/execPipeline/");
        let pairs: Vec<(&str, &str)> = query
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        assert_eq!(
            pairs,
            vec![
                ("pipeline", "${PROJECT_HOME}/transforms/add-constants.hpl"),
                ("runConfig", "local"),
                ("level", "Basic"),
                ("json", "Y"),
                ("ROWS", "10"),
            ],
            "a parameter never replaces a field of the call"
        );
        assert_eq!(
            with_query(path, &query[..2]),
            "/hop/execPipeline/?pipeline=%24%7BPROJECT_HOME%7D%2Ftransforms%2Fadd-constants.hpl&runConfig=local"
        );
        assert_eq!(
            with_query("/hop/api/v1/metadata/types", &[]),
            "/hop/api/v1/metadata/types"
        );
        let w = RunRequest {
            kind: Kind::Workflow,
            file: "a.hwf".into(),
            run_config: String::new(),
            level: String::new(),
            params: Vec::new(),
        };
        let (path, query) = w.call();
        assert_eq!(path, "/hop/execWorkflow/");
        assert_eq!(query[0].0, "workflow");
        assert_eq!(
            query.len(),
            2,
            "an empty field is left to the server's default"
        );
    }

    #[test]
    fn a_failure_is_said_in_words() {
        assert!(Failure::Unauthorised.to_string().contains("401"));
        assert_eq!(
            Failure::from(Unreadable::Shape).to_string(),
            "the server did not answer in JSON"
        );
        assert_eq!(
            Failure::from(Unreadable::NotJson(
                "Pipeline [x] could not be found.".into()
            ))
            .to_string(),
            "Pipeline [x] could not be found."
        );
    }
}
