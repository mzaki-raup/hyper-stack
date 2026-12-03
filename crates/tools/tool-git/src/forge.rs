//! The forge behind a repository (docs/tools/git-activity.md, the Forge
//! addendum; depth phase J): pull / merge requests, issues and the checks
//! of a commit, for a repository on GitHub, GitLab or Forgejo / Gitea.
//!
//! One enum over the three hosts and no trait: they differ in paths and
//! field names, not in shape. Every answer is reduced to the shared
//! [`PullRequest`], [`Issue`] and [`Check`], so a view never sees a
//! host's own JSON. Requests are `async` on the tokio runtime; nothing
//! is cached on disk, and the token goes in a header - never in a URL,
//! never in a log line or an error sentence.

use std::time::Duration;

use hs_core::git_hosts::{GitCredential, HostKind};
use hs_core::service_auth::{Auth, TokenAs};
use hs_core::service_http::{Http, s as text, seg};
use reqwest::Method;
use serde_json::{Value, json};

/// How many rows one read brings; **Load More** asks for the next page.
pub const PAGE: usize = 50;

/// The hosts with a Forge section. Gitea speaks Forgejo's API.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Host {
    GitHub,
    GitLab,
    Forgejo,
}

impl Host {
    /// A Bitbucket, Azure DevOps or Generic credential has no Forge
    /// section: nothing is drawn that could not be filled.
    pub fn of(kind: HostKind) -> Option<Host> {
        match kind {
            HostKind::GitHub => Some(Host::GitHub),
            HostKind::GitLab => Some(Host::GitLab),
            HostKind::Forgejo | HostKind::Gitea => Some(Host::Forgejo),
            HostKind::Bitbucket | HostKind::Azure | HostKind::Generic => None,
        }
    }
}

/// A repository's place on its forge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub host: Host,
    /// `owner/repo`; on GitLab the whole path, subgroups kept
    /// (`group/sub/repo`).
    pub path: String,
}

/// The host name and the path of a remote URL, in its three forms:
/// `https://host[:port]/owner/repo(.git)`, `git@host:owner/repo.git` and
/// `ssh://git@host[:port]/owner/repo.git`.
fn split_remote(remote: &str) -> Option<(String, String)> {
    let remote = remote.trim();
    let (host, path) = if remote.contains("://") {
        let url = reqwest::Url::parse(remote).ok()?;
        (url.host_str()?.to_string(), url.path().to_string())
    } else {
        // scp-like: `[user@]host:path`, and no `/` before the colon (a
        // Windows path or a relative one is not a remote on a host).
        let (before, path) = remote.split_once(':')?;
        if before.is_empty() || before.contains('/') || before.contains('\\') {
            return None;
        }
        let host = before.rsplit('@').next()?;
        (host.to_string(), path.to_string())
    };
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path).trim_matches('/');
    (!host.is_empty() && !path.is_empty()).then(|| (host.to_ascii_lowercase(), path.to_string()))
}

/// Where `origin` is on the credential's forge: `None` for a credential
/// of another kind, an origin on another host, or a path that is not a
/// repository's. The port is not compared - a host's SSH port is never
/// its HTTPS one.
pub fn place_of(cred: &GitCredential, origin: &str) -> Option<Place> {
    let host = Host::of(cred.kind)?;
    let base = reqwest::Url::parse(&cred.host()).ok()?;
    let (remote_host, mut path) = split_remote(origin)?;
    if !base.host_str()?.eq_ignore_ascii_case(&remote_host) {
        return None;
    }
    // A forge served below a path (`https://host/gitlab`) has that path
    // in front of every HTTPS remote, and in front of no SSH one.
    let prefix = base.path().trim_matches('/');
    if !prefix.is_empty()
        && let Some(rest) = path.strip_prefix(prefix)
        && let Some(rest) = rest.strip_prefix('/')
    {
        path = rest.to_string();
    }
    // Every part is a name: the path goes into the API's address, where
    // `..` would walk out of the repository and `?` or `#` would end it.
    let named = |part: &str| {
        !matches!(part, "" | "." | "..")
            && !part
                .chars()
                .any(|c| matches!(c, '?' | '#' | '%') || c.is_whitespace())
    };
    let parts = path.split('/').count();
    let fits = match host {
        Host::GitLab => parts >= 2,
        Host::GitHub | Host::Forgejo => parts == 2,
    };
    (fits && path.split('/').all(named)).then_some(Place { host, path })
}

/// Which rows a list is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ListState {
    #[default]
    Open,
    Closed,
    All,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrState {
    Open,
    Draft,
    Merged,
    Closed,
}

/// A pull request, or GitLab's merge request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequest {
    pub number: u64,
    pub title: String,
    pub author: String,
    /// The branch it comes from.
    pub head: String,
    /// The head is in another repository: it is fetched through the
    /// host's own ref, not from `origin`'s branches.
    pub head_is_fork: bool,
    /// The branch it would merge into.
    pub base: String,
    pub state: PrState,
    /// When it last changed, as the host wrote it (RFC 3339).
    pub updated: String,
    /// Its page on the forge.
    pub url: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IssueState {
    Open,
    Closed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    pub number: u64,
    pub title: String,
    pub author: String,
    pub labels: Vec<String>,
    pub comments: u64,
    pub state: IssueState,
    pub updated: String,
    pub url: String,
}

/// A label an issue can be given. Forgejo's create wants the id, the
/// other two the name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Label {
    pub id: u64,
    pub name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckState {
    Pending,
    Running,
    Success,
    /// Ended, and not cleanly: Forgejo's `warning` status, a GitLab job
    /// that failed where failing is allowed ("passed with warnings").
    Warning,
    Failed,
    Cancelled,
    Skipped,
}

/// One check of a commit: a GitHub check run or status, a job of
/// GitLab's newest pipeline, a Forgejo status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub name: String,
    pub state: CheckState,
    /// A line of detail: the status's description, the job's stage.
    pub detail: String,
    pub url: String,
}

/// The one state a commit's checks add up to: failed if any failed, else
/// running, else pending, else cancelled, else warning if any ended with
/// one, else success - and skipped only when every check was. `None`
/// when the commit has no checks.
pub fn combined(checks: &[Check]) -> Option<CheckState> {
    if checks.is_empty() {
        return None;
    }
    let any = |s: CheckState| checks.iter().any(|c| c.state == s);
    Some(if any(CheckState::Failed) {
        CheckState::Failed
    } else if any(CheckState::Running) {
        CheckState::Running
    } else if any(CheckState::Pending) {
        CheckState::Pending
    } else if any(CheckState::Cancelled) {
        CheckState::Cancelled
    } else if any(CheckState::Warning) {
        CheckState::Warning
    } else if checks.iter().all(|c| c.state == CheckState::Skipped) {
        CheckState::Skipped
    } else {
        CheckState::Success
    })
}

fn u(v: &Value, k: &str) -> u64 {
    v.get(k).and_then(Value::as_u64).unwrap_or_default()
}

fn flag(v: &Value, k: &str) -> bool {
    v.get(k).and_then(Value::as_bool).unwrap_or_default()
}

/// `v.a.b` as text; empty when either is missing.
fn at(v: &Value, a: &str, b: &str) -> String {
    v.get(a).map(|x| text(x, b)).unwrap_or_default()
}

fn rows(body: &Value) -> &[Value] {
    body.as_array().map(Vec::as_slice).unwrap_or_default()
}

/// A title that says "not ready" where the host has no flag of its own.
fn draft_title(title: &str) -> bool {
    let t = title.trim_start().to_ascii_lowercase();
    ["draft:", "[draft]", "wip:", "[wip]"]
        .iter()
        .any(|p| t.starts_with(p))
}

fn pull_of(host: Host, v: &Value) -> PullRequest {
    match host {
        Host::GitHub | Host::Forgejo => {
            let head_repo = v
                .get("head")
                .and_then(|h| h.get("repo"))
                .map(|r| text(r, "full_name"))
                .unwrap_or_default();
            let base_repo = v
                .get("base")
                .and_then(|b| b.get("repo"))
                .map(|r| text(r, "full_name"))
                .unwrap_or_default();
            let title = text(v, "title");
            let merged = flag(v, "merged") || v.get("merged_at").is_some_and(|m| !m.is_null());
            let state = if merged {
                PrState::Merged
            } else if text(v, "state") != "open" {
                PrState::Closed
            } else if flag(v, "draft") || (host == Host::Forgejo && draft_title(&title)) {
                PrState::Draft
            } else {
                PrState::Open
            };
            PullRequest {
                number: u(v, "number"),
                author: at(v, "user", "login"),
                head: at(v, "head", "ref"),
                // A deleted fork has no head repository left to name.
                head_is_fork: head_repo != base_repo,
                base: at(v, "base", "ref"),
                state,
                updated: text(v, "updated_at"),
                url: text(v, "html_url"),
                title,
            }
        }
        Host::GitLab => {
            let state = match text(v, "state").as_str() {
                "merged" => PrState::Merged,
                "closed" | "locked" => PrState::Closed,
                _ if flag(v, "draft") || flag(v, "work_in_progress") => PrState::Draft,
                _ => PrState::Open,
            };
            PullRequest {
                number: u(v, "iid"),
                title: text(v, "title"),
                author: at(v, "author", "username"),
                head: text(v, "source_branch"),
                head_is_fork: u(v, "source_project_id") != u(v, "target_project_id"),
                base: text(v, "target_branch"),
                state,
                updated: text(v, "updated_at"),
                url: text(v, "web_url"),
            }
        }
    }
}

/// The pull requests of one answer.
pub fn parse_pulls(host: Host, body: &Value) -> Vec<PullRequest> {
    rows(body).iter().map(|v| pull_of(host, v)).collect()
}

fn issue_of(host: Host, v: &Value) -> Issue {
    let labels = v
        .get("labels")
        .and_then(Value::as_array)
        .map(|l| {
            l.iter()
                .map(|x| match x {
                    // GitLab lists names; the others objects.
                    Value::String(name) => name.clone(),
                    other => text(other, "name"),
                })
                .filter(|n| !n.is_empty())
                .collect()
        })
        .unwrap_or_default();
    let open = matches!(text(v, "state").as_str(), "open" | "opened");
    let state = if open {
        IssueState::Open
    } else {
        IssueState::Closed
    };
    match host {
        Host::GitHub | Host::Forgejo => Issue {
            number: u(v, "number"),
            title: text(v, "title"),
            author: at(v, "user", "login"),
            labels,
            comments: u(v, "comments"),
            state,
            updated: text(v, "updated_at"),
            url: text(v, "html_url"),
        },
        Host::GitLab => Issue {
            number: u(v, "iid"),
            title: text(v, "title"),
            author: at(v, "author", "username"),
            labels,
            comments: u(v, "user_notes_count"),
            state,
            updated: text(v, "updated_at"),
            url: text(v, "web_url"),
        },
    }
}

/// The issues of one answer. GitHub lists pull requests among its
/// issues; they are dropped here, they have a list of their own.
pub fn parse_issues(host: Host, body: &Value) -> Vec<Issue> {
    rows(body)
        .iter()
        .filter(|v| host != Host::GitHub || v.get("pull_request").is_none())
        .map(|v| issue_of(host, v))
        .collect()
}

pub fn parse_labels(body: &Value) -> Vec<Label> {
    rows(body)
        .iter()
        .map(|v| Label {
            id: u(v, "id"),
            name: text(v, "name"),
        })
        .filter(|l| !l.name.is_empty())
        .collect()
}

/// A status word of any of the three hosts as the shared state.
fn check_state(word: &str) -> CheckState {
    match word {
        "success" | "neutral" => CheckState::Success,
        // Forgejo's `warning` has ended, and not in failure: read as
        // unfinished it would be polled for ever, and it is not a pass.
        "warning" => CheckState::Warning,
        "failure" | "failed" | "error" | "timed_out" | "action_required" | "startup_failure" => {
            CheckState::Failed
        }
        "cancelled" | "canceled" | "stale" => CheckState::Cancelled,
        "skipped" | "manual" => CheckState::Skipped,
        "in_progress" | "running" => CheckState::Running,
        // queued, pending, created, waiting_for_resource, preparing,
        // scheduled: not finished, and nothing said yet.
        _ => CheckState::Pending,
    }
}

/// GitHub's check runs (`…/commits/{sha}/check-runs`).
pub fn parse_check_runs(body: &Value) -> Vec<Check> {
    let runs = body.get("check_runs").unwrap_or(&Value::Null);
    rows(runs)
        .iter()
        .map(|v| {
            // A finished run says how it went in `conclusion`.
            let done = text(v, "status") == "completed";
            let word = if done {
                text(v, "conclusion")
            } else {
                text(v, "status")
            };
            let url = text(v, "html_url");
            Check {
                name: text(v, "name"),
                state: check_state(&word),
                detail: at(v, "output", "title"),
                url: if url.is_empty() {
                    text(v, "details_url")
                } else {
                    url
                },
            }
        })
        .collect()
}

/// A combined status (`…/commits/{sha}/status`): GitHub's and Forgejo's.
/// Forgejo calls a status's state `status`; GitHub `state`.
pub fn parse_statuses(body: &Value) -> Vec<Check> {
    let statuses = body.get("statuses").unwrap_or(&Value::Null);
    rows(statuses)
        .iter()
        .map(|v| {
            let word = match text(v, "state") {
                w if w.is_empty() => text(v, "status"),
                w => w,
            };
            Check {
                name: text(v, "context"),
                state: check_state(&word),
                detail: text(v, "description"),
                url: text(v, "target_url"),
            }
        })
        .collect()
}

/// The jobs of a GitLab pipeline (`…/pipelines/{id}/jobs`).
pub fn parse_jobs(body: &Value) -> Vec<Check> {
    rows(body)
        .iter()
        .map(|v| {
            // A job that failed where failing is allowed does not fail
            // its pipeline: GitLab calls that "passed with warnings".
            let state = match check_state(&text(v, "status")) {
                CheckState::Failed if flag(v, "allow_failure") => CheckState::Warning,
                state => state,
            };
            Check {
                name: text(v, "name"),
                state,
                detail: text(v, "stage"),
                url: text(v, "web_url"),
            }
        })
        .collect()
}

/// What a new pull request is made of.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NewPull {
    pub title: String,
    pub body: String,
    /// The branch it comes from: the current one.
    pub head: String,
    pub base: String,
    pub draft: bool,
}

/// The body each host wants for a new pull request. Draft is GitHub's
/// own flag; GitLab reads a `Draft:` title and Forgejo a `WIP:` one.
pub fn pull_body(host: Host, new: &NewPull) -> Value {
    match host {
        Host::GitHub => json!({
            "title": new.title,
            "body": new.body,
            "head": new.head,
            "base": new.base,
            "draft": new.draft,
        }),
        Host::GitLab => json!({
            "title": prefixed(&new.title, new.draft, "Draft: "),
            "description": new.body,
            "source_branch": new.head,
            "target_branch": new.base,
        }),
        Host::Forgejo => json!({
            "title": prefixed(&new.title, new.draft, "WIP: "),
            "body": new.body,
            "head": new.head,
            "base": new.base,
        }),
    }
}

fn prefixed(title: &str, draft: bool, prefix: &str) -> String {
    if draft && !draft_title(title) {
        format!("{prefix}{title}")
    } else {
        title.to_string()
    }
}

/// The body each host wants for a new issue: GitHub takes label names,
/// GitLab one comma-separated string of them, Forgejo label ids.
pub fn issue_body(host: Host, title: &str, body: &str, labels: &[Label]) -> Value {
    match host {
        Host::GitHub => json!({
            "title": title,
            "body": body,
            "labels": labels.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(),
        }),
        Host::GitLab => json!({
            "title": title,
            "description": body,
            "labels": labels.iter().map(|l| l.name.as_str()).collect::<Vec<_>>().join(","),
        }),
        Host::Forgejo => json!({
            "title": title,
            "body": body,
            "labels": labels.iter().map(|l| l.id).collect::<Vec<_>>(),
        }),
    }
}

/// A repository's forge, ready to be asked.
#[derive(Clone)]
pub struct Forge {
    http: Http,
    place: Place,
}

impl Forge {
    /// `token` is the credential's, out of the vault; empty asks
    /// anonymously, which a public repository answers.
    pub fn new(cred: &GitCredential, token: &str, place: Place) -> Result<Forge, String> {
        let auth = if token.is_empty() {
            Auth::None
        } else {
            Auth::Token {
                user: String::new(),
                token: token.to_string(),
            }
        };
        let token_as = match place.host {
            Host::GitHub | Host::GitLab => TokenAs::Bearer,
            Host::Forgejo => TokenAs::TokenPrefix,
        };
        let base = crate::hosts::api_base(cred);
        let mut http = Http::new(&base, auth, token_as, Duration::from_secs(30))?;
        if place.host == Host::GitHub {
            http = http
                .with_header("Accept", "application/vnd.github+json")
                .with_header("X-GitHub-Api-Version", "2022-11-28");
        }
        Ok(Forge { http, place })
    }

    pub fn host(&self) -> Host {
        self.place.host
    }

    /// The repository's own path in the host's API.
    fn repo(&self) -> String {
        // Owner and repository each as one encoded segment: nothing in
        // either name can be read as part of the address.
        let named = || {
            self.place
                .path
                .split('/')
                .map(seg)
                .collect::<Vec<_>>()
                .join("/")
        };
        match self.place.host {
            Host::GitHub => format!("/repos/{}", named()),
            Host::GitLab => format!("/api/v4/projects/{}", seg(&self.place.path)),
            Host::Forgejo => format!("/api/v1/repos/{}", named()),
        }
    }

    /// One page of pull requests, newest change first, and whether
    /// there may be more.
    pub async fn pulls(
        &self,
        state: ListState,
        page: u32,
    ) -> Result<(Vec<PullRequest>, bool), String> {
        let repo = self.repo();
        let host = self.place.host;
        match host {
            Host::GitHub => {
                let state = match state {
                    ListState::Open => "open",
                    ListState::Closed => "closed",
                    ListState::All => "all",
                };
                let body = self
                    .http
                    .get_json(&format!(
                        "{repo}/pulls?state={state}&per_page={PAGE}&page={page}&sort=updated&direction=desc"
                    ))
                    .await?;
                Ok((parse_pulls(host, &body), rows(&body).len() >= PAGE))
            }
            Host::Forgejo => {
                let state = match state {
                    ListState::Open => "open",
                    ListState::Closed => "closed",
                    ListState::All => "all",
                };
                let body = self
                    .http
                    .get_json(&format!(
                        "{repo}/pulls?state={state}&limit={PAGE}&page={page}&sort=recentupdate"
                    ))
                    .await?;
                Ok((parse_pulls(host, &body), rows(&body).len() >= PAGE))
            }
            Host::GitLab => {
                // GitLab's "closed" leaves out the merged ones, which the
                // other hosts count as closed: ask for both.
                let states: &[&str] = match state {
                    ListState::Open => &["opened"],
                    ListState::Closed => &["merged", "closed"],
                    ListState::All => &["all"],
                };
                let mut all = Vec::new();
                let mut more = false;
                for st in states {
                    let body = self
                        .http
                        .get_json(&format!(
                            "{repo}/merge_requests?state={st}&per_page={PAGE}&page={page}&order_by=updated_at&sort=desc"
                        ))
                        .await?;
                    more |= rows(&body).len() >= PAGE;
                    all.extend(parse_pulls(host, &body));
                }
                // RFC 3339 in one zone sorts as text.
                all.sort_by(|a, b| b.updated.cmp(&a.updated));
                Ok((all, more))
            }
        }
    }

    /// One page of issues, newest change first, and whether there may
    /// be more.
    pub async fn issues(&self, state: ListState, page: u32) -> Result<(Vec<Issue>, bool), String> {
        let repo = self.repo();
        let host = self.place.host;
        let path = match host {
            Host::GitHub => {
                let state = match state {
                    ListState::Open => "open",
                    ListState::Closed => "closed",
                    ListState::All => "all",
                };
                format!(
                    "{repo}/issues?state={state}&per_page={PAGE}&page={page}&sort=updated&direction=desc"
                )
            }
            Host::Forgejo => {
                let state = match state {
                    ListState::Open => "open",
                    ListState::Closed => "closed",
                    ListState::All => "all",
                };
                format!("{repo}/issues?state={state}&type=issues&limit={PAGE}&page={page}")
            }
            Host::GitLab => {
                let state = match state {
                    ListState::Open => "&state=opened",
                    ListState::Closed => "&state=closed",
                    ListState::All => "",
                };
                format!(
                    "{repo}/issues?per_page={PAGE}&page={page}&order_by=updated_at&sort=desc{state}"
                )
            }
        };
        let body = self.http.get_json(&path).await?;
        // The page was full before GitHub's pull requests were dropped.
        Ok((parse_issues(host, &body), rows(&body).len() >= PAGE))
    }

    /// The labels an issue can be given.
    pub async fn labels(&self) -> Result<Vec<Label>, String> {
        let repo = self.repo();
        let path = match self.place.host {
            Host::GitHub | Host::GitLab => format!("{repo}/labels?per_page=100"),
            Host::Forgejo => format!("{repo}/labels?limit=100"),
        };
        Ok(parse_labels(&self.http.get_json(&path).await?))
    }

    /// The branch a new pull request is offered against.
    pub async fn default_branch(&self) -> Result<String, String> {
        Ok(text(
            &self.http.get_json(&self.repo()).await?,
            "default_branch",
        ))
    }

    /// The checks of a commit: GitHub's check runs and statuses
    /// together, the jobs of GitLab's newest pipeline for it, Forgejo's
    /// statuses. A commit nothing ran for has none.
    pub async fn checks(&self, sha: &str) -> Result<Vec<Check>, String> {
        let repo = self.repo();
        let sha = seg(sha);
        match self.place.host {
            Host::GitHub => {
                let runs = self
                    .http
                    .get_json(&format!("{repo}/commits/{sha}/check-runs?per_page=100"))
                    .await;
                let status = self
                    .http
                    .get_json(&format!("{repo}/commits/{sha}/status?per_page=100"))
                    .await;
                // A token may read one and not the other (statuses without
                // the Checks permission): what answered is kept, and the
                // read is refused only when both were.
                match (runs, status) {
                    (Err(e), Err(_)) => Err(e),
                    (runs, status) => {
                        let mut all = runs.map(|r| parse_check_runs(&r)).unwrap_or_default();
                        all.extend(status.map(|s| parse_statuses(&s)).unwrap_or_default());
                        Ok(all)
                    }
                }
            }
            Host::Forgejo => {
                let status = self
                    .http
                    .get_json(&format!("{repo}/commits/{sha}/status"))
                    .await?;
                Ok(parse_statuses(&status))
            }
            Host::GitLab => {
                let pipelines = self
                    .http
                    .get_json(&format!(
                        "{repo}/pipelines?sha={sha}&per_page=1&order_by=id&sort=desc"
                    ))
                    .await?;
                let Some(id) = rows(&pipelines).first().map(|p| u(p, "id")) else {
                    return Ok(Vec::new());
                };
                let jobs = self
                    .http
                    .get_json(&format!("{repo}/pipelines/{id}/jobs?per_page=100"))
                    .await?;
                Ok(parse_jobs(&jobs))
            }
        }
    }

    /// Open a pull request; the answer is the new one.
    pub async fn create_pull(&self, new: &NewPull) -> Result<PullRequest, String> {
        let host = self.place.host;
        let path = match host {
            Host::GitHub | Host::Forgejo => format!("{}/pulls", self.repo()),
            Host::GitLab => format!("{}/merge_requests", self.repo()),
        };
        let rb = self
            .http
            .request(Method::POST, &path)
            .json(&pull_body(host, new));
        Ok(pull_of(host, &self.http.json(rb).await?))
    }

    /// Open an issue; the answer is the new one.
    pub async fn create_issue(
        &self,
        title: &str,
        body: &str,
        labels: &[Label],
    ) -> Result<Issue, String> {
        let host = self.place.host;
        let rb = self
            .http
            .request(Method::POST, &format!("{}/issues", self.repo()))
            .json(&issue_body(host, title, body, labels));
        Ok(issue_of(host, &self.http.json(rb).await?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cred(kind: HostKind, base: &str) -> GitCredential {
        GitCredential {
            kind,
            base_url: base.into(),
            ..Default::default()
        }
    }

    #[test]
    fn a_remote_is_read_in_its_three_forms() {
        let gh = cred(HostKind::GitHub, "https://github.com");
        let want = Some(Place {
            host: Host::GitHub,
            path: "ada/engine".into(),
        });
        for remote in [
            "https://github.com/ada/engine.git",
            "https://github.com/ada/engine",
            "https://ada@github.com/ada/engine.git/",
            "git@github.com:ada/engine.git",
            "ssh://git@github.com/ada/engine.git",
            "ssh://git@github.com:22/ada/engine",
            "git@GitHub.com:ada/engine.git",
        ] {
            assert_eq!(place_of(&gh, remote), want, "{remote}");
        }
    }

    #[test]
    fn a_port_is_not_compared_and_subgroups_are_kept() {
        let gl = cred(HostKind::GitLab, "https://git.example.org:8443");
        assert_eq!(
            place_of(&gl, "ssh://git@git.example.org:2222/group/sub/repo.git"),
            Some(Place {
                host: Host::GitLab,
                path: "group/sub/repo".into()
            })
        );
        assert_eq!(
            place_of(&gl, "https://git.example.org:8443/group/repo.git").map(|p| p.path),
            Some("group/repo".into())
        );
        // Forgejo and GitHub have no subgroups: three parts are not a
        // repository there.
        let fj = cred(HostKind::Forgejo, "https://git.example.org");
        assert_eq!(place_of(&fj, "git@git.example.org:a/b/c.git"), None);
        assert_eq!(
            place_of(&fj, "git@git.example.org:a/b.git").map(|p| p.host),
            Some(Host::Forgejo)
        );
        // Gitea speaks Forgejo's API.
        let gt = cred(HostKind::Gitea, "https://git.example.org");
        assert_eq!(
            place_of(&gt, "https://git.example.org/a/b").map(|p| p.host),
            Some(Host::Forgejo)
        );
    }

    #[test]
    fn a_forge_below_a_path_keeps_it_out_of_the_project() {
        let gl = cred(HostKind::GitLab, "https://example.org/gitlab/");
        assert_eq!(
            place_of(&gl, "https://example.org/gitlab/group/repo.git").map(|p| p.path),
            Some("group/repo".into())
        );
        assert_eq!(
            place_of(&gl, "git@example.org:group/repo.git").map(|p| p.path),
            Some("group/repo".into())
        );
    }

    #[test]
    fn another_host_another_kind_and_a_local_path_have_no_forge() {
        let gh = cred(HostKind::GitHub, "https://github.com");
        assert_eq!(place_of(&gh, "https://gitlab.com/ada/engine.git"), None);
        assert_eq!(place_of(&gh, "git@example.org:ada/engine.git"), None);
        assert_eq!(place_of(&gh, "https://github.com/ada"), None);
        assert_eq!(place_of(&gh, r"C:\repos\engine"), None);
        assert_eq!(place_of(&gh, "../engine"), None);
        assert_eq!(place_of(&gh, ""), None);
        // A path that is not two names would be another address in the
        // API: `/repos/../x` is `/x`.
        for odd in [
            "git@github.com:../x",
            "git@github.com:ada/..",
            "git@github.com:./x.git",
            "git@github.com:ada//engine",
            "git@github.com:ada/eng ine",
            "git@github.com:ada/engine?ref=x",
            "git@github.com:ada/eng%2Fine",
            "git@github.com:ada/engine#frag",
        ] {
            assert_eq!(place_of(&gh, odd), None, "{odd}");
        }
        let gl = cred(HostKind::GitLab, "https://gitlab.com");
        assert_eq!(place_of(&gl, "git@gitlab.com:group/../repo.git"), None);
        assert_eq!(place_of(&gl, "git@gitlab.com:group/./sub/repo.git"), None);
        for kind in [HostKind::Bitbucket, HostKind::Azure, HostKind::Generic] {
            let c = cred(kind, "https://github.com");
            assert_eq!(place_of(&c, "https://github.com/ada/engine.git"), None);
        }
    }

    #[test]
    fn github_pull_requests_are_read() {
        let body = json!([
            {
                "number": 12, "title": "Add the parser", "state": "open", "draft": false,
                "user": {"login": "ada"}, "updated_at": "2026-12-01T10:00:00Z",
                "html_url": "https://github.com/ada/engine/pull/12", "merged_at": null,
                "head": {"ref": "parser", "repo": {"full_name": "ada/engine"}},
                "base": {"ref": "main", "repo": {"full_name": "ada/engine"}}
            },
            {
                "number": 13, "title": "From a fork", "state": "open", "draft": true,
                "user": {"login": "grace"}, "updated_at": "2026-12-02T10:00:00Z",
                "html_url": "https://github.com/ada/engine/pull/13", "merged_at": null,
                "head": {"ref": "fix", "repo": {"full_name": "grace/engine"}},
                "base": {"ref": "main", "repo": {"full_name": "ada/engine"}}
            },
            {
                "number": 9, "title": "Merged", "state": "closed",
                "user": {"login": "ada"}, "merged_at": "2026-11-30T09:00:00Z",
                "head": {"ref": "old", "repo": null},
                "base": {"ref": "main", "repo": {"full_name": "ada/engine"}}
            },
            {
                "number": 8, "title": "Dropped", "state": "closed", "merged_at": null,
                "user": {"login": "ada"},
                "head": {"ref": "x", "repo": {"full_name": "ada/engine"}},
                "base": {"ref": "main", "repo": {"full_name": "ada/engine"}}
            }
        ]);
        let got = parse_pulls(Host::GitHub, &body);
        assert_eq!(got.len(), 4);
        assert_eq!(
            (
                got[0].number,
                got[0].author.as_str(),
                got[0].head.as_str(),
                got[0].base.as_str()
            ),
            (12, "ada", "parser", "main")
        );
        assert_eq!((got[0].state, got[0].head_is_fork), (PrState::Open, false));
        assert_eq!((got[1].state, got[1].head_is_fork), (PrState::Draft, true));
        // A fork that was deleted since is still not origin's branch.
        assert_eq!((got[2].state, got[2].head_is_fork), (PrState::Merged, true));
        assert_eq!(got[3].state, PrState::Closed);
        assert_eq!(got[0].url, "https://github.com/ada/engine/pull/12");
    }

    #[test]
    fn gitlab_merge_requests_are_read() {
        let body = json!([
            {
                "iid": 4, "title": "Draft: the importer", "state": "opened", "draft": true,
                "author": {"username": "ada"}, "source_branch": "importer",
                "target_branch": "main", "source_project_id": 7, "target_project_id": 7,
                "updated_at": "2026-12-01T10:00:00.000Z",
                "web_url": "https://gitlab.example.org/g/s/r/-/merge_requests/4"
            },
            {
                "iid": 5, "title": "From a fork", "state": "merged",
                "author": {"username": "grace"}, "source_branch": "fix",
                "target_branch": "main", "source_project_id": 9, "target_project_id": 7
            },
            {"iid": 6, "title": "Locked", "state": "locked", "source_project_id": 7, "target_project_id": 7}
        ]);
        let got = parse_pulls(Host::GitLab, &body);
        assert_eq!((got[0].number, got[0].state), (4, PrState::Draft));
        assert_eq!(
            (got[0].head.as_str(), got[0].base.as_str()),
            ("importer", "main")
        );
        assert!(!got[0].head_is_fork);
        assert_eq!((got[1].state, got[1].head_is_fork), (PrState::Merged, true));
        assert_eq!(got[2].state, PrState::Closed);
    }

    #[test]
    fn forgejo_pull_requests_are_read_and_a_wip_title_is_a_draft() {
        let body = json!([
            {
                "number": 3, "title": "WIP: the exporter", "state": "open", "merged": false,
                "user": {"login": "ada"}, "updated_at": "2026-12-01T10:00:00Z",
                "html_url": "https://git.example.org/ada/demo/pulls/3",
                "head": {"ref": "exporter", "repo": {"full_name": "ada/demo"}},
                "base": {"ref": "main", "repo": {"full_name": "ada/demo"}}
            },
            {
                "number": 2, "title": "Done", "state": "closed", "merged": true,
                "user": {"login": "ada"},
                "head": {"ref": "done", "repo": {"full_name": "ada/demo"}},
                "base": {"ref": "main", "repo": {"full_name": "ada/demo"}}
            }
        ]);
        let got = parse_pulls(Host::Forgejo, &body);
        assert_eq!((got[0].state, got[0].head_is_fork), (PrState::Draft, false));
        assert_eq!(got[1].state, PrState::Merged);
    }

    #[test]
    fn issues_are_read_and_githubs_pull_requests_are_dropped() {
        let github = json!([
            {
                "number": 21, "title": "It crashes", "state": "open", "comments": 3,
                "user": {"login": "ada"}, "labels": [{"name": "bug"}, {"name": "ui"}],
                "updated_at": "2026-12-01T10:00:00Z",
                "html_url": "https://github.com/ada/engine/issues/21"
            },
            {"number": 12, "title": "Add the parser", "state": "open", "pull_request": {"url": "…"}}
        ]);
        let got = parse_issues(Host::GitHub, &github);
        assert_eq!(got.len(), 1);
        assert_eq!(
            (got[0].number, got[0].comments, got[0].state),
            (21, 3, IssueState::Open)
        );
        assert_eq!(got[0].labels, vec!["bug", "ui"]);

        let gitlab = json!([{
            "iid": 7, "title": "Slow", "state": "closed", "user_notes_count": 2,
            "author": {"username": "grace"}, "labels": ["perf"],
            "web_url": "https://gitlab.example.org/g/r/-/issues/7"
        }]);
        let got = parse_issues(Host::GitLab, &gitlab);
        assert_eq!(
            (got[0].number, got[0].comments, got[0].state),
            (7, 2, IssueState::Closed)
        );
        assert_eq!(
            (got[0].author.as_str(), got[0].labels.clone()),
            ("grace", vec!["perf".to_string()])
        );

        let forgejo = json!([{
            "number": 5, "title": "Typo", "state": "open", "comments": 0,
            "user": {"login": "ada"}, "labels": [{"id": 4, "name": "docs"}],
            "html_url": "https://git.example.org/ada/demo/issues/5"
        }]);
        let got = parse_issues(Host::Forgejo, &forgejo);
        assert_eq!(
            (got[0].number, got[0].labels.clone()),
            (5, vec!["docs".to_string()])
        );
    }

    #[test]
    fn checks_are_read_from_each_host_and_add_up() {
        let runs = json!({"check_runs": [
            {"name": "build", "status": "completed", "conclusion": "success",
             "html_url": "https://github.com/ada/engine/runs/1", "output": {"title": "ok"}},
            {"name": "test", "status": "in_progress", "conclusion": null,
             "details_url": "https://ci.example.org/2", "output": {"title": null}},
            {"name": "lint", "status": "completed", "conclusion": "skipped"}
        ]});
        let got = parse_check_runs(&runs);
        assert_eq!(
            got.iter().map(|c| c.state).collect::<Vec<_>>(),
            vec![
                CheckState::Success,
                CheckState::Running,
                CheckState::Skipped
            ]
        );
        assert_eq!(got[0].detail, "ok");
        assert_eq!(got[1].url, "https://ci.example.org/2");
        assert_eq!(combined(&got), Some(CheckState::Running));

        // GitHub's statuses say `state`, Forgejo's `status`.
        let github = json!({"state": "failure", "statuses": [
            {"context": "ci/deploy", "state": "failure", "description": "exit 1",
             "target_url": "https://ci.example.org/9"}
        ]});
        let forgejo = json!({"state": "pending", "statuses": [
            {"context": "check / gate", "status": "pending", "description": "Waiting to run"},
            {"context": "check / lint", "status": "success"}
        ]});
        let gh = parse_statuses(&github);
        assert_eq!(
            (gh[0].name.as_str(), gh[0].state),
            ("ci/deploy", CheckState::Failed)
        );
        assert_eq!(gh[0].detail, "exit 1");
        let fj = parse_statuses(&forgejo);
        assert_eq!(
            fj.iter().map(|c| c.state).collect::<Vec<_>>(),
            vec![CheckState::Pending, CheckState::Success]
        );
        assert_eq!(combined(&fj), Some(CheckState::Pending));

        let jobs = json!([
            {"name": "compile", "status": "success", "stage": "build", "web_url": "https://gl/j/1"},
            {"name": "deploy", "status": "manual", "stage": "deploy"},
            {"name": "unit", "status": "canceled", "stage": "test"}
        ]);
        let gl = parse_jobs(&jobs);
        assert_eq!(
            gl.iter().map(|c| c.state).collect::<Vec<_>>(),
            vec![
                CheckState::Success,
                CheckState::Skipped,
                CheckState::Cancelled
            ]
        );
        assert_eq!(gl[0].detail, "build");
        assert_eq!(combined(&gl), Some(CheckState::Cancelled));
    }

    /// FEAT-0166: every word a host has for a check or a status is one of
    /// the six shared states, read through the host's own answer.
    #[test]
    fn each_hosts_words_for_a_check_are_one_of_the_six_states() {
        use CheckState::*;
        let states = |checks: Vec<Check>| checks.iter().map(|c| c.state).collect::<Vec<_>>();
        // GitHub's check runs: `status` while it runs, `conclusion` after.
        let run = |status: &str, conclusion: Value| json!({"name": "x", "status": status, "conclusion": conclusion});
        let runs = json!({"check_runs": [
            run("queued", Value::Null),
            run("in_progress", Value::Null),
            run("completed", json!("success")),
            run("completed", json!("neutral")),
            run("completed", json!("failure")),
            run("completed", json!("timed_out")),
            run("completed", json!("action_required")),
            run("completed", json!("cancelled")),
            run("completed", json!("stale")),
            run("completed", json!("skipped")),
        ]});
        assert_eq!(
            states(parse_check_runs(&runs)),
            vec![
                Pending, Running, Success, Success, Failed, Failed, Failed, Cancelled, Cancelled,
                Skipped
            ]
        );
        // GitHub's commit statuses say `state`.
        let github = json!({"statuses": [
            {"context": "a", "state": "pending"},
            {"context": "b", "state": "success"},
            {"context": "c", "state": "failure"},
            {"context": "d", "state": "error"},
        ]});
        assert_eq!(
            states(parse_statuses(&github)),
            vec![Pending, Success, Failed, Failed]
        );
        // Forgejo's and Gitea's say `status`, and have a `warning` that
        // has ended and is a state of its own.
        let forgejo = json!({"statuses": [
            {"context": "a", "status": "pending"},
            {"context": "b", "status": "success"},
            {"context": "c", "status": "failure"},
            {"context": "d", "status": "error"},
            {"context": "e", "status": "warning"},
        ]});
        assert_eq!(
            states(parse_statuses(&forgejo)),
            vec![Pending, Success, Failed, Failed, Warning]
        );
        // GitLab's jobs.
        let job = |status: &str| json!({"name": "x", "status": status, "stage": "test"});
        let jobs = json!([
            job("created"),
            job("waiting_for_resource"),
            job("preparing"),
            job("pending"),
            job("scheduled"),
            job("running"),
            job("success"),
            job("failed"),
            job("canceled"),
            job("skipped"),
            job("manual"),
            json!({"name": "lint", "status": "failed", "allow_failure": true}),
            json!({"name": "unit", "status": "failed", "allow_failure": false}),
            json!({"name": "docs", "status": "success", "allow_failure": true}),
        ]);
        assert_eq!(
            states(parse_jobs(&jobs)),
            vec![
                Pending, Pending, Pending, Pending, Pending, Running, Success, Failed, Cancelled,
                Skipped, Skipped, Warning, Failed, Success
            ]
        );
    }

    /// A warning has ended and is neither a pass nor a failure: it shows
    /// over a success, and under everything that is worse or unfinished.
    #[test]
    fn a_warning_adds_up_over_a_success_and_under_the_rest() {
        use CheckState::*;
        let of = |states: &[CheckState]| {
            let checks: Vec<Check> = states
                .iter()
                .map(|s| Check {
                    name: "x".into(),
                    state: *s,
                    detail: String::new(),
                    url: String::new(),
                })
                .collect();
            combined(&checks)
        };
        assert_eq!(of(&[Success, Warning, Skipped]), Some(Warning));
        assert_eq!(of(&[Warning]), Some(Warning));
        assert_eq!(of(&[Warning, Cancelled]), Some(Cancelled));
        assert_eq!(of(&[Warning, Pending]), Some(Pending));
        assert_eq!(of(&[Warning, Running]), Some(Running));
        assert_eq!(of(&[Warning, Failed]), Some(Failed));
    }

    #[test]
    fn the_combined_state_takes_the_worst_and_nothing_is_none() {
        let c = |state| Check {
            name: "x".into(),
            state,
            detail: String::new(),
            url: String::new(),
        };
        assert_eq!(combined(&[]), None);
        assert_eq!(
            combined(&[
                c(CheckState::Success),
                c(CheckState::Failed),
                c(CheckState::Running)
            ]),
            Some(CheckState::Failed)
        );
        assert_eq!(
            combined(&[c(CheckState::Success), c(CheckState::Skipped)]),
            Some(CheckState::Success)
        );
        assert_eq!(
            combined(&[c(CheckState::Skipped), c(CheckState::Skipped)]),
            Some(CheckState::Skipped)
        );
    }

    #[test]
    fn a_new_pull_request_is_written_the_way_each_host_reads_it() {
        let new = NewPull {
            title: "The exporter".into(),
            body: "Why and how.".into(),
            head: "exporter".into(),
            base: "main".into(),
            draft: true,
        };
        let gh = pull_body(Host::GitHub, &new);
        assert_eq!(gh["draft"], json!(true));
        assert_eq!(
            (gh["head"].as_str(), gh["base"].as_str()),
            (Some("exporter"), Some("main"))
        );
        assert_eq!(gh["title"], json!("The exporter"));
        let gl = pull_body(Host::GitLab, &new);
        assert_eq!(gl["title"], json!("Draft: The exporter"));
        assert_eq!(gl["source_branch"], json!("exporter"));
        assert_eq!(gl["target_branch"], json!("main"));
        assert_eq!(gl["description"], json!("Why and how."));
        assert!(gl.get("draft").is_none());
        let fj = pull_body(Host::Forgejo, &new);
        assert_eq!(fj["title"], json!("WIP: The exporter"));
        assert_eq!(fj["body"], json!("Why and how."));
        // A title that already says so is not marked twice, and one that
        // is not a draft is left alone.
        let said = NewPull {
            title: "Draft: The exporter".into(),
            ..new.clone()
        };
        assert_eq!(
            pull_body(Host::GitLab, &said)["title"],
            json!("Draft: The exporter")
        );
        let ready = NewPull {
            draft: false,
            ..new
        };
        assert_eq!(
            pull_body(Host::Forgejo, &ready)["title"],
            json!("The exporter")
        );
        assert_eq!(pull_body(Host::GitHub, &ready)["draft"], json!(false));
    }

    #[test]
    fn a_new_issue_names_its_labels_the_way_each_host_wants() {
        let labels = [
            Label {
                id: 4,
                name: "bug".into(),
            },
            Label {
                id: 9,
                name: "ui".into(),
            },
        ];
        let gh = issue_body(Host::GitHub, "It crashes", "Steps.", &labels);
        assert_eq!(gh["labels"], json!(["bug", "ui"]));
        assert_eq!(gh["body"], json!("Steps."));
        let gl = issue_body(Host::GitLab, "It crashes", "Steps.", &labels);
        assert_eq!(gl["labels"], json!("bug,ui"));
        assert_eq!(gl["description"], json!("Steps."));
        let fj = issue_body(Host::Forgejo, "It crashes", "Steps.", &labels);
        assert_eq!(fj["labels"], json!([4, 9]));
        assert_eq!(
            parse_labels(&json!([{"id": 4, "name": "bug"}, {"id": 5}])),
            vec![labels[0].clone()]
        );
    }
}
