//! Files dropped on the window (FEAT-0222) and items dragged from one tool
//! to another (FEAT-0223): who takes them.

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
use hs_core::tool::{Action, DragItem, OpenRequest, Tool, ToolContext, ToolFactory};

use crate::drops::{give, opener};

fn boot(dir: &Path) -> crate::bootstrap::Boot {
    let paths = DataDir::resolve(Some(&dir.join("data"))).unwrap();
    crate::bootstrap::services(paths, Arc::new(NoopWaker), KdfParams::FAST).unwrap()
}

type Sent = Arc<Mutex<Vec<(String, String)>>>;

/// What the share lists: its folder and one file.
const LISTING: &str = r#"<multistatus xmlns="DAV:">
<response><href>/in/</href><propstat><prop><resourcetype><collection/></resourcetype></prop></propstat></response>
<response><href>/in/remote.txt</href><propstat><prop><resourcetype/><getcontentlength>14</getcontentlength></prop></propstat></response>
</multistatus>"#;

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
                    let (status, body) = match method.as_str() {
                        "PROPFIND" => ("207 Multi-Status", LISTING),
                        "GET" => ("200 OK", "from the share"),
                        _ => ("201 Created", ""),
                    };
                    let reply = format!(
                        "HTTP/1.1 {status}\r\nContent-Length: {}\r\n\r\n{body}",
                        body.len()
                    );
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

fn a_file() -> DragItem {
    DragItem::Files(vec![PathBuf::from("report.csv")])
}

/// Whether `tool` took a dropped file.
fn takes(tool: &mut dyn Tool, s: &Services, is_home: bool) -> bool {
    let mut actions = Vec::new();
    let mut cx = context(s, &mut actions, is_home);
    give(Some(tool), a_file(), &mut cx).is_none()
}

#[test]
fn a_listing_takes_a_drop_and_other_tabs_leave_it_to_be_opened() {
    let dir = tempfile::tempdir().unwrap();
    let boot = boot(dir.path());
    let s = &boot.services;
    let (url, _) = share();

    let mut listing = store(s, &url, None);
    let hint = listing
        .drop_hint(&a_file(), s)
        .expect("a listing takes files");
    assert!(hint.ends_with(" /in/"), "it says where: {hint}");
    assert!(takes(listing.as_mut(), s, false));

    // Nothing connected, the activity's dashboard, another tool, no tab.
    let mut idle = tool_s3::S3Factory.create(s, None);
    assert_eq!(idle.drop_hint(&a_file(), s), None);
    assert!(!takes(idle.as_mut(), s, false));
    assert!(!takes(listing.as_mut(), s, true));
    let mut editor = tool_editor::EditorFactory.create(s, None);
    assert!(!takes(editor.as_mut(), s, false));
    let mut actions = Vec::new();
    let left = give(None, a_file(), &mut context(s, &mut actions, false));
    assert_eq!(left, Some(a_file()), "handed back whole");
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
    let item = DragItem::Files(paths);
    assert!(give(Some(st.tool.as_mut()), item, &mut cx).is_none());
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

/// Press at `from`, move, and say what is being dragged; then let go.
fn drag(h: &mut Harness<'_, Tab<'_>>, from: egui::Pos2) -> Option<DragItem> {
    h.hover_at(from);
    h.step();
    h.drag_at(from);
    h.step();
    for i in 1..4 {
        h.hover_at(from + egui::vec2(0.0, 8.0 * i as f32));
        h.step();
    }
    let item = hs_ui::drops::dragged(&h.ctx).map(|d| d.item.clone());
    h.drop_at(from + egui::vec2(0.0, 24.0));
    h.step();
    h.step();
    assert!(hs_ui::drops::dragged(&h.ctx).is_none(), "the drag is over");
    item
}

fn wait(h: &mut Harness<'_, Tab<'_>>, what: &str, mut done: impl FnMut(&mut Tab<'_>) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done(h.state_mut()) {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        h.step();
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_remote_file_dragged_to_the_editor_is_opened_by_the_tool_it_came_from() {
    let dir = tempfile::tempdir().unwrap();
    let boot = boot(dir.path());
    let s = &boot.services;
    let (url, _) = share();
    let mut h = window(s, store(s, &url, None));
    let deadline = Instant::now() + Duration::from_secs(10);
    while h.query_by_label("remote.txt").is_none() {
        assert!(Instant::now() < deadline, "the listing never came");
        h.step();
        std::thread::sleep(Duration::from_millis(20));
    }
    let row = h.get_by_label("remote.txt").rect().center();
    let item = drag(&mut h, row).expect("a file can be dragged");
    let id = "in/remote.txt".to_string();
    assert_eq!(item, DragItem::Remote { id: id.clone() });

    // The Editor takes it, a request and another listing do not.
    let editor = tool_editor::EditorFactory.create(s, None);
    assert!(editor.drop_hint(&item, s).is_some());
    let api = tool_api::ApiFactory.create(s, None);
    assert_eq!(api.drop_hint(&item, s), None);
    assert_eq!(h.state().tool.drop_hint(&item, s), None);

    // The listing is behind the Editor now, and still hands the file over.
    let st = h.state_mut();
    st.tool
        .drag_open(&id, &mut context(st.services, &mut st.actions, false));
    let mut opened = None;
    let deadline = Instant::now() + Duration::from_secs(10);
    while opened.is_none() {
        assert!(Instant::now() < deadline, "the file never came");
        std::thread::sleep(Duration::from_millis(20));
        let mut actions = Vec::new();
        let tool = &mut h.state_mut().tool;
        tool.background(&mut context(s, &mut actions, false));
        opened = actions.into_iter().find_map(|a| match a {
            Action::OpenTool {
                request: Some(OpenRequest::File { uri, .. }),
                ..
            } => Some(uri),
            _ => None,
        });
    }
    let text = std::fs::read_to_string(opened.unwrap()).unwrap();
    assert_eq!(text, "from the share");
}

#[test]
fn a_file_dragged_from_the_project_tree_is_offered_to_a_listing() {
    let dir = tempfile::tempdir().unwrap();
    let boot = boot(dir.path());
    let s = &boot.services;
    let project = dir.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(project.join("notes.txt"), "hello").unwrap();
    let mut editor = tool_editor::EditorFactory.create(s, None);
    let mut actions = Vec::new();
    let uri = project.to_string_lossy().to_string();
    let request = OpenRequest::File { uri, line: None };
    assert!(editor.open(request, &mut context(s, &mut actions, false)));

    let mut h = window(s, editor);
    let deadline = Instant::now() + Duration::from_secs(10);
    while h.query_by_label("notes.txt").is_none() {
        assert!(Instant::now() < deadline, "the tree never came");
        h.step();
        std::thread::sleep(Duration::from_millis(20));
    }
    let row = h.get_by_label("notes.txt").rect().center();
    let item = drag(&mut h, row).expect("a file can be dragged");
    // The tree shows the folder as the disk spells it, which need not be
    // how `%TEMP%` does (`C:\windows` on the runner).
    let on_disk = std::fs::canonicalize(project.join("notes.txt")).unwrap();
    let on_disk = on_disk.to_string_lossy();
    let on_disk = on_disk.strip_prefix(r"\\?\").unwrap_or(&on_disk);
    assert_eq!(item, DragItem::Files(vec![PathBuf::from(on_disk)]));
    let (url, _) = share();
    assert!(store(s, &url, None).drop_hint(&item, s).is_some());
}

fn body_of(tool: &dyn Tool) -> (String, String) {
    let body = &tool.save_state()["draft"]["body"];
    let text = |k: &str| body[k].as_str().unwrap_or_default().to_string();
    (text("kind"), text("text"))
}

#[test]
fn a_dropped_result_is_the_request_body_and_never_replaces_one_unasked() {
    let dir = tempfile::tempdir().unwrap();
    let boot = boot(dir.path());
    let s = &boot.services;
    let mut h = window(s, tool_api::ApiFactory.create(s, None));
    h.step();
    let drop = |h: &mut Harness<'_, Tab<'_>>, body: &str, json: bool| {
        let st = h.state_mut();
        let mut cx = context(st.services, &mut st.actions, false);
        let body = body.to_string();
        let item = DragItem::Text { body, json };
        assert!(give(Some(st.tool.as_mut()), item, &mut cx).is_none());
        for _ in 0..4 {
            h.step();
        }
    };
    drop(&mut h, r#"{"id":1}"#, true);
    let (kind, first) = body_of(h.state().tool.as_ref());
    assert_eq!(kind, "json");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&first).unwrap(),
        serde_json::json!({ "id": 1 })
    );

    // It has a body now: Cancel keeps it, Replace does not.
    let title = s.t("api-body-replace-title");
    drop(&mut h, "plain", false);
    assert_eq!(h.query_all_by_label(&title).count(), 1);
    assert_eq!(body_of(h.state().tool.as_ref()).1, first);
    h.query_all_by_label(&s.t("cancel")).last().unwrap().click();
    for _ in 0..4 {
        h.step();
    }
    assert_eq!(h.query_all_by_label(&title).count(), 0);
    assert_eq!(body_of(h.state().tool.as_ref()).1, first);
    drop(&mut h, "plain", false);
    h.query_all_by_label(&s.t("api-body-replace-ok"))
        .last()
        .unwrap()
        .click();
    wait(&mut h, "the new body", |t| {
        body_of(t.tool.as_ref()) == ("text".to_string(), "plain".to_string())
    });
    // Files are not a body.
    assert_eq!(h.state().tool.drop_hint(&a_file(), s), None);
}
