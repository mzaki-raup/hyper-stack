//! The forge client against a local mock server (FEAT-0162): each host's
//! paths, the credential on the wire, the answers reduced to the shared
//! types, the creates' bodies and a refusal as a sentence. The mock
//! records every request, so the tests can also say what was *not* sent:
//! the token is in one header and nowhere else.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use hs_core::git_hosts::{GitCredential, HostKind};
use serde_json::{Value, json};
use tool_git::forge::{
    CheckState, Forge, Host, IssueState, Label, ListState, NewPull, PrState, combined, place_of,
};

const TOKEN: &str = "tok-5f1c-do-not-leak";

/// One request as the server saw it.
#[derive(Debug, Clone, Default)]
struct Seen {
    method: String,
    /// Path and query.
    target: String,
    authorization: String,
    api_version: String,
    body: String,
}

type Route = (&'static str, &'static str, u16, Value);

struct Mock {
    base: String,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl Mock {
    /// Answer each request with the first route whose method matches and
    /// whose text the target contains; anything else is a 404.
    fn serve(routes: Vec<Route>) -> Mock {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    continue;
                }
                let mut parts = line.split_whitespace();
                let mut req = Seen {
                    method: parts.next().unwrap_or_default().to_string(),
                    target: parts.next().unwrap_or_default().to_string(),
                    ..Default::default()
                };
                let mut length = 0usize;
                loop {
                    let mut h = String::new();
                    if reader.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
                        break;
                    }
                    let Some((k, v)) = h.split_once(':') else {
                        continue;
                    };
                    let v = v.trim().to_string();
                    match k.to_ascii_lowercase().as_str() {
                        "authorization" => req.authorization = v,
                        "x-github-api-version" => req.api_version = v,
                        "content-length" => length = v.parse().unwrap_or(0),
                        _ => {}
                    }
                }
                let mut body = vec![0u8; length];
                let _ = reader.read_exact(&mut body);
                req.body = String::from_utf8_lossy(&body).into_owned();
                let hit = routes
                    .iter()
                    .find(|(m, part, ..)| *m == req.method && req.target.contains(part));
                let (status, answer) = match hit {
                    Some((_, _, status, answer)) => (*status, answer.to_string()),
                    None => (404, json!({"message": "Not Found"}).to_string()),
                };
                log.lock().unwrap().push(req);
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
                    answer.len()
                );
            }
        });
        Mock { base, seen }
    }

    fn seen(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }

    fn forge(&self, kind: HostKind, origin_path: &str) -> Forge {
        let cred = GitCredential {
            kind,
            base_url: self.base.clone(),
            ..Default::default()
        };
        let origin = format!("{}/{origin_path}.git", self.base);
        let place = place_of(&cred, &origin).expect("the origin is on the credential's host");
        Forge::new(&cred, TOKEN, place).unwrap()
    }
}

fn block_on<T>(fut: impl std::future::Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(fut)
}

/// The token went in the Authorization header of every request and in
/// no request's address or body.
fn token_only_in_its_header(seen: &[Seen], scheme: &str) {
    assert!(!seen.is_empty());
    for r in seen {
        assert_eq!(r.authorization, format!("{scheme} {TOKEN}"), "{}", r.target);
        assert!(!r.target.contains(TOKEN), "{}", r.target);
        assert!(!r.body.contains(TOKEN), "{}", r.body);
    }
}

#[test]
fn github_lists_checks_and_creates() {
    let pr = json!({
        "number": 12, "title": "Add the parser", "state": "open", "draft": false,
        "user": {"login": "ada"}, "updated_at": "2026-12-01T10:00:00Z",
        "html_url": "https://github.example/ada/engine/pull/12", "merged_at": null,
        "head": {"ref": "parser", "repo": {"full_name": "ada/engine"}},
        "base": {"ref": "main", "repo": {"full_name": "ada/engine"}}
    });
    let issue = json!({
        "number": 21, "title": "It crashes", "state": "open", "comments": 3,
        "user": {"login": "ada"}, "labels": [{"name": "bug"}],
        "html_url": "https://github.example/ada/engine/issues/21"
    });
    let mock = Mock::serve(vec![
        ("GET", "/pulls?", 200, json!([pr.clone()])),
        ("POST", "/pulls", 201, pr),
        (
            "GET",
            "/issues?",
            200,
            json!([issue.clone(), {"number": 12, "title": "Add the parser", "state": "open", "pull_request": {}}]),
        ),
        ("POST", "/issues", 201, issue),
        ("GET", "/labels", 200, json!([{"id": 4, "name": "bug"}])),
        (
            "GET",
            "/check-runs",
            200,
            json!({"check_runs": [{"name": "build", "status": "completed", "conclusion": "success"}]}),
        ),
        (
            "GET",
            "/status",
            200,
            json!({"state": "failure", "statuses": [{"context": "ci/deploy", "state": "failure"}]}),
        ),
        (
            "GET",
            "/repos/ada/engine",
            200,
            json!({"default_branch": "trunk"}),
        ),
    ]);
    let forge = mock.forge(HostKind::GitHub, "ada/engine");
    assert_eq!(forge.host(), Host::GitHub);
    block_on(async {
        let (pulls, more) = forge.pulls(ListState::Open, 1).await.unwrap();
        assert_eq!((pulls.len(), more), (1, false));
        assert_eq!((pulls[0].number, pulls[0].state), (12, PrState::Open));
        // The pull request GitHub lists among the issues is dropped.
        let (issues, _) = forge.issues(ListState::All, 2).await.unwrap();
        assert_eq!(issues.len(), 1);
        assert_eq!((issues[0].number, issues[0].state), (21, IssueState::Open));
        assert_eq!(
            forge.labels().await.unwrap(),
            vec![Label {
                id: 4,
                name: "bug".into()
            }]
        );
        assert_eq!(forge.default_branch().await.unwrap(), "trunk");
        // Check runs and statuses together, and what they add up to.
        let checks = forge.checks("abc123").await.unwrap();
        assert_eq!(checks.len(), 2);
        assert_eq!(combined(&checks), Some(CheckState::Failed));
        let new = NewPull {
            title: "Add the parser".into(),
            body: "Why.".into(),
            head: "parser".into(),
            base: "main".into(),
            draft: true,
        };
        assert_eq!(forge.create_pull(&new).await.unwrap().number, 12);
        let made = forge
            .create_issue(
                "It crashes",
                "Steps.",
                &[Label {
                    id: 4,
                    name: "bug".into(),
                }],
            )
            .await
            .unwrap();
        assert_eq!(made.number, 21);
    });
    let seen = mock.seen();
    token_only_in_its_header(&seen, "Bearer");
    // A GitHub that is not github.com has its API below /api/v3.
    assert!(
        seen.iter()
            .all(|r| r.target.starts_with("/api/v3/repos/ada/engine"))
    );
    assert!(seen.iter().all(|r| r.api_version == "2022-11-28"));
    assert!(
        seen[0]
            .target
            .contains("/pulls?state=open&per_page=50&page=1")
    );
    assert!(
        seen[1]
            .target
            .contains("/issues?state=all&per_page=50&page=2")
    );
    assert!(
        seen.iter()
            .any(|r| r.target.contains("/commits/abc123/check-runs"))
    );
    assert!(
        seen.iter()
            .any(|r| r.target.contains("/commits/abc123/status"))
    );
    let posted: Vec<&Seen> = seen.iter().filter(|r| r.method == "POST").collect();
    let pull: Value = serde_json::from_str(&posted[0].body).unwrap();
    assert_eq!(
        (pull["head"].as_str(), pull["draft"].as_bool()),
        (Some("parser"), Some(true))
    );
    let issue: Value = serde_json::from_str(&posted[1].body).unwrap();
    assert_eq!(issue["labels"], json!(["bug"]));
}

#[test]
fn gitlab_keeps_subgroups_and_counts_merged_as_closed() {
    let mr = |iid: u64, state: &str, updated: &str| {
        json!({
            "iid": iid, "title": "x", "state": state, "author": {"username": "ada"},
            "source_branch": "a", "target_branch": "main",
            "source_project_id": 7, "target_project_id": 7, "updated_at": updated
        })
    };
    let mock = Mock::serve(vec![
        (
            "GET",
            "state=merged",
            200,
            json!([mr(5, "merged", "2026-12-02T10:00:00.000Z")]),
        ),
        (
            "GET",
            "state=closed",
            200,
            json!([mr(4, "closed", "2026-12-03T10:00:00.000Z")]),
        ),
        (
            "GET",
            "/pipelines?",
            200,
            json!([{"id": 88, "status": "running"}]),
        ),
        (
            "GET",
            "/pipelines/88/jobs",
            200,
            json!([
                {"name": "compile", "status": "success", "stage": "build"},
                {"name": "unit", "status": "running", "stage": "test"}
            ]),
        ),
        (
            "GET",
            "/issues?",
            200,
            json!([{"iid": 7, "title": "Slow", "state": "opened", "author": {"username": "grace"}, "labels": ["perf"]}]),
        ),
        (
            "POST",
            "/merge_requests",
            201,
            mr(9, "opened", "2026-12-03T11:00:00.000Z"),
        ),
    ]);
    let forge = mock.forge(HostKind::GitLab, "group/sub/repo");
    block_on(async {
        let (pulls, _) = forge.pulls(ListState::Closed, 1).await.unwrap();
        // Both asked for, newest change first.
        assert_eq!(
            pulls.iter().map(|p| p.number).collect::<Vec<_>>(),
            vec![4, 5]
        );
        assert_eq!(pulls[1].state, PrState::Merged);
        let checks = forge.checks("abc123").await.unwrap();
        assert_eq!(checks.len(), 2);
        assert_eq!(combined(&checks), Some(CheckState::Running));
        let (issues, _) = forge.issues(ListState::Open, 1).await.unwrap();
        assert_eq!(
            (issues[0].number, issues[0].labels.clone()),
            (7, vec!["perf".to_string()])
        );
        let new = NewPull {
            title: "The importer".into(),
            head: "importer".into(),
            base: "main".into(),
            draft: true,
            ..Default::default()
        };
        assert_eq!(forge.create_pull(&new).await.unwrap().number, 9);
    });
    let seen = mock.seen();
    token_only_in_its_header(&seen, "Bearer");
    // The whole path, subgroups kept, as one encoded segment.
    assert!(
        seen.iter()
            .all(|r| r.target.starts_with("/api/v4/projects/group%2Fsub%2Frepo")),
        "{seen:?}"
    );
    assert!(
        seen.iter()
            .any(|r| r.target.contains("/pipelines?sha=abc123"))
    );
    assert!(seen.iter().any(|r| r.target.contains("state=opened")));
    let posted = seen.iter().find(|r| r.method == "POST").unwrap();
    let body: Value = serde_json::from_str(&posted.body).unwrap();
    assert_eq!(body["title"], json!("Draft: The importer"));
    assert_eq!(body["source_branch"], json!("importer"));
}

#[test]
fn forgejo_sends_its_own_token_form_and_reads_statuses() {
    let mock = Mock::serve(vec![
        (
            "GET",
            "/pulls?",
            200,
            json!([{
                "number": 3, "title": "WIP: the exporter", "state": "open", "merged": false,
                "user": {"login": "ada"},
                "head": {"ref": "exporter", "repo": {"full_name": "bob/demo"}},
                "base": {"ref": "main", "repo": {"full_name": "ada/demo"}}
            }]),
        ),
        (
            "GET",
            "/status",
            200,
            json!({"state": "success", "statuses": [{"context": "check / gate", "status": "success"}]}),
        ),
        ("GET", "/issues?", 200, json!([])),
        (
            "POST",
            "/issues",
            201,
            json!({"number": 6, "title": "Typo", "state": "open", "user": {"login": "ada"}}),
        ),
    ]);
    let forge = mock.forge(HostKind::Forgejo, "ada/demo");
    block_on(async {
        let (pulls, _) = forge.pulls(ListState::All, 1).await.unwrap();
        assert_eq!(
            (pulls[0].state, pulls[0].head_is_fork),
            (PrState::Draft, true)
        );
        let checks = forge.checks("abc123").await.unwrap();
        assert_eq!(combined(&checks), Some(CheckState::Success));
        assert!(forge.issues(ListState::Open, 1).await.unwrap().0.is_empty());
        let made = forge
            .create_issue(
                "Typo",
                "",
                &[Label {
                    id: 4,
                    name: "docs".into(),
                }],
            )
            .await
            .unwrap();
        assert_eq!(made.number, 6);
    });
    let seen = mock.seen();
    token_only_in_its_header(&seen, "token");
    assert!(
        seen.iter()
            .all(|r| r.target.starts_with("/api/v1/repos/ada/demo"))
    );
    // Issues without the pull requests, which Forgejo would list too.
    assert!(
        seen.iter()
            .any(|r| r.target.contains("/issues?state=open&type=issues&limit=50"))
    );
    let posted = seen.iter().find(|r| r.method == "POST").unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&posted.body).unwrap()["labels"],
        json!([4])
    );
}

/// A token may read a commit's statuses and not its check runs: what
/// answered is shown, and the read is refused only when neither did.
#[test]
fn github_keeps_the_checks_that_answered_when_the_other_read_is_refused() {
    let status =
        json!({"state": "success", "statuses": [{"context": "ci/deploy", "state": "success"}]});
    let runs = json!({"check_runs": [{"name": "build", "status": "in_progress"}]});
    let refused = json!({"message": "Resource not accessible by integration"});
    // The check runs refused, the statuses read.
    let mock = Mock::serve(vec![
        ("GET", "/check-runs", 403, refused.clone()),
        ("GET", "/status", 200, status.clone()),
    ]);
    let forge = mock.forge(HostKind::GitHub, "ada/engine");
    let checks = block_on(forge.checks("abc123")).unwrap();
    assert_eq!(checks.len(), 1);
    assert_eq!(
        (checks[0].name.as_str(), checks[0].state),
        ("ci/deploy", CheckState::Success)
    );
    // The other way round.
    let mock = Mock::serve(vec![
        ("GET", "/check-runs", 200, runs),
        ("GET", "/status", 404, json!({"message": "Not Found"})),
    ]);
    let forge = mock.forge(HostKind::GitHub, "ada/engine");
    let checks = block_on(forge.checks("abc123")).unwrap();
    assert_eq!(checks.len(), 1);
    assert_eq!(checks[0].state, CheckState::Running);
    // Both refused: the refusal, in words, and not "no checks".
    let mock = Mock::serve(vec![
        ("GET", "/check-runs", 403, refused.clone()),
        ("GET", "/status", 403, refused),
    ]);
    let forge = mock.forge(HostKind::GitHub, "ada/engine");
    let err = block_on(forge.checks("abc123")).unwrap_err();
    assert!(err.contains("not allowed (403)"), "{err}");
    assert!(!err.contains(TOKEN), "{err}");
}

/// Owner and repository go into the address as one encoded segment each.
#[test]
fn a_repositorys_names_are_encoded_into_the_address() {
    let mock = Mock::serve(vec![("GET", "/labels", 200, json!([]))]);
    let cred = GitCredential {
        kind: HostKind::Forgejo,
        base_url: mock.base.clone(),
        ..Default::default()
    };
    // A name with a character an address reads: `+` and `@` are legal in
    // a repository's name and are not legal bare in a path.
    let origin = format!("{}/ada+work/demo@home.git", mock.base);
    let place = place_of(&cred, &origin).expect("two names");
    let forge = Forge::new(&cred, TOKEN, place).unwrap();
    block_on(forge.labels()).unwrap();
    let seen = mock.seen();
    assert!(
        seen[0]
            .target
            .starts_with("/api/v1/repos/ada%2Bwork/demo%40home/labels"),
        "{}",
        seen[0].target
    );
}

/// Against the bench's Forgejo (bench/README.md): `HS_FORGEJO` is
/// `host:port:owner/repo:token`. Without it the test skips itself.
#[test]
fn live_forgejo_lists_and_reads_a_commits_statuses() {
    let Ok(spec) = std::env::var("HS_FORGEJO") else {
        eprintln!("HS_FORGEJO not set; skipping");
        return;
    };
    let parts: Vec<&str> = spec.splitn(4, ':').collect();
    let [host, port, repo, token] = parts[..] else {
        panic!("HS_FORGEJO is host:port:owner/repo:token");
    };
    let base = format!("http://{host}:{port}");
    let cred = GitCredential {
        kind: HostKind::Forgejo,
        base_url: base.clone(),
        ..Default::default()
    };
    let place = place_of(&cred, &format!("{base}/{repo}.git")).expect("a repository's path");
    let forge = Forge::new(&cred, token, place.clone()).unwrap();
    block_on(async {
        let branch = forge.default_branch().await.expect("the repository");
        assert!(!branch.is_empty());
        let (pulls, _) = forge.pulls(ListState::All, 1).await.expect("pull requests");
        let (issues, _) = forge.issues(ListState::All, 1).await.expect("issues");
        // Whatever the bench holds, every row has a number and a page.
        assert!(pulls.iter().all(|p| p.number > 0 && !p.url.is_empty()));
        assert!(issues.iter().all(|i| i.number > 0 && !i.url.is_empty()));
        forge.labels().await.expect("labels");
        // The default branch's head: a commit with statuses or without.
        let checks = forge.checks(&branch).await.expect("statuses");
        assert!(checks.iter().all(|c| !c.name.is_empty()));
        // A wrong token is a refusal in words, and the token is not in it.
        let bad = Forge::new(&cred, "not-a-token", place).unwrap();
        let err = bad.labels().await.unwrap_err();
        assert!(err.contains("401") || err.contains("403"), "{err}");
        assert!(!err.contains("not-a-token"), "{err}");
    });
}

#[test]
fn a_refusal_is_a_sentence_without_the_token() {
    let mock = Mock::serve(vec![(
        "GET",
        "/pulls?",
        401,
        json!({"message": "Bad credentials"}),
    )]);
    let forge = mock.forge(HostKind::Forgejo, "ada/demo");
    block_on(async {
        let err = forge.pulls(ListState::Open, 1).await.unwrap_err();
        assert!(err.contains("refused the credentials (401)"), "{err}");
        assert!(err.contains("Bad credentials"), "{err}");
        assert!(!err.contains(TOKEN), "{err}");
        // A path the server does not have is said too.
        let err = forge.labels().await.unwrap_err();
        assert!(err.contains("not found (404)"), "{err}");
        assert!(!err.contains(TOKEN), "{err}");
    });
    // Nothing answering at all: the address, not the credential.
    let cred = GitCredential {
        kind: HostKind::Forgejo,
        base_url: "http://127.0.0.1:9".into(),
        ..Default::default()
    };
    let place = place_of(&cred, "http://127.0.0.1:9/ada/demo.git").unwrap();
    let gone = Forge::new(&cred, TOKEN, place).unwrap();
    let err = block_on(gone.pulls(ListState::Open, 1)).unwrap_err();
    assert!(!err.contains(TOKEN), "{err}");
}
