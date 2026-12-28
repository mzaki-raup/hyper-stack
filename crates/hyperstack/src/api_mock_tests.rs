//! The Mock tab as it is used (FEAT-0226): started and stopped with its
//! buttons, asked over a real socket, and ended with its tab.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use hs_core::Services;
use hs_core::paths::DataDir;
use hs_core::runtime::NoopWaker;
use hs_core::secrets::KdfParams;
use hs_core::tool::{Action, OpenRequest, Tool, ToolContext, ToolFactory};
use serde_json::{Value, json};
use tool_api::model::{Collection, Example, Item, Request};

struct Tab<'s> {
    tool: Box<dyn Tool>,
    services: &'s Services,
    actions: Vec<Action>,
    ready: bool,
    /// Draw the tool's sidebar instead of its pane.
    sidebar: bool,
}

/// A Mock tab restored on `source` with `port`.
fn open<'s>(s: &'s Services, source: Value, port: u16) -> Harness<'s, Tab<'s>> {
    let state = json!({ "mode": { "mock": source }, "mock_port": port });
    let mut h = Harness::builder()
        .with_size(egui::vec2(1400.0, 900.0))
        .build_ui_state(
            |ui, st: &mut Tab| {
                if !st.ready {
                    hs_ui::icons::install_fonts(ui.ctx());
                    hs_ui::icons::install_image_loaders(ui.ctx());
                    st.ready = true;
                    return;
                }
                let mut cx = ToolContext {
                    services: st.services,
                    tab_id: 1,
                    env_id: None,
                    actions: &mut st.actions,
                    is_home: false,
                };
                if st.sidebar {
                    st.tool.sidebar(ui, &mut cx);
                } else {
                    st.tool.ui(ui, &mut cx);
                }
            },
            Tab {
                tool: tool_api::ApiFactory.create(s, Some(state)),
                services: s,
                actions: Vec::new(),
                ready: false,
                sidebar: false,
            },
        );
    for _ in 0..6 {
        h.step();
    }
    h
}

/// Step until `done`, for at most ten seconds.
fn until(h: &mut Harness<'_, Tab<'_>>, what: &str, done: impl Fn(&Harness<'_, Tab<'_>>) -> bool) {
    let start = Instant::now();
    while !done(h) {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "waited for {what}"
        );
        std::thread::sleep(Duration::from_millis(10));
        h.step();
    }
}

fn press(h: &mut Harness<'_, Tab<'_>>, label: &str) {
    h.get_by_label(label).click();
    for _ in 0..4 {
        h.step();
    }
}

fn get(port: u16, target: &str) -> String {
    let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let ask = format!("GET {target} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n");
    c.write_all(ask.as_bytes()).unwrap();
    let mut out = String::new();
    c.read_to_string(&mut out).unwrap();
    out
}

fn free_port() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    l.local_addr().unwrap().port()
}

fn is_free(port: u16) -> bool {
    TcpListener::bind(("127.0.0.1", port)).is_ok()
}

#[test]
fn a_collection_is_served_logged_and_stopped_from_its_tab() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = DataDir::resolve(Some(tmp.path())).unwrap();
    let boot = crate::bootstrap::services(paths, Arc::new(NoopWaker), KdfParams::FAST).unwrap();
    let s = &boot.services;
    let c = Collection {
        name: "Shop".into(),
        items: vec![Item::Request(Request {
            name: "One Order".into(),
            method: "GET".into(),
            url: "{{base}}/orders/{{id}}".into(),
            examples: vec![Example {
                name: "Paid".into(),
                body: r#"{"id": {{request.path.id}}}"#.into(),
                ..Default::default()
            }],
            ..Default::default()
        })],
        ..Default::default()
    };
    let dir = s.workspace.read().root().join("api").join("collections");
    c.save(&dir).unwrap();

    let port = free_port();
    let mut h = open(s, json!({ "collection": c.id }), port);
    assert_eq!(h.state().tool.title(), "Mock - Shop");
    assert!(h.query_by_label_contains("/orders/{id}").is_some());
    assert!(
        h.query_by_label_contains(&s.t("api-mock-stopped"))
            .is_some()
    );

    // Other computers are let in only after the question is answered.
    press(&mut h, &s.t("api-mock-everyone"));
    press(&mut h, &s.t("api-mock-start"));
    assert!(h.query_by_label(&s.t("api-mock-everyone-title")).is_some());
    assert_eq!(s.jobs.running_count(), 0);
    press(&mut h, &s.t("cancel"));
    assert_eq!(s.jobs.running_count(), 0);
    press(&mut h, &s.t("api-mock-everyone"));

    press(&mut h, &s.t("api-mock-start"));
    let running = format!("Running at http://127.0.0.1:{port}");
    until(&mut h, "the server", |h| {
        h.query_by_label(&running).is_some()
    });
    assert_eq!(s.jobs.front(), None, "a server is not loading");
    let title = s.jobs.snapshot()[0].title.clone();
    assert!(title.contains(&format!("127.0.0.1:{port}")), "{title}");

    let answer = get(port, "/orders/7?token=t-1");
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    assert!(answer.ends_with(r#"{"id": 7}"#), "{answer}");
    assert!(get(port, "/nothing").starts_with("HTTP/1.1 404"));
    until(&mut h, "the log", |h| {
        h.query_by_label_contains("Requests (2)").is_some()
    });
    h.get_by_label_contains("Requests (2)").click();
    h.step();
    h.step();
    assert!(h.query_by_label_contains("/orders/7?token=***").is_some());
    assert!(h.query_by_label_contains("One Order · Paid").is_some());

    press(&mut h, &s.t("api-mock-stop"));
    until(&mut h, "the end", |h| {
        h.query_by_label(&s.t("api-mock-stopped")).is_some()
    });
    assert!(is_free(port));
    // What came in is still there to read.
    assert!(h.query_by_label_contains("One Order · Paid").is_some());

    // Closing the tab ends a server it left running.
    press(&mut h, &s.t("api-mock-start"));
    until(&mut h, "the server again", |h| {
        h.query_by_label(&running).is_some()
    });
    assert!(!is_free(port));
    drop(h);
    let start = Instant::now();
    while !is_free(port) {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "the port is held"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn an_openapi_file_is_served_without_being_imported_and_a_taken_port_is_named() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = DataDir::resolve(Some(&tmp.path().join("data"))).unwrap();
    let boot = crate::bootstrap::services(paths, Arc::new(NoopWaker), KdfParams::FAST).unwrap();
    let s = &boot.services;
    let file = tmp.path().join("pets.yaml");
    let text = r#"
openapi: 3.0.3
info: { title: Pets }
paths:
  /pets:
    get:
      responses:
        '200': { description: All, content: { application/json: { schema: { type: array, items: { type: string } } } } }
"#;
    std::fs::write(&file, text).unwrap();
    // Held until the first Start has failed.
    let held = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = held.local_addr().unwrap().port();
    let mut h = open(s, json!({ "file": file }), port);
    assert_eq!(h.state().tool.title(), "Mock - pets.yaml");
    until(&mut h, "the file", |h| {
        h.query_all_by_label_contains("/pets").count() > 0
    });
    let start = s.t("api-mock-start");
    press(&mut h, &start);
    let why = format!("could not start on 127.0.0.1:{port}");
    until(&mut h, "the refusal", |h| {
        h.query_by_label_contains(&why).is_some()
    });
    drop(held);
    press(&mut h, &start);
    let running = format!("Running at http://127.0.0.1:{port}");
    until(&mut h, "the server", |h| {
        h.query_by_label(&running).is_some()
    });
    assert!(get(port, "/pets").contains(r#""string""#));
    let dir = s.workspace.read().root().join("api").join("collections");
    assert!(Collection::load_all(&dir).is_empty());
}

#[test]
fn a_collections_menu_opens_its_mock_server() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = DataDir::resolve(Some(tmp.path())).unwrap();
    let boot = crate::bootstrap::services(paths, Arc::new(NoopWaker), KdfParams::FAST).unwrap();
    let s = &boot.services;
    let c = Collection {
        name: "Shop".into(),
        ..Default::default()
    };
    let dir = s.workspace.read().root().join("api").join("collections");
    c.save(&dir).unwrap();
    let mut h = open(s, json!("none"), 1);
    h.state_mut().sidebar = true;
    for _ in 0..4 {
        h.step();
    }
    h.get_by_label("Shop").click_secondary();
    for _ in 0..4 {
        h.step();
    }
    h.get_by_label_contains(&s.t("api-mock-menu")).click();
    for _ in 0..4 {
        h.step();
    }
    let opened = h.state().actions.iter().find_map(|a| match a {
        Action::OpenTool {
            request: Some(OpenRequest::File { uri, .. }),
            ..
        } => Some(uri.clone()),
        _ => None,
    });
    assert_eq!(opened, Some(format!("api://mock/{}", c.id)));
}
