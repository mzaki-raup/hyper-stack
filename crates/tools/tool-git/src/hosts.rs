//! The hosts' REST APIs, as far as the Git activity needs them
//! (docs/tools/git-activity.md §3): **Fetch Project** lists the
//! repositories a credential can see, and **Test** asks who the token
//! belongs to. One request shape per host kind; the answers are reduced
//! to [`Project`] so the form never sees a host's own JSON.
//!
//! Every call is `async` on the tokio runtime and returns through a slot
//! the caller polls; nothing here blocks the UI thread (ADR-013).

use hs_core::git_hosts::{GitCredential, HostKind};
use serde_json::Value;

/// How long a host may take to say its version.
const VERSION_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// One repository a host lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    /// `owner/name`.
    pub full_name: String,
    pub description: String,
    pub clone_url: String,
    pub default_branch: String,
    pub private: bool,
    /// The owner's or project's picture, when the host lists one; the
    /// form offers it as the repository icon (§3, phase 6).
    pub avatar_url: String,
}

/// The URL of one page of the listing. With a token: everything the
/// account can see (owned, collaborated, organisations). Without one
/// (an anonymous credential, FEAT-0100): the public repositories - the
/// login's own on GitHub, GitLab and Bitbucket, the instance's on
/// Forgejo and Gitea. `None` when the host kind has no listing, or the
/// anonymous form needs a login the credential does not carry.
pub fn page_url(cred: &GitCredential, token: &str, base: &str, page: u32) -> Option<String> {
    let user = cred.username.trim();
    let anonymous = token.is_empty();
    Some(match (cred.kind, anonymous) {
        (HostKind::GitHub, false) => format!(
            "{base}/user/repos?per_page=100&page={page}&sort=updated&affiliation=owner,collaborator,organization_member"
        ),
        (HostKind::GitHub, true) if !user.is_empty() => {
            format!("{base}/users/{user}/repos?per_page=100&page={page}&sort=updated")
        }
        (HostKind::GitLab, false) => format!(
            "{base}/api/v4/projects?membership=true&simple=true&per_page=100&page={page}&order_by=last_activity_at"
        ),
        (HostKind::GitLab, true) if !user.is_empty() => format!(
            "{base}/api/v4/users/{user}/projects?simple=true&per_page=100&page={page}&order_by=last_activity_at"
        ),
        (HostKind::Forgejo | HostKind::Gitea, false) => {
            format!("{base}/api/v1/user/repos?limit=50&page={page}")
        }
        (HostKind::Forgejo | HostKind::Gitea, true) => {
            format!("{base}/api/v1/repos/search?limit=50&page={page}")
        }
        (HostKind::Bitbucket, false) => {
            format!("{base}/2.0/repositories?role=member&pagelen=100&page={page}")
        }
        (HostKind::Bitbucket, true) if !user.is_empty() => {
            format!("{base}/2.0/repositories/{user}?pagelen=100&page={page}")
        }
        _ => return None,
    })
}

/// GitHub's API lives on a different host than its pages.
pub(crate) fn api_base(cred: &GitCredential) -> String {
    let host = cred.host();
    match cred.kind {
        HostKind::GitHub if host == "https://github.com" => "https://api.github.com".into(),
        HostKind::GitHub => format!("{host}/api/v3"),
        HostKind::Bitbucket if host == "https://bitbucket.org" => {
            "https://api.bitbucket.org".into()
        }
        _ => host,
    }
}

fn whoami_url(cred: &GitCredential) -> Option<String> {
    let base = api_base(cred);
    Some(match cred.kind {
        HostKind::GitHub => format!("{base}/user"),
        HostKind::GitLab => format!("{base}/api/v4/user"),
        HostKind::Forgejo | HostKind::Gitea => format!("{base}/api/v1/user"),
        HostKind::Bitbucket => format!("{base}/2.0/user"),
        HostKind::Azure | HostKind::Generic => return None,
    })
}

fn request(
    http: &reqwest::Client,
    url: &str,
    cred: &GitCredential,
    token: &str,
) -> reqwest::RequestBuilder {
    let mut r = http.get(url).header("Accept", "application/json");
    if !token.is_empty() {
        r = match cred.kind {
            // Bitbucket app passwords are basic auth; everything else
            // takes a bearer token (GitLab accepts it for PATs too).
            HostKind::Bitbucket => r.basic_auth(&cred.username, Some(token)),
            _ => r.bearer_auth(token),
        };
    }
    if cred.kind == HostKind::GitHub {
        r = r.header("X-GitHub-Api-Version", "2022-11-28");
    }
    r
}

/// The login the token belongs to.
pub async fn whoami(
    http: &reqwest::Client,
    cred: &GitCredential,
    token: &str,
) -> Result<String, String> {
    let url = whoami_url(cred).ok_or_else(|| "this host kind has no API".to_string())?;
    let resp = request(http, &url, cred, token)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let status = resp.status();
    let body: Value = resp.json().await.map_err(|e| e.to_string())?;
    if !status.is_success() {
        return Err(format!("{status}: {}", error_text(&body)));
    }
    parse_whoami(cred.kind, &body).ok_or_else(|| "no login in the answer".into())
}

/// Where a host says which version it runs (CR-0100). github.com,
/// Bitbucket Cloud and Azure DevOps Services have no version to give.
fn version_url(cred: &GitCredential) -> Option<String> {
    let base = api_base(cred);
    Some(match cred.kind {
        HostKind::GitHub if cred.host() == "https://github.com" => return None,
        // GitHub Enterprise Server.
        HostKind::GitHub => format!("{base}/meta"),
        HostKind::GitLab => format!("{base}/api/v4/version"),
        HostKind::Forgejo | HostKind::Gitea => format!("{base}/api/v1/version"),
        HostKind::Bitbucket | HostKind::Azure | HostKind::Generic => return None,
    })
}

/// The version in a host's answer: `installed_version` from GitHub
/// Enterprise's `/meta`, `version` from the others.
pub fn parse_version(kind: HostKind, body: &Value) -> String {
    match kind {
        HostKind::GitHub => s(body, "installed_version"),
        _ => s(body, "version"),
    }
}

/// The version the host runs, or empty when it has none to give or
/// refuses: the header then shows no version, never an error.
///
/// The list of repositories waits for this, and the client only gives up
/// on a silent connection after two minutes, so the request has its own
/// limit (BUG-0198).
pub async fn version(http: &reqwest::Client, cred: &GitCredential, token: &str) -> String {
    let Some(url) = version_url(cred) else {
        return String::new();
    };
    let asked = request(http, &url, cred, token).timeout(VERSION_TIMEOUT);
    let Ok(resp) = asked.send().await else {
        return String::new();
    };
    if !resp.status().is_success() {
        return String::new();
    }
    match resp.json::<Value>().await {
        Ok(body) => parse_version(cred.kind, &body),
        Err(_) => String::new(),
    }
}

/// Every repository the credential can see, page after page.
pub async fn list_projects(
    http: &reqwest::Client,
    cred: &GitCredential,
    token: &str,
) -> Result<Vec<Project>, String> {
    let base = api_base(cred);
    let mut out = Vec::new();
    for page in 1..=20u32 {
        let url = page_url(cred, token, &base, page).ok_or_else(|| {
            if cred.kind.lists_projects() {
                "an anonymous credential lists a login's public repositories: give the credential a username".to_string()
            } else {
                "this host kind lists no projects".to_string()
            }
        })?;
        let resp = request(http, &url, cred, token)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        let status = resp.status();
        let body: Value = resp.json().await.map_err(|e| e.to_string())?;
        if !status.is_success() {
            return Err(format!("{status}: {}", error_text(&body)));
        }
        let (items, more) = parse_projects(cred.kind, &body);
        let n = items.len();
        out.extend(items);
        if n == 0 || !more {
            break;
        }
    }
    out.sort_by_key(|p| p.full_name.to_lowercase());
    out.dedup_by(|a, b| a.full_name == b.full_name);
    Ok(out)
}

fn error_text(body: &Value) -> String {
    body.get("message")
        .or_else(|| body.get("error"))
        .or_else(|| body.get("error_description"))
        .and_then(Value::as_str)
        .unwrap_or("request refused")
        .to_string()
}

/// Download a project's avatar for use as the repository icon: the
/// bytes and the file extension the content type says.
pub async fn fetch_avatar(http: &reqwest::Client, url: &str) -> Result<(Vec<u8>, String), String> {
    let resp = http.get(url).send().await.map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("{}", resp.status()));
    }
    let ext = match resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
    {
        t if t.contains("png") => "png",
        t if t.contains("jpeg") || t.contains("jpg") => "jpg",
        t if t.contains("gif") => "gif",
        t if t.contains("webp") => "webp",
        t if t.contains("svg") => "svg",
        _ => "png",
    }
    .to_string();
    let bytes = resp.bytes().await.map_err(|e| e.to_string())?;
    Ok((bytes.to_vec(), ext))
}

/// The login field of each host's "current user" answer.
pub fn parse_whoami(kind: HostKind, body: &Value) -> Option<String> {
    let key = match kind {
        HostKind::GitHub | HostKind::Forgejo | HostKind::Gitea => "login",
        HostKind::GitLab | HostKind::Bitbucket => "username",
        HostKind::Azure | HostKind::Generic => return None,
    };
    body.get(key).and_then(Value::as_str).map(str::to_string)
}

fn s(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or("").to_string()
}

/// One page of a host's listing as projects, and whether a page may
/// follow (a full page, or Bitbucket's `next`).
pub fn parse_projects(kind: HostKind, body: &Value) -> (Vec<Project>, bool) {
    match kind {
        HostKind::GitHub | HostKind::Forgejo | HostKind::Gitea => {
            // Forgejo's search answers `{ ok, data: [...] }`; the other
            // listings are a bare array.
            let list = body.get("data").filter(|d| d.is_array()).unwrap_or(body);
            let items: Vec<Project> = list
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|r| Project {
                            full_name: s(r, "full_name"),
                            description: s(r, "description"),
                            clone_url: s(r, "clone_url"),
                            default_branch: s(r, "default_branch"),
                            private: r.get("private").and_then(Value::as_bool).unwrap_or(false),
                            avatar_url: {
                                let own = s(r, "avatar_url");
                                if own.is_empty() {
                                    r.pointer("/owner/avatar_url")
                                        .and_then(Value::as_str)
                                        .unwrap_or("")
                                        .to_string()
                                } else {
                                    own
                                }
                            },
                        })
                        .filter(|p| !p.full_name.is_empty())
                        .collect()
                })
                .unwrap_or_default();
            let full = if kind == HostKind::GitHub { 100 } else { 50 };
            let more = items.len() >= full;
            (items, more)
        }
        HostKind::GitLab => {
            let items: Vec<Project> = body
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|r| Project {
                            full_name: s(r, "path_with_namespace"),
                            description: s(r, "description"),
                            clone_url: s(r, "http_url_to_repo"),
                            default_branch: s(r, "default_branch"),
                            private: r.get("visibility").and_then(Value::as_str) != Some("public"),
                            avatar_url: {
                                let own = s(r, "avatar_url");
                                if own.is_empty() {
                                    r.pointer("/namespace/avatar_url")
                                        .and_then(Value::as_str)
                                        .unwrap_or("")
                                        .to_string()
                                } else {
                                    own
                                }
                            },
                        })
                        .filter(|p| !p.full_name.is_empty())
                        .collect()
                })
                .unwrap_or_default();
            let more = items.len() >= 100;
            (items, more)
        }
        HostKind::Bitbucket => {
            let items: Vec<Project> = body
                .get("values")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .map(|r| {
                            let https = r
                                .pointer("/links/clone")
                                .and_then(Value::as_array)
                                .and_then(|links| {
                                    links.iter().find(|l| {
                                        l.get("name").and_then(Value::as_str) == Some("https")
                                    })
                                })
                                .map(|l| s(l, "href"))
                                .unwrap_or_default();
                            Project {
                                full_name: s(r, "full_name"),
                                description: s(r, "description"),
                                clone_url: https,
                                default_branch: r
                                    .pointer("/mainbranch/name")
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .to_string(),
                                private: r
                                    .get("is_private")
                                    .and_then(Value::as_bool)
                                    .unwrap_or(false),
                                avatar_url: r
                                    .pointer("/links/avatar/href")
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .to_string(),
                            }
                        })
                        .filter(|p| !p.full_name.is_empty())
                        .collect()
                })
                .unwrap_or_default();
            let more = body.get("next").and_then(Value::as_str).is_some();
            (items, more)
        }
        HostKind::Azure | HostKind::Generic => (Vec::new(), false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// FEAT-0100: a credential without a token still lists what is
    /// public, and Forgejo's search envelope reads like its bare list.
    #[test]
    fn an_anonymous_credential_lists_public_repositories() {
        let mut cred = GitCredential {
            kind: HostKind::Forgejo,
            base_url: "https://git.example".into(),
            ..Default::default()
        };
        assert_eq!(
            page_url(&cred, "", "https://git.example", 2).as_deref(),
            Some("https://git.example/api/v1/repos/search?limit=50&page=2")
        );
        assert_eq!(
            page_url(&cred, "tok", "https://git.example", 1).as_deref(),
            Some("https://git.example/api/v1/user/repos?limit=50&page=1")
        );
        cred.kind = HostKind::GitHub;
        assert!(
            page_url(&cred, "", "https://api.github.com", 1).is_none(),
            "needs a login"
        );
        cred.username = "ada".into();
        assert_eq!(
            page_url(&cred, "", "https://api.github.com", 1).as_deref(),
            Some("https://api.github.com/users/ada/repos?per_page=100&page=1&sort=updated")
        );
        cred.kind = HostKind::Generic;
        assert!(page_url(&cred, "tok", "https://x", 1).is_none());
        let body = serde_json::json!({"ok": true, "data": [
            {"full_name": "owner/hyper-stack", "clone_url": "https://git.example/owner/hyper-stack.git", "default_branch": "main", "private": false}
        ]});
        let (items, more) = parse_projects(HostKind::Forgejo, &body);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].full_name, "owner/hyper-stack");
        assert!(!more);
    }
    use serde_json::json;

    #[test]
    fn github_and_gitea_list_full_name_and_clone_url() {
        let body = json!([
            {"full_name": "owner/hyper-stack", "description": "d", "clone_url": "https://github.com/owner/hyper-stack.git", "default_branch": "main", "private": true, "owner": {"avatar_url": "https://avatars.example/1"}},
            {"full_name": "", "clone_url": "x"}
        ]);
        let (items, more) = parse_projects(HostKind::GitHub, &body);
        assert_eq!(items.len(), 1, "a row without a name is dropped");
        assert_eq!(items[0].full_name, "owner/hyper-stack");
        assert!(items[0].private);
        assert_eq!(items[0].avatar_url, "https://avatars.example/1");
        assert!(!more, "a short page is the last one");
        let (items, _) = parse_projects(HostKind::Forgejo, &body);
        assert_eq!(
            items[0].clone_url,
            "https://github.com/owner/hyper-stack.git"
        );
    }

    #[test]
    fn gitlab_uses_its_own_names() {
        let body = json!([
            {"path_with_namespace": "group/app", "http_url_to_repo": "https://gitlab.com/group/app.git", "default_branch": "main", "visibility": "private", "description": null}
        ]);
        let (items, _) = parse_projects(HostKind::GitLab, &body);
        assert_eq!(items[0].full_name, "group/app");
        assert_eq!(items[0].clone_url, "https://gitlab.com/group/app.git");
        assert!(items[0].private);
        assert_eq!(items[0].description, "");
    }

    #[test]
    fn bitbucket_pages_through_next_and_picks_the_https_clone_link() {
        let body = json!({
            "values": [{
                "full_name": "team/repo",
                "is_private": false,
                "mainbranch": {"name": "master"},
                "links": {"clone": [
                    {"name": "ssh", "href": "git@bitbucket.org:team/repo.git"},
                    {"name": "https", "href": "https://bitbucket.org/team/repo.git"}
                ]}
            }],
            "next": "https://api.bitbucket.org/2.0/repositories?page=2"
        });
        let (items, more) = parse_projects(HostKind::Bitbucket, &body);
        assert_eq!(items[0].clone_url, "https://bitbucket.org/team/repo.git");
        assert_eq!(items[0].default_branch, "master");
        assert!(more);
    }

    #[test]
    fn whoami_reads_login_or_username() {
        assert_eq!(
            parse_whoami(HostKind::GitHub, &json!({"login": "me"})).as_deref(),
            Some("me")
        );
        assert_eq!(
            parse_whoami(HostKind::GitLab, &json!({"username": "me"})).as_deref(),
            Some("me")
        );
        assert_eq!(
            parse_whoami(HostKind::Generic, &json!({"login": "me"})),
            None
        );
    }

    #[test]
    fn github_api_lives_on_its_own_host() {
        let c = GitCredential {
            kind: HostKind::GitHub,
            base_url: "https://github.com".into(),
            ..Default::default()
        };
        assert_eq!(api_base(&c), "https://api.github.com");
        let e = GitCredential {
            kind: HostKind::GitHub,
            base_url: "https://github.example.com/".into(),
            ..Default::default()
        };
        assert_eq!(api_base(&e), "https://github.example.com/api/v3");
        let f = GitCredential {
            kind: HostKind::Forgejo,
            base_url: "https://git.zacx.net".into(),
            ..Default::default()
        };
        assert_eq!(
            whoami_url(&f).as_deref(),
            Some("https://git.zacx.net/api/v1/user")
        );
    }

    /// CR-0100: a self-hosted forge says its version; github.com and the
    /// kinds with no version API are never asked.
    #[test]
    fn a_host_is_asked_its_version_only_where_it_has_one() {
        let at = |kind, base_url: &str| GitCredential {
            kind,
            base_url: base_url.into(),
            ..Default::default()
        };
        assert_eq!(
            version_url(&at(HostKind::Forgejo, "https://git.zacx.net")).as_deref(),
            Some("https://git.zacx.net/api/v1/version")
        );
        assert_eq!(
            version_url(&at(HostKind::GitLab, "https://gitlab.example.com")).as_deref(),
            Some("https://gitlab.example.com/api/v4/version")
        );
        assert_eq!(
            version_url(&at(HostKind::GitHub, "https://github.example.com")).as_deref(),
            Some("https://github.example.com/api/v3/meta")
        );
        assert_eq!(
            version_url(&at(HostKind::GitHub, "https://github.com")),
            None
        );
        assert_eq!(
            version_url(&at(HostKind::Bitbucket, "https://bitbucket.org")),
            None
        );
        assert_eq!(
            parse_version(
                HostKind::Forgejo,
                &json!({"version": "11.0.3+gitea-1.22.0"})
            ),
            "11.0.3+gitea-1.22.0"
        );
        assert_eq!(
            parse_version(HostKind::GitHub, &json!({"installed_version": "3.14.2"})),
            "3.14.2"
        );
        assert_eq!(
            parse_version(
                HostKind::GitLab,
                &json!({"version": "17.5.1-ee", "revision": "abc"})
            ),
            "17.5.1-ee"
        );
        // github.com's /meta has no installed_version.
        assert_eq!(parse_version(HostKind::GitHub, &json!({"hooks": []})), "");
        // A host that cannot be reached gives no version, not an error.
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        let http = reqwest::Client::new();
        assert_eq!(
            rt.block_on(version(
                &http,
                &at(HostKind::Forgejo, "http://127.0.0.1:9"),
                ""
            )),
            ""
        );
        assert_eq!(
            rt.block_on(version(
                &http,
                &at(HostKind::GitHub, "https://github.com"),
                ""
            )),
            "",
            "github.com is not asked"
        );
    }
}
