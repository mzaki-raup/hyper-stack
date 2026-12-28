//! Files dropped on the window (FEAT-0222): who takes them.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use hs_core::Services;
use hs_core::connections::ConnectionProfile;
use hs_core::environments::Environment;
use hs_core::objstore::http_profile::WebdavFields;
use hs_core::paths::DataDir;
use hs_core::runtime::NoopWaker;
use hs_core::secrets::KdfParams;
use hs_core::tool::{Action, Tool, ToolContext, ToolFactory};

use crate::drops::{give, opener};

fn boot(dir: &Path) -> crate::bootstrap::Boot {
    let paths = DataDir::resolve(Some(&dir.join("data"))).unwrap();
    crate::bootstrap::services(paths, Arc::new(NoopWaker), KdfParams::FAST).unwrap()
}

type Sent = Arc<Mutex<Vec<(String, String)>>>;

/// A share that takes everything: its address, and each file it was sent
/// as path and body.
fn share() -> (String, Sent) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let sent = Sent::default();
    let log = sent.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let log = log.clone();
            std::thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 {
                        return;
                    }
                    let mut words = line.split_whitespace();
                    let method = words.next().unwrap_or_default().to_string();
                    let path = words.next().unwrap_or_default().to_string();
                    let mut length = 0;
                    loop {
                        let mut h = String::new();
                        if reader.read_line(&mut h).unwrap_or(0) == 0 {
                            return;
                        }
                        if h.trim_end().is_empty() {
                            break;
                        }
                        if let Some(n) = h.to_ascii_lowercase().strip_prefix("content-length:") {
                            length = n.trim().parse().unwrap_or(0);
                        }
                    }
                    let mut body = vec![0; length];
                    if reader.read_exact(&mut body).is_err() {
                        return;
                    }
                    if method == "PUT" {
                        let body = String::from_utf8_lossy(&body).into_owned();
                        log.lock().unwrap().push((path, body));
                    }
                    let reply = "HTTP/1.1 201 Created\r\nContent-Length: 0\r\n\r\n";
                    if stream.write_all(reply.as_bytes()).is_err() {
                        return;
                    }
                }
            });
        }
    });
    (base, sent)
}

/// A tab on a saved share at `url`, with a listing in front.
fn store(s: &Services, url: &str, env: Option<String>) -> Box<dyn Tool> {
    let mut profile = ConnectionProfile {
        name: "Bench Share".into(),
        kind: "webdav".into(),
        environment: env,
        ..Default::default()
    };
    WebdavFields {
        url: url.into(),
        ..Default::default()
    }
    .write_into(&mut profile.fields);
    let id = profile.id.clone();
    s.connections.write().upsert(profile).unwrap();
    let state = serde_json::json!({ "conn_id": id, "bucket": "/", "prefix": "in/" });
    tool_s3::S3Factory.create(s, Some(state))
}

fn context<'a>(s: &'a Services, actions: &'a mut Vec<Action>, is_home: bool) -> ToolContext<'a> {
    ToolContext {
        services: s,
        tab_id: 1,
        env_id: None,
        actions,
        is_home,
    }
}

fn drop_on(tool: &mut dyn Tool, s: &Services, is_home: bool) -> Vec<PathBuf> {
    let mut actions = Vec::new();
    give(
        Some(tool),
        vec![PathBuf::from("report.csv")],
        &mut context(s, &mut actions, is_home),
    )
}

#[test]
fn a_listing_takes_a_drop_and_other_tabs_leave_it_to_be_opened() {
    let dir = tempfile::tempdir().unwrap();
    let boot = boot(dir.path());
    let s = &boot.services;
    let (url, _) = share();

    let mut listing = store(s, &url, None);
    let hint = listing.drop_hint(s).expect("a listing takes files");
    assert!(hint.ends_with(" /in/"), "it says where: {hint}");
    assert!(drop_on(listing.as_mut(), s, false).is_empty());

    // Nothing connected, the activity's dashboard, another tool, no tab.
    let mut idle = tool_s3::S3Factory.create(s, None);
    assert_eq!(idle.drop_hint(s), None);
    assert_eq!(drop_on(idle.as_mut(), s, false).len(), 1);
    assert_eq!(drop_on(listing.as_mut(), s, true).len(), 1);
    let mut editor = tool_editor::EditorFactory.create(s, None);
    assert_eq!(drop_on(editor.as_mut(), s, false).len(), 1);
    let mut actions = Vec::new();
    let two = vec![PathBuf::from("a"), PathBuf::from("b")];
    let left = give(None, two, &mut context(s, &mut actions, false));
    assert_eq!(left.len(), 2);
}

struct Tab<'s> {
    tool: Box<dyn Tool>,
    services: &'s Services,
    actions: Vec<Action>,
    ready: bool,
}

fn window<'s>(services: &'s Services, tool: Box<dyn Tool>) -> Harness<'s, Tab<'s>> {
    Harness::builder()
        .with_size(egui::vec2(1400.0, 900.0))
        .build_ui_state(
            |ui, st: &mut Tab| {
                if !st.ready {
                    hs_ui::icons::install_fonts(ui.ctx());
                    hs_ui::icons::install_image_loaders(ui.ctx());
                    st.ready = true;
                    return;
                }
                let mut cx = context(st.services, &mut st.actions, false);
                ui.horizontal_wrapped(|ui| st.tool.toolbar(ui, &mut cx));
                st.tool.ui(ui, &mut cx);
            },
            Tab {
                tool,
                services,
                actions: Vec::new(),
                ready: false,
            },
        )
}

/// A folder with a file in it and one a level down, beside a loose file.
fn files(dir: &Path) -> Vec<PathBuf> {
    let photos = dir.join("photos");
    std::fs::create_dir_all(photos.join("old")).unwrap();
    std::fs::write(photos.join("a.txt"), "first").unwrap();
    std::fs::write(photos.join("old").join("b.txt"), "second").unwrap();
    std::fs::write(dir.join("loose.txt"), "third").unwrap();
    vec![photos, dir.join("loose.txt")]
}

fn drop_files(h: &mut Harness<'_, Tab<'_>>, paths: Vec<PathBuf>) {
    let st = h.state_mut();
    let mut cx = context(st.services, &mut st.actions, false);
    assert!(give(Some(st.tool.as_mut()), paths, &mut cx).is_empty());
    for _ in 0..4 {
        h.step();
    }
}

#[test]
fn a_drop_uploads_only_after_the_question_and_keeps_a_folders_shape() {
    let dir = tempfile::tempdir().unwrap();
    let boot = boot(dir.path());
    let s = &boot.services;
    let (url, sent) = share();
    let title = s.t("drop-upload-title");
    let mut h = window(s, store(s, &url, None));
    h.step();

    // Cancelled: nothing leaves the machine.
    drop_files(&mut h, files(dir.path()));
    assert_eq!(h.query_all_by_label(&title).count(), 1);
    assert!(h.query_by_label_contains("photos, loose.txt").is_some());
    h.get_by_label(&s.t("cancel")).click();
    for _ in 0..4 {
        h.step();
    }
    assert_eq!(h.query_all_by_label(&title).count(), 0);
    std::thread::sleep(Duration::from_millis(200));
    assert!(sent.lock().unwrap().is_empty(), "nothing was sent");

    drop_files(&mut h, files(dir.path()));
    // The question's button is drawn last, over the toolbar's own Upload.
    h.query_all_by_label(&s.t("drop-upload"))
        .last()
        .expect("the question's button")
        .click();
    let deadline = Instant::now() + Duration::from_secs(10);
    while sent.lock().unwrap().len() < 3 && Instant::now() < deadline {
        h.step();
        std::thread::sleep(Duration::from_millis(20));
    }
    let mut got = sent.lock().unwrap().clone();
    got.sort();
    let want = [
        ("/in/loose.txt", "third"),
        ("/in/photos/a.txt", "first"),
        ("/in/photos/old/b.txt", "second"),
    ];
    assert_eq!(got, want.map(|(p, b)| (p.to_string(), b.to_string())));
}

#[test]
fn a_protected_environment_refuses_a_drop() {
    let dir = tempfile::tempdir().unwrap();
    let boot = boot(dir.path());
    let s = &boot.services;
    let (url, sent) = share();
    let prod = Environment {
        name: "Bench Prod".into(),
        protected: true,
        ..Default::default()
    };
    let env = prod.id.clone();
    s.environments.write().upsert(prod).unwrap();
    let mut h = window(s, store(s, &url, Some(env)));
    h.step();
    // Taken, so the files are not opened instead, and refused with why.
    drop_files(&mut h, files(dir.path()));
    assert_eq!(h.query_all_by_label(&s.t("drop-upload-title")).count(), 0);
    let said = h
        .state()
        .actions
        .iter()
        .any(|a| matches!(a, Action::Toast { text, .. } if text.contains("Bench Prod")));
    assert!(said, "a toast names the environment");
    assert!(sent.lock().unwrap().is_empty());
}

#[test]
fn a_picture_opens_in_graphics_and_the_rest_in_the_editor() {
    assert_eq!(opener(Path::new("in/photo.PNG")), "graphics");
    assert_eq!(opener(Path::new("in/notes.md")), "editor");
    assert_eq!(opener(Path::new("in/folder")), "editor");
}
