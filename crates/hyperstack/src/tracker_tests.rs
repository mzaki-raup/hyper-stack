//! Start Work as it is used (FEAT-0256): the form filled from a server's
//! issue, a branch made in a real repository, and the status asked for.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use hs_core::connections::ConnectionProfile;
use hs_core::paths::DataDir;
use hs_core::runtime::NoopWaker;
use hs_core::secrets::KdfParams;
use hs_core::tool::{Action, OpenRequest, Tool, ToolContext, ToolFactory};
use parking_lot::Mutex;
use serde_json::{Value, json};

const ISSUE: &str = r#"{"number":42,"title":"Fix the login","body":"","state":"open",
    "html_url":"http://127.0.0.1/i/42","user":{"login":"ada"},"labels":[]}"#;

/// A Forgejo of one issue. What is asked of it with PATCH is noted, and
/// refused when `refuses`.
fn forge(refuses: bool) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let asked = Arc::new(Mutex::new(Vec::new()));
    let noted = asked.clone();
    std::thread::spawn(move || {
        for s in listener.incoming().flatten() {
            let noted = noted.clone();
            std::thread::spawn(move || answer(s, refuses, &noted));
        }
    });
    (url, asked)
}

fn answer(mut s: TcpStream, refuses: bool, asked: &Mutex<Vec<String>>) {
    let mut got = Vec::new();
    let mut buf = [0u8; 4096];
    let (head, body) = loop {
        let Ok(n) = s.read(&mut buf) else { return };
        got.extend_from_slice(&buf[..n]);
        let text = String::from_utf8_lossy(&got).into_owned();
        if let Some((head, body)) = text.split_once("\r\n\r\n") {
            let length = (head.lines())
                .filter_map(|l| l.split_once(':'))
                .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                .map_or(0, |(_, v)| v.trim().parse::<usize>().unwrap());
            if body.len() >= length {
                break (head.to_string(), body.to_string());
            }
        }
        if n == 0 {
            return;
        }
    };
    let line = head.lines().next().unwrap_or_default();
    let path = line.split(' ').nth(1).unwrap_or_default();
    let (code, body) = if line.starts_with("PATCH") {
        asked.lock().push(body);
        match refuses {
            true => ("403 Forbidden", r#"{"message":"not yours to move"}"#),
            false => ("200 OK", ISSUE),
        }
    } else if path.ends_with("/version") {
        ("200 OK", r#"{"version":"13.0.0"}"#)
    } else if path.ends_with("/issues/42") {
        ("200 OK", ISSUE)
    } else if path.contains("/issues") {
        ("200 OK", "[]")
    } else {
        ("200 OK", r#"{"full_name":"ada/shop","has_issues":true}"#)
    };
    let _ = write!(
        s,
        "HTTP/1.1 {code}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
}

struct Tab {
    tool: Box<dyn Tool>,
    boot: crate::bootstrap::Boot,
    actions: Vec<Action>,
    ready: bool,
}

fn git(root: &Path, args: &[&str]) -> String {
    let out = hs_core::paths::background_command("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "{args:?}: {out:?}");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

struct Bench {
    tmp: tempfile::TempDir,
    h: Harness<'static, Tab>,
    asked: Arc<Mutex<Vec<String>>>,
}

impl Bench {
    /// A tracker tab on issue 42, with one saved project: a repository, or
    /// a folder that is none.
    fn new(refuses: bool, read_only: bool, repository: bool) -> Bench {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("shop");
        std::fs::create_dir(&root).unwrap();
        if repository {
            git(&root, &["init", "-q", "--initial-branch=main"]);
            git(&root, &["config", "user.name", "Ada"]);
            git(&root, &["config", "user.email", "ada@example.com"]);
            git(&root, &["config", "commit.gpgsign", "false"]);
            git(&root, &["commit", "-q", "--allow-empty", "-m", "one"]);
        }
        let paths = DataDir::resolve(Some(&tmp.path().join("data"))).unwrap();
        let boot = crate::bootstrap::services(paths, Arc::new(NoopWaker), KdfParams::FAST).unwrap();
        let (url, asked) = forge(refuses);
        let s = &boot.services;
        s.projects.write().add_root(&root, "Shop").unwrap();
        let fields = format!("[tracker]\nurl = \"{url}\"\nrepo = \"ada/shop\"");
        let conn = ConnectionProfile {
            id: "forge".into(),
            name: "Forge".into(),
            kind: "forgejo-issues".into(),
            read_only,
            fields: fields.parse().unwrap(),
            ..Default::default()
        };
        s.connections.write().upsert(conn).unwrap();
        let state = json!({ "conn_id": "forge", "item": "#42" });
        let tool = tool_tracker::TrackerFactory.create(s, Some(state));
        let h = Harness::builder()
            .with_size(egui::vec2(1500.0, 900.0))
            .build_ui_state(
                |ui, st: &mut Tab| {
                    if !st.ready {
                        hs_ui::icons::install_fonts(ui.ctx());
                        hs_ui::icons::install_image_loaders(ui.ctx());
                        st.ready = true;
                        return;
                    }
                    st.with(|tool, cx| tool.ui(ui, cx));
                },
                Tab {
                    tool,
                    boot,
                    actions: Vec::new(),
                    ready: false,
                },
            );
        let mut b = Bench { tmp, h, asked };
        b.until("the issue", |b| b.shows("Fix the login"));
        b.h.state_mut().with(|tool, cx| {
            assert!(tool.run_command("tracker.start", cx));
        });
        b.h.run_steps(2);
        b
    }

    fn root(&self) -> std::path::PathBuf {
        self.tmp.path().join("shop")
    }

    fn shows(&self, text: &str) -> bool {
        self.h.query_all_by_label_contains(text).next().is_some()
    }

    fn until(&mut self, what: &str, done: impl Fn(&Bench) -> bool) {
        let start = Instant::now();
        while !done(self) {
            assert!(
                start.elapsed() < Duration::from_secs(15),
                "waited for {what}; on screen: {:?}",
                (self.h.root().children_recursive())
                    .filter_map(|n| n.accesskit_node().label())
                    .collect::<Vec<_>>()
            );
            std::thread::sleep(Duration::from_millis(20));
            self.h.run_steps(1);
        }
    }

    /// Choose the status whose name has `to`, and press Start Work.
    fn start(&mut self, to: Option<&str>) {
        if let Some(to) = to {
            // The dropdown is off until the server's statuses are in, and a
            // click on it then opens nothing (BUG-0233).
            self.until("the statuses", |b| {
                (b.h.query_by_value("Leave as It Is"))
                    .is_some_and(|n| !n.accesskit_node().is_disabled())
            });
            self.h.get_by_value("Leave as It Is").click();
            // The statuses come from the server: they may not be there yet.
            self.until("the status to choose", |b| b.shows(to));
            self.h.get_by_label(to).click();
            self.h.run_steps(3);
        }
        let press = |b: &Bench| {
            let all = b.h.query_all_by_label_contains("Start Work");
            all.last().unwrap().click();
        };
        press(self);
        self.h.run_steps(1);
    }

    fn toasts(&self) -> Vec<String> {
        let text = |a: &Action| match a {
            Action::Toast { text, .. } => Some(text.clone()),
            _ => None,
        };
        self.h.state().actions.iter().filter_map(text).collect()
    }

    fn opened(&self) -> Option<String> {
        self.h.state().actions.iter().find_map(|a| match a {
            Action::OpenTool {
                factory_id,
                request: Some(OpenRequest::File { uri, .. }),
            } if factory_id == "editor" => Some(uri.clone()),
            _ => None,
        })
    }

    fn branch(&self) -> String {
        git(&self.root(), &["rev-parse", "--abbrev-ref", "HEAD"])
    }
}

impl Tab {
    fn with<R>(&mut self, f: impl FnOnce(&mut dyn Tool, &mut ToolContext) -> R) -> R {
        let mut cx = ToolContext {
            services: &self.boot.services,
            tab_id: 1,
            env_id: None,
            actions: &mut self.actions,
            is_home: false,
        };
        f(self.tool.as_mut(), &mut cx)
    }
}

#[test]
fn a_branch_a_status_and_the_project_in_one_step() {
    let mut b = Bench::new(false, false, true);
    b.start(Some("Closed"));
    b.until("the status", |b| !b.asked.lock().is_empty());
    assert_eq!(b.branch(), "42-fix-the-login");
    let sent: Value = serde_json::from_str(&b.asked.lock()[0]).unwrap();
    assert_eq!(sent, json!({ "state": "closed" }));
    assert_eq!(b.opened(), Some(b.root().to_string_lossy().into_owned()));
}

#[test]
fn a_refused_status_leaves_the_branch_and_says_why() {
    let mut b = Bench::new(true, false, true);
    b.start(Some("Closed"));
    b.until("the refusal", |b| {
        b.toasts().iter().any(|t| t.contains("not yours to move"))
    });
    assert_eq!(b.branch(), "42-fix-the-login");
}

#[test]
fn a_read_only_tracker_gives_a_branch_and_moves_nothing() {
    let mut b = Bench::new(false, true, true);
    assert!(b.shows("Refused: this connection is read-only."));
    b.start(None);
    b.until("the project", |b| b.opened().is_some());
    assert_eq!(b.branch(), "42-fix-the-login");
    assert!(b.asked.lock().is_empty());
}

#[test]
fn no_branch_means_nothing_else_happens() {
    let mut b = Bench::new(false, false, false);
    b.start(Some("Closed"));
    b.until("git's reason", |b| !b.toasts().is_empty());
    b.h.run_steps(5);
    assert!(
        b.toasts()[0].contains("not a git repository"),
        "{:?}",
        b.toasts()
    );
    assert!(b.asked.lock().is_empty() && b.opened().is_none());
    assert!(b.shows("Start work on #42"), "the form stays");
}
