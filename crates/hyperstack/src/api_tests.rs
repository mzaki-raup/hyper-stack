//! The API client's assistant actions, applied through the real tool on a
//! throwaway data folder: collections and requests land on disk exactly as
//! the sidebar would create them, and nothing is sent.

use std::sync::Arc;

use hs_core::paths::DataDir;
use hs_core::runtime::NoopWaker;
use hs_core::secrets::KdfParams;
use hs_core::tool::ToolContext;
use tool_api::model::{AuthKind, BodyKind};

#[test]
fn assistant_block_builds_a_collection_and_fills_the_open_request() {
    let tmp = std::env::temp_dir().join(format!("hs-api-assist-{}", hs_core::new_id()));
    let paths = DataDir::resolve(Some(&tmp)).unwrap();
    let boot = crate::bootstrap::services(paths, Arc::new(NoopWaker), KdfParams::FAST).unwrap();
    let s = &boot.services;
    let mut actions = Vec::new();
    let mut cx = ToolContext {
        services: s,
        tab_id: 1,
        env_id: None,
        actions: &mut actions,
        is_home: false,
    };
    let mut t = tool_api::ApiTool::new_in(s);
    assert!(t.collections().is_empty());

    let block = r##"{"actions":[
        {"op":"new_collection","name":"Orders"},
        {"op":"new_request","name":"Create order","method":"post","url":"{{host}}/orders","folder":"Write"},
        {"op":"set_header","key":"Content-Type","value":"application/json"},
        {"op":"set_param","key":"dry_run","value":"true","enabled":false},
        {"op":"set_body","kind":"json","text":"{\"sku\":\"A1\"}"},
        {"op":"set_auth","kind":"bearer","token":"{{token}}"},
        {"op":"set_script","phase":"post","code":"pm.test('ok', () => pm.response.to.have.status(201));"},
        {"op":"set_docs","text":"# Create order"},
        {"op":"set_variable","scope":"collection","key":"host","value":"https://api.example.test"},
        {"op":"fly_to_the_moon"},
        {"op":"save"}
    ]}"##;
    let rep = t.apply_assistant_block(block, &mut cx).unwrap_err();
    assert!(
        rep.contains("action 10"),
        "an unknown op is reported: {rep}"
    );

    // Without the bad action the whole block lands.
    let block = block.replace(r#"{"op":"fly_to_the_moon"},"#, "");
    let rep = t.apply_assistant_block(&block, &mut cx).unwrap();
    assert_eq!(rep.errors, Vec::<String>::new());
    assert_eq!(rep.applied, 10);
    assert_eq!(
        rep.focus_tab,
        Some(5),
        "the docs tab shows the last field change"
    );

    let r = t.request();
    assert_eq!(r.method, "POST");
    assert_eq!(r.url, "{{host}}/orders");
    assert_eq!(r.name, "Create order");
    assert_eq!(r.headers.len(), 1);
    assert_eq!(r.headers[0].value, "application/json");
    assert!(!r.params[0].enabled);
    assert_eq!(r.body.kind, BodyKind::Json);
    // A JSON body the assistant sets is laid out as it lands (2026-10-16).
    assert_eq!(
        r.body.text,
        "{
  \"sku\": \"A1\"
}"
    );
    assert_eq!(r.auth.kind, AuthKind::Bearer);
    assert_eq!(r.auth.token, "{{token}}");
    assert!(r.post_script.contains("pm.test"));
    assert_eq!(r.docs, "# Create order");

    let c = &t.collections()[0];
    assert_eq!(c.name, "Orders");
    assert_eq!(c.request_count(), 1);
    assert_eq!(c.variables[0].key, "host");
    let (saved, folders) = c
        .find(&r.id)
        .expect("the request is saved in the collection");
    assert_eq!(saved, r, "save wrote the edited request back");
    assert_eq!(folders.len(), 1);
    assert_eq!(folders[0].name, "Write");
    // On disk, as the sidebar would have written it.
    let on_disk = std::fs::read_to_string(
        tmp.join("workspaces/default/api/collections")
            .join(format!("{}.json", c.id)),
    )
    .unwrap();
    assert!(on_disk.contains("Create order"));
    assert!(
        !on_disk.contains("fly_to_the_moon"),
        "the rejected block never touched disk"
    );

    // Applying the same block again (a double click, a re-run) changes
    // nothing: the collection and the request are reused, not twinned.
    let rep = t.apply_assistant_block(&block, &mut cx).unwrap();
    assert_eq!(rep.applied, 10);
    assert_eq!(t.collections().len(), 1);
    assert_eq!(t.collections()[0].request_count(), 1);

    // A second block edits the same open request by name, case-insensitively.
    let rep = t
        .apply_assistant_block(
            r#"[{"op":"open_request","name":"create ORDER"},{"op":"set_method","method":"put"},{"op":"remove_header","key":"content-type"}]"#,
            &mut cx,
        )
        .unwrap();
    assert_eq!(rep.applied, 3);
    assert_eq!(t.request().method, "PUT");
    assert!(t.request().headers.is_empty());

    // Nothing was sent: no history file appeared.
    assert!(!tmp.join("workspaces/default/api/history.jsonl").exists());
    let _ = std::fs::remove_dir_all(&tmp);
}

/// A request can be dragged anywhere in the sidebar: another folder,
/// another collection's root, a folder of another collection. Only
/// reordering inside one parent used to work, because the move carried a
/// single collection id. Owner's report, 2026-10-18.
#[test]
fn a_request_moves_between_folders_and_between_collections() {
    let tmp = std::env::temp_dir().join(format!("hs-api-move-{}", hs_core::new_id()));
    let paths = DataDir::resolve(Some(&tmp)).unwrap();
    let boot = crate::bootstrap::services(paths, Arc::new(NoopWaker), KdfParams::FAST).unwrap();
    let s = &boot.services;
    let mut actions = Vec::new();
    let mut cx = ToolContext {
        services: s,
        tab_id: 1,
        env_id: None,
        actions: &mut actions,
        is_home: false,
    };
    let mut t = tool_api::ApiTool::new_in(s);
    t.apply_assistant_block(
        r#"[{"op":"new_collection","name":"Alpha"},
            {"op":"new_request","name":"Ping","method":"get","url":"/ping","folder":"Health"},
            {"op":"save"}]"#,
        &mut cx,
    )
    .unwrap();
    t.apply_assistant_block(
        r#"[{"op":"new_collection","name":"Beta"},{"op":"save"}]"#,
        &mut cx,
    )
    .unwrap();

    let alpha = t.collections()[0].id.clone();
    let beta = t.collections()[1].id.clone();
    let folder = match &t.collections()[0].items[0] {
        tool_api::model::Item::Folder(f) => f.id.clone(),
        other => panic!("expected the folder first, got {other:?}"),
    };
    let moved = t.collections()[0].requests()[0].1.id.clone();
    let alpha_requests = t.collections()[0].request_count();

    // Out of a folder, into the same collection's root.
    t.move_item(&alpha, Some(&folder), 0, &alpha, None, usize::MAX, &mut cx);
    assert!(
        t.collections()[0].find(&moved).unwrap().1.is_empty(),
        "no longer inside a folder"
    );
    assert_eq!(t.collections()[0].request_count(), alpha_requests);

    // Into another collection's root: it leaves the first file and lands
    // in the second.
    let at = t.collections()[0]
        .items
        .iter()
        .position(|i| i.id() == moved)
        .unwrap();
    t.move_item(&alpha, None, at, &beta, None, usize::MAX, &mut cx);
    assert_eq!(t.collections()[0].request_count(), alpha_requests - 1);
    assert_eq!(t.collections()[1].request_count(), 1);
    let dir = tmp.join("workspaces/default/api/collections");
    let a_disk = std::fs::read_to_string(dir.join(format!("{alpha}.json"))).unwrap();
    let b_disk = std::fs::read_to_string(dir.join(format!("{beta}.json"))).unwrap();
    assert!(!a_disk.contains("Ping"), "the source file was written back");
    assert!(b_disk.contains("Ping"), "the target file has it now");

    // Back into the first collection's folder.
    t.move_item(&beta, None, 0, &alpha, Some(&folder), usize::MAX, &mut cx);
    assert_eq!(t.collections()[1].request_count(), 0);
    let (_, folders) = t.collections()[0].find(&moved).expect("back in Alpha");
    assert_eq!(folders.len(), 1, "inside the folder it came from");
    assert_eq!(folders[0].id, folder);

    let _ = std::fs::remove_dir_all(&tmp);
}

/// A server on a std thread that answers every request with `body`.
fn serve(body: Vec<u8>, content_type: &'static str) -> String {
    use std::io::{BufRead, BufReader, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/big", listener.local_addr().unwrap());
    let body = Arc::new(body);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let body = body.clone();
            std::thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 {
                        return;
                    }
                    if line.trim_end().is_empty() {
                        break;
                    }
                }
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&body);
            });
        }
    });
    url
}

struct ApiTab<'s> {
    tool: tool_api::ApiTool,
    services: &'s hs_core::Services,
    actions: Vec<hs_core::tool::Action>,
    ready: bool,
    /// The most CPU time the pane spent on one frame since `longest` was
    /// reset: the work the tests guard. A wall-clock measure failed them
    /// on a busy runner, where a frame left waiting read like one that
    /// worked (BUG-0168).
    longest: std::time::Duration,
    /// The longest one frame took by the wall clock since `longest` was
    /// reset; a loose bound that still catches a frame that blocks.
    longest_wall: std::time::Duration,
}

/// A frame's wall-clock time may run this far past its work before it
/// counts as blocked (BUG-0168).
const BLOCKED: std::time::Duration = std::time::Duration::from_secs(2);

/// The CPU time this thread has spent so far, user and kernel, in the
/// system clock's ticks (15.6 ms on Windows: fine against 100 ms). Where it
/// cannot be read the wall clock stands in, which only makes the tests
/// stricter.
fn thread_cpu() -> std::time::Duration {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::FILETIME;
        use windows_sys::Win32::System::Threading::{GetCurrentThread, GetThreadTimes};
        let zero = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
        // SAFETY: GetCurrentThread returns a pseudo-handle that needs no
        // closing, and every pointer is to a FILETIME on this stack.
        let ok = unsafe {
            GetThreadTimes(
                GetCurrentThread(),
                &mut created,
                &mut exited,
                &mut kernel,
                &mut user,
            )
        };
        if ok != 0 {
            let ticks =
                |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
            // FILETIME counts 100 ns ticks.
            return std::time::Duration::from_nanos((ticks(kernel) + ticks(user)) * 100);
        }
    }
    WALL_START.with(|start| start.elapsed())
}

thread_local! {
    static WALL_START: std::time::Instant = std::time::Instant::now();
}

/// About 16 MB of JSON on one line, as a server sends it. Each item
/// carries a long text, so the body laid out has under 200,000 lines and
/// the editor measures every one of them.
fn big_json() -> String {
    let note = "lorem ipsum dolor sit amet ".repeat(60);
    let mut body = String::with_capacity(17 << 20);
    body.push('[');
    let mut n = 0;
    while body.len() < 16 << 20 {
        if n > 0 {
            body.push(',');
        }
        body.push_str(&format!(
            r#"{{"id":{n},"sku":"A-{n}","name":"Item number {n}","tags":["a","b"],"price":{}.5,"note":"{note}"}}"#,
            n % 97
        ));
        n += 1;
    }
    body.push(']');
    body
}

/// An API tab on a new request for `url`, in a headless window, with
/// every frame of the pane timed.
fn open_tab<'s>(s: &'s hs_core::Services, url: &str) -> egui_kittest::Harness<'s, ApiTab<'s>> {
    use hs_core::tool::Tool;
    use std::time::{Duration, Instant};

    let mut tool = tool_api::ApiTool::new_in(s);
    {
        let mut actions = Vec::new();
        let mut cx = ToolContext {
            services: s,
            tab_id: 1,
            env_id: None,
            actions: &mut actions,
            is_home: false,
        };
        let block = format!(
            r#"{{"actions":[{{"op":"new_collection","name":"Big"}},{{"op":"new_request","name":"Big one","method":"get","url":"{url}"}}]}}"#
        );
        let rep = tool.apply_assistant_block(&block, &mut cx).unwrap();
        assert_eq!(rep.errors, Vec::<String>::new());
    }
    let mut h = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1400.0, 900.0))
        .build_ui_state(
            |ui, st: &mut ApiTab| {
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
                let (started, worked) = (Instant::now(), thread_cpu());
                st.tool.ui(ui, &mut cx);
                st.longest = st.longest.max(thread_cpu().saturating_sub(worked));
                st.longest_wall = st.longest_wall.max(started.elapsed());
            },
            ApiTab {
                tool,
                services: s,
                actions: Vec::new(),
                ready: false,
                longest: Duration::ZERO,
                longest_wall: Duration::ZERO,
            },
        );
    // The first frames lay the pane out and fill the font atlas.
    for _ in 0..6 {
        h.step();
    }
    h
}

/// Every text the last frame painted.
fn painted_texts(h: &egui_kittest::Harness<'_, ApiTab<'_>>) -> Vec<String> {
    fn walk(shape: &egui::Shape, out: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(t) => out.push(t.galley.text().to_owned()),
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for clipped in &h.output().shapes {
        walk(&clipped.shape, &mut out);
    }
    out
}

/// Send the tab's request and step until its response is on screen. The
/// longest frame is counted from the send.
fn send_and_wait(h: &mut egui_kittest::Harness<'_, ApiTab<'_>>) {
    use egui_kittest::kittest::Queryable;
    use hs_core::tool::Tool;
    use std::time::{Duration, Instant};

    {
        let st = h.state_mut();
        let mut cx = ToolContext {
            services: st.services,
            tab_id: 1,
            env_id: None,
            actions: &mut st.actions,
            is_home: false,
        };
        assert!(st.tool.run_command("api.send", &mut cx));
        st.longest = Duration::ZERO;
        st.longest_wall = Duration::ZERO;
    }
    let deadline = Instant::now() + Duration::from_secs(60);
    while h.query_all_by_label_contains("200 OK").count() == 0 && Instant::now() < deadline {
        h.step();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        h.query_all_by_label_contains("200 OK").count() > 0,
        "the response never came on screen"
    );
    // The frames after it, with the body on show.
    for _ in 0..5 {
        h.step();
    }
}

/// A port nothing listens on, held for as long as the socket lives: bound
/// but never listening, so a connection is refused and no other test's
/// server is given the port meanwhile (BUG-0159, BUG-0193).
pub(crate) fn held_port() -> (socket2::Socket, u16) {
    let held = socket2::Socket::new(
        socket2::Domain::IPV4,
        socket2::Type::STREAM,
        Some(socket2::Protocol::TCP),
    )
    .unwrap();
    held.bind(&std::net::SocketAddr::from(([127, 0, 0, 1], 0)).into())
        .unwrap();
    let port = held.local_addr().unwrap().as_socket().unwrap().port();
    (held, port)
}

/// BUG-0185: a send that fails says why. The text was dropped on its way
/// to the pane, which then drew the error icon with nothing beside it.
#[test]
fn a_send_that_fails_says_why() {
    use hs_core::tool::Tool;
    use std::time::{Duration, Instant};

    let tmp = std::env::temp_dir().join(format!("hs-api-failed-{}", hs_core::new_id()));
    let paths = DataDir::resolve(Some(&tmp)).unwrap();
    let boot = crate::bootstrap::services(paths, Arc::new(NoopWaker), KdfParams::FAST).unwrap();
    let (_held, port) = held_port();
    let mut h = open_tab(&boot.services, &format!("http://127.0.0.1:{port}/"));
    {
        let st = h.state_mut();
        let mut cx = ToolContext {
            services: st.services,
            tab_id: 1,
            env_id: None,
            actions: &mut st.actions,
            is_home: false,
        };
        assert!(st.tool.run_command("api.send", &mut cx));
    }
    let error = |h: &egui_kittest::Harness<'_, ApiTab<'_>>| {
        painted_texts(h)
            .into_iter()
            .find(|t| t.starts_with(hs_ui::icons::ERROR))
    };
    let deadline = Instant::now() + Duration::from_secs(30);
    while error(&h).is_none() && Instant::now() < deadline {
        h.step();
        std::thread::sleep(Duration::from_millis(10));
    }
    let shown = error(&h).unwrap_or_else(|| {
        panic!(
            "the failed send never came on screen; what is there: {:?}",
            painted_texts(&h)
        )
    });
    assert!(
        shown.contains("error sending request"),
        "the pane says why the send failed, not only that it did: {shown:?}"
    );
    drop(h);
    let _ = std::fs::remove_dir_all(&tmp);
}

/// FEAT-0204: Send on a URL whose variable holds `ws://` opens a
/// WebSocket. In a protected environment it asks first; once connected
/// what the server says is on screen, and none of it reaches the disk.
#[test]
fn a_websocket_request_asks_connects_and_keeps_its_talk_off_the_disk() {
    use hs_core::tool::Tool;
    use std::time::{Duration, Instant};

    let tmp = std::env::temp_dir().join(format!("hs-api-ws-{}", hs_core::new_id()));
    let paths = DataDir::resolve(Some(&tmp)).unwrap();
    let boot = crate::bootstrap::services(paths, Arc::new(NoopWaker), KdfParams::FAST).unwrap();
    let s = &boot.services;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("ws://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        use tokio_tungstenite::tungstenite::{Message, accept};
        let (tcp, _) = listener.accept().unwrap();
        let mut ws = accept(tcp).unwrap();
        ws.send(Message::text("a greeting nobody saved")).unwrap();
        while ws.read().is_ok() {}
    });
    let mut env = hs_core::environments::Environment {
        name: "Production".into(),
        protected: true,
        ..Default::default()
    };
    {
        let mut envs = s.environments.write();
        envs.upsert(env.clone()).unwrap();
        envs.active = Some(env.id.clone());
        envs.set_var(None, "feed", &base).unwrap();
        env = envs.by_id(&env.id).cloned().unwrap();
    }

    let mut h = open_tab(s, "{{feed}}/live");
    let run = |h: &mut egui_kittest::Harness<'_, ApiTab<'_>>, id: &str| {
        let st = h.state_mut();
        let mut cx = ToolContext {
            services: st.services,
            tab_id: 1,
            env_id: None,
            actions: &mut st.actions,
            is_home: false,
        };
        assert!(st.tool.run_command(id, &mut cx));
    };
    let on_screen = |h: &mut egui_kittest::Harness<'_, ApiTab<'_>>, wanted: &str| {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            h.step();
            if painted_texts(h).iter().any(|t| t.contains(wanted)) {
                return true;
            }
            if Instant::now() > deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    };

    run(&mut h, "api.send");
    assert!(
        on_screen(&mut h, &s.t("api-protected-title")),
        "a protected environment is asked about before a socket opens"
    );
    assert_eq!(h.state().tool.request().method, "GET", "nothing opened yet");
    env.protected = false;
    s.environments.write().upsert(env).unwrap();
    run(&mut h, "api.send");
    assert!(
        on_screen(&mut h, "a greeting nobody saved"),
        "the server's message never came on screen: {:?}",
        painted_texts(&h)
    );
    assert_eq!(h.state().tool.request().method, tool_api::model::WS);

    run(&mut h, "file.save");
    let kept: String = crate::settings_tests::files_under(&tmp)
        .iter()
        .filter_map(|p| std::fs::read(p).ok())
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .collect();
    assert!(kept.contains(r#""method": "WS""#), "saved as a WebSocket");
    assert!(!kept.contains("a greeting nobody saved"));
    run(&mut h, "api.ws_disconnect");
    assert!(on_screen(&mut h, &s.t("api-ws-state-closed")));
    drop(h);
    let _ = std::fs::remove_dir_all(&tmp);
}

/// FEAT-0227: a gRPC request reads the server's services, is filled in
/// with the picked method's message, asks in a protected environment, and
/// shows the answer without a word of it reaching the disk.
#[test]
fn a_grpc_request_is_picked_filled_called_and_kept_off_the_disk() {
    use egui_kittest::kittest::Queryable;
    use hs_core::tool::Tool;
    use std::time::{Duration, Instant};
    use tool_api::grpc_testserver::{Reflection, serve};

    let tmp = std::env::temp_dir().join(format!("hs-api-grpc-{}", hs_core::new_id()));
    let paths = DataDir::resolve(Some(&tmp)).unwrap();
    let boot = crate::bootstrap::services(paths, Arc::new(NoopWaker), KdfParams::FAST).unwrap();
    let s = &boot.services;
    let (at, _) = s
        .runtime
        .handle()
        .block_on(serve(([127, 0, 0, 1], 0).into(), Reflection::V1))
        .unwrap();
    let mut env = hs_core::environments::Environment {
        name: "Workbench".into(),
        ..Default::default()
    };
    {
        let mut envs = s.environments.write();
        envs.upsert(env.clone()).unwrap();
        envs.active = Some(env.id.clone());
        envs.set_var(None, "shop", &format!("grpc://{at}")).unwrap();
        env = envs.by_id(&env.id).cloned().unwrap();
    }
    let mut h = open_tab(s, "{{shop}}");
    let run = |h: &mut egui_kittest::Harness<'_, ApiTab<'_>>, id: &str| {
        let st = h.state_mut();
        let mut cx = ToolContext {
            services: st.services,
            tab_id: 1,
            env_id: None,
            actions: &mut st.actions,
            is_home: false,
        };
        assert!(st.tool.run_command(id, &mut cx));
    };
    let until = |h: &mut egui_kittest::Harness<'_, ApiTab<'_>>, wanted: &str| {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            h.step();
            let texts = painted_texts(h);
            if texts.iter().any(|t| t.contains(wanted)) {
                return;
            }
            assert!(Instant::now() < deadline, "no {wanted:?}: {texts:?}");
            std::thread::sleep(Duration::from_millis(10));
        }
    };

    // The variable's grpc:// makes it one, and nothing is picked yet.
    run(&mut h, "api.send");
    until(&mut h, &s.t("api-grpc-pick"));
    assert_eq!(h.state().tool.request().method, tool_api::model::GRPC);
    run(&mut h, "api.grpc_services");
    let method = "GetOrder";
    until(&mut h, method);
    h.get_by_label_contains(method).click();
    until(&mut h, "orderId");
    let g = &h.state().tool.request().grpc;
    assert_eq!(
        (g.service.as_str(), g.method.as_str()),
        ("shop.v1.Orders", "GetOrder")
    );

    env.protected = true;
    s.environments.write().upsert(env.clone()).unwrap();
    run(&mut h, "api.send");
    until(&mut h, &s.t("api-protected-title"));
    env.protected = false;
    s.environments.write().upsert(env).unwrap();
    run(&mut h, "api.send");
    until(&mut h, &s.t("api-grpc-state-done"));
    // The one answer is shown whole beside the table.
    until(&mut h, "4200");

    run(&mut h, "file.save");
    let kept: String = crate::settings_tests::files_under(&tmp)
        .iter()
        .filter_map(|p| std::fs::read(p).ok())
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .collect();
    assert!(
        kept.contains(r#""service": "shop.v1.Orders""#),
        "saved with its method"
    );
    // Words, not the total's digits: a saved time can hold those by chance.
    for word in ["totalCents", "SHIPPED"] {
        assert!(!kept.contains(word), "the answer is not: {word}");
    }
    drop(h);
    let _ = std::fs::remove_dir_all(&tmp);
}

/// FEAT-0205: an answer that is an event stream is shown as its events
/// come, Stop hangs up, and nothing of them reaches the disk.
#[test]
fn an_event_stream_is_shown_as_it_comes_and_stop_hangs_up() {
    use hs_core::tool::Tool;
    use std::io::{Read, Write};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    let tmp = std::env::temp_dir().join(format!("hs-api-sse-{}", hs_core::new_id()));
    let paths = DataDir::resolve(Some(&tmp)).unwrap();
    let boot = crate::bootstrap::services(paths, Arc::new(NoopWaker), KdfParams::FAST).unwrap();
    let s = &boot.services;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/events", listener.local_addr().unwrap());
    let gone = Arc::new(AtomicBool::new(false));
    let hung_up = gone.clone();
    std::thread::spawn(move || {
        let (mut tcp, _) = listener.accept().unwrap();
        let mut head = [0u8; 4096];
        let _ = tcp.read(&mut head).unwrap();
        tcp.write_all(
            b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n\
              event: price\ndata: an event nobody saved\n\n",
        )
        .unwrap();
        // Until the client goes away.
        while tcp.read(&mut head).is_ok_and(|n| n > 0) {}
        hung_up.store(true, Ordering::SeqCst);
    });

    let mut h = open_tab(s, &url);
    let run = |h: &mut egui_kittest::Harness<'_, ApiTab<'_>>, id: &str| {
        let st = h.state_mut();
        let mut cx = ToolContext {
            services: st.services,
            tab_id: 1,
            env_id: None,
            actions: &mut st.actions,
            is_home: false,
        };
        assert!(st.tool.run_command(id, &mut cx));
    };
    let until = |h: &mut egui_kittest::Harness<'_, ApiTab<'_>>,
                 done: &dyn Fn(&[String]) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            h.step();
            let texts = painted_texts(h);
            if done(&texts) {
                return;
            }
            assert!(Instant::now() < deadline, "never came: {texts:?}");
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    let shows = |texts: &[String], wanted: &str| texts.iter().any(|t| t.contains(wanted));

    run(&mut h, "api.send");
    until(&mut h, &|t| {
        shows(t, "an event nobody saved") && shows(t, "price")
    });
    run(&mut h, "api.sse_stop");
    until(&mut h, &|t| {
        gone.load(Ordering::SeqCst) && shows(t, &s.t("api-sse-state-stopped"))
    });
    assert!(
        shows(&painted_texts(&h), "an event nobody saved"),
        "Stop keeps what came"
    );
    run(&mut h, "file.save");
    for file in crate::settings_tests::files_under(&tmp) {
        let text = std::fs::read(&file).unwrap_or_default();
        assert!(
            !String::from_utf8_lossy(&text).contains("an event nobody saved"),
            "{}",
            file.display()
        );
    }
    drop(h);
    let _ = std::fs::remove_dir_all(&tmp);
}

/// FEAT-0206: a GraphQL body goes out as the JSON a server takes, Fetch
/// Schema fills the explorer, and an error in a 200 is said.
#[test]
fn a_graphql_request_shows_its_schema_and_its_errors() {
    use hs_core::tool::Tool;
    use std::io::{Read, Write};
    use std::time::{Duration, Instant};

    let tmp = std::env::temp_dir().join(format!("hs-api-gql-{}", hs_core::new_id()));
    let paths = DataDir::resolve(Some(&tmp)).unwrap();
    let boot = crate::bootstrap::services(paths, Arc::new(NoopWaker), KdfParams::FAST).unwrap();
    let s = &boot.services;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/graphql", listener.local_addr().unwrap());
    let asked: Arc<std::sync::Mutex<Vec<String>>> = Arc::default();
    let log = asked.clone();
    std::thread::spawn(move || {
        for tcp in listener.incoming() {
            let mut tcp = tcp.unwrap();
            // The whole request: its head, then as many bytes as it says.
            let mut got = Vec::new();
            let body = loop {
                let mut part = [0u8; 4096];
                let n = tcp.read(&mut part).unwrap();
                got.extend_from_slice(&part[..n]);
                let text = String::from_utf8_lossy(&got).into_owned();
                let Some((head, body)) = text.split_once("\r\n\r\n") else {
                    continue;
                };
                let length: usize = head
                    .lines()
                    .filter_map(|l| l.split_once(':'))
                    .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                    .and_then(|(_, v)| v.trim().parse().ok())
                    .unwrap_or(0);
                if body.len() >= length {
                    break body.to_string();
                }
            };
            let answer = if body.contains("__schema") {
                r#"{"data":{"__schema":{"queryType":{"name":"Query"},"types":[
                    {"kind":"OBJECT","name":"Query","fields":[]},
                    {"kind":"OBJECT","name":"Shipment","fields":[]}]}}}"#
            } else {
                r#"{"data":null,"errors":[{"message":"no such order","path":["order"]}]}"#
            };
            log.lock().unwrap().push(body);
            let _ = write!(
                tcp,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
                answer.len()
            );
        }
    });

    let mut h = open_tab(s, &url);
    {
        let st = h.state_mut();
        let mut cx = ToolContext {
            services: st.services,
            tab_id: 1,
            env_id: None,
            actions: &mut st.actions,
            is_home: false,
        };
        let block = r#"{"actions":[{"op":"set_body","kind":"graphql","text":"{ order { id } }"}]}"#;
        let rep = st.tool.apply_assistant_block(block, &mut cx).unwrap();
        assert_eq!(rep.errors, Vec::<String>::new());
    }
    let run = |h: &mut egui_kittest::Harness<'_, ApiTab<'_>>, id: &str| {
        let st = h.state_mut();
        let mut cx = ToolContext {
            services: st.services,
            tab_id: 1,
            env_id: None,
            actions: &mut st.actions,
            is_home: false,
        };
        assert!(st.tool.run_command(id, &mut cx));
    };
    let until = |h: &mut egui_kittest::Harness<'_, ApiTab<'_>>, wanted: &str| {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            h.step();
            let texts = painted_texts(h);
            if texts.iter().any(|t| t.contains(wanted)) {
                return;
            }
            assert!(Instant::now() < deadline, "no {wanted:?}: {texts:?}");
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    run(&mut h, "api.fetch_schema");
    until(&mut h, "Shipment");
    run(&mut h, "api.send");
    until(&mut h, "order: no such order");
    let sent: serde_json::Value =
        serde_json::from_str(asked.lock().unwrap().last().unwrap()).unwrap();
    assert_eq!(sent, serde_json::json!({"query": "{ order { id } }"}));
    // In a low window nothing of the body is drawn over the response: a
    // panel in egui sets a clip area of its own, past the pane's.
    h.set_size(egui::vec2(1400.0, 560.0));
    h.run_steps(5);
    let place = |wanted: &str| {
        h.output()
            .shapes
            .iter()
            .find_map(|c| match &c.shape {
                egui::Shape::Text(t) if t.galley.text().contains(wanted) => {
                    Some((t.pos.y, c.clip_rect))
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("{wanted:?} is not drawn"))
    };
    let (_, clip) = place("Variables (JSON)");
    let body_ends = clip.bottom();
    let (response, _) = place("Console");
    assert!(
        body_ends <= response,
        "the body is drawn to {body_ends}, over the response at {response}"
    );
    drop(h);
    let _ = std::fs::remove_dir_all(&tmp);
}

/// BUG-0128: a response of 16 MB is taken in without holding the window.
/// Its bytes were copied, turned into text, laid out as JSON and made
/// into the viewer's buffer on the frame it arrived - 225 ms for 12 MB in
/// the running app. That work belongs to the task that fetched it; no
/// frame of the pane reaches the stall watch's 100 ms.
#[test]
fn a_large_response_is_taken_in_without_holding_the_frame() {
    use std::time::{Duration, Instant};

    let tmp = std::env::temp_dir().join(format!("hs-api-large-{}", hs_core::new_id()));
    let paths = DataDir::resolve(Some(&tmp)).unwrap();
    let boot = crate::bootstrap::services(paths, Arc::new(NoopWaker), KdfParams::FAST).unwrap();
    let s = &boot.services;
    let url = serve(big_json().into_bytes(), "application/json");
    let mut h = open_tab(s, &url);
    send_and_wait(&mut h);
    let (longest, wall) = (h.state().longest, h.state().longest_wall);
    eprintln!(
        "the longest frame while a 16 MB response came in: {longest:?} of work, {wall:?} by the clock"
    );
    assert!(
        longest < Duration::from_millis(100),
        "the pane worked {longest:?} on a frame while a 16 MB response came in"
    );
    assert!(
        wall < BLOCKED,
        "a frame took {wall:?} by the clock while a 16 MB response came in: it blocked"
    );
    // The history entry is written off the frame, and it is written.
    fn history_file(dir: &std::path::Path) -> Option<std::path::PathBuf> {
        for e in std::fs::read_dir(dir).ok()?.flatten() {
            let p = e.path();
            if p.is_dir() {
                if let Some(found) = history_file(&p) {
                    return Some(found);
                }
            } else if p.file_name().is_some_and(|n| n == "history.jsonl") {
                return Some(p);
            }
        }
        None
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut stored = String::new();
    while Instant::now() < deadline {
        stored = history_file(&tmp)
            .and_then(|p| std::fs::read_to_string(p).ok())
            .unwrap_or_default();
        if !stored.is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        stored.contains(&url),
        "the request is in the stored history: {stored:?}"
    );
    let _ = std::fs::remove_dir_all(&tmp);
}

/// BUG-0184: a vault secret sent in a URL is not written to History. The
/// entry's URL was the one sent, its `secret:` references resolved, so an
/// API key passed as a query parameter was in `history.jsonl` in the
/// clear.
#[test]
fn a_vault_secret_sent_in_a_url_is_not_written_to_history() {
    use secrecy::SecretString;
    use std::time::{Duration, Instant};

    const KEY: &str = "k-51c07e9d-not-for-disk";
    let tmp = std::env::temp_dir().join(format!("hs-api-history-{}", hs_core::new_id()));
    let paths = DataDir::resolve(Some(&tmp)).unwrap();
    let boot = crate::bootstrap::services(paths, Arc::new(NoopWaker), KdfParams::FAST).unwrap();
    let s = &boot.services;
    s.secrets
        .initialize(&SecretString::from("master-for-a-test".to_string()))
        .unwrap();
    let secret = s
        .secrets
        .create("api key", &SecretString::from(KEY.to_string()))
        .unwrap();
    let url = format!(
        "{}?key={}",
        serve(b"{}".to_vec(), "application/json"),
        secret.to_string_ref()
    );
    let mut h = open_tab(s, &url);
    send_and_wait(&mut h);

    fn files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                files(&p, out);
            } else {
                out.push(p);
            }
        }
    }
    // The entry is written off the frame: wait for it.
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut stored = String::new();
    while Instant::now() < deadline && stored.is_empty() {
        let mut all = Vec::new();
        files(&tmp, &mut all);
        stored = all
            .iter()
            .find(|p| p.file_name().is_some_and(|n| n == "history.jsonl"))
            .and_then(|p| std::fs::read_to_string(p).ok())
            .unwrap_or_default();
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        stored.contains("/big?key="),
        "the request is in History: {stored:?}"
    );
    // The request is kept as it was written, so the entry sends again.
    assert!(
        stored.contains(&secret.to_string_ref()),
        "the entry keeps the request's reference: {stored:?}"
    );
    let mut all = Vec::new();
    files(&tmp, &mut all);
    let holding: Vec<_> = all
        .into_iter()
        .filter(|p| {
            std::fs::read(p).is_ok_and(|b| b.windows(KEY.len()).any(|w| w == KEY.as_bytes()))
        })
        .collect();
    assert_eq!(
        holding,
        Vec::<std::path::PathBuf>::new(),
        "the secret is in no file of the data folder"
    );
    let _ = std::fs::remove_dir_all(&tmp);
}

/// BUG-0129: each view of a 16 MB response is drawn without holding the
/// window. Raw was one text field over the whole body and the plain
/// Preview one label, and egui lays a text out in one piece: 13 s and
/// 8 s for this body in the running app. Raw is drawn through the
/// editor's view, which draws what is in sight of a line of 16 MB, and
/// the Preview shows the text's first part and says so.
#[test]
fn every_view_of_a_large_response_is_drawn_without_holding_the_frame() {
    use egui_kittest::kittest::Queryable;
    use std::time::Duration;

    let tmp = std::env::temp_dir().join(format!("hs-api-views-{}", hs_core::new_id()));
    let paths = DataDir::resolve(Some(&tmp)).unwrap();
    let boot = crate::bootstrap::services(paths, Arc::new(NoopWaker), KdfParams::FAST).unwrap();
    let s = &boot.services;
    let url = serve(big_json().into_bytes(), "application/json");
    let mut h = open_tab(s, &url);
    send_and_wait(&mut h);
    for key in ["api-body-raw", "api-body-preview", "api-body-pretty"] {
        h.state_mut().longest = Duration::ZERO;
        h.state_mut().longest_wall = Duration::ZERO;
        h.get_by_label(&s.t(key)).click();
        for _ in 0..5 {
            h.step();
        }
        let (longest, wall) = (h.state().longest, h.state().longest_wall);
        eprintln!(
            "the longest frame of a 16 MB response's {key}: {longest:?} of work, {wall:?} by the clock"
        );
        assert!(
            longest < Duration::from_millis(100),
            "the pane worked {longest:?} on a frame drawing {key} of a 16 MB response"
        );
        assert!(
            wall < BLOCKED,
            "a frame took {wall:?} by the clock drawing {key} of a 16 MB response: it blocked"
        );
        let texts = painted_texts(&h);
        let most = texts.iter().map(|t| t.chars().count()).max().unwrap_or(0);
        match key {
            // The body is one line of 16 MB: its start is drawn as it
            // came, and the line is not handed over whole.
            "api-body-raw" => {
                assert!(
                    texts
                        .iter()
                        .any(|t| t.starts_with(r#"[{"id":0,"sku":"A-0""#)),
                    "Raw draws the start of the body"
                );
                assert!(most < 1_000, "Raw handed over {most} characters");
            }
            "api-body-preview" => {
                assert!(
                    h.query_all_by_label_contains("Showing the first 20,000 characters")
                        .count()
                        > 0,
                    "the Preview says it shows the first part of the text"
                );
                assert!(most <= 20_000, "the Preview laid out {most} characters");
            }
            // Laid out again over many lines.
            _ => assert!(
                texts.iter().any(|t| t.contains("id")),
                "Pretty draws the body"
            ),
        }
    }
    let _ = std::fs::remove_dir_all(&tmp);
}

/// FEAT-0225: Save as Example keeps the response on screen with the
/// request, Save writes it, and a token in it reaches no file.
#[test]
fn a_response_is_kept_as_an_example_without_its_token() {
    use egui_kittest::kittest::Queryable;
    use hs_core::tool::Tool;

    const KEY: &str = "t-83ab20c4-not-for-disk";
    let tmp = tempfile::tempdir().unwrap();
    let paths = DataDir::resolve(Some(tmp.path())).unwrap();
    let boot = crate::bootstrap::services(paths, Arc::new(NoopWaker), KdfParams::FAST).unwrap();
    let s = &boot.services;
    let body = format!(r#"{{"id": 7, "access_token": "{KEY}"}}"#);
    let url = serve(body.into_bytes(), "application/json");
    let mut h = open_tab(s, &url);
    send_and_wait(&mut h);

    h.get_by_label_contains(&s.t("api-save-example")).click();
    for _ in 0..4 {
        h.step();
    }
    assert_eq!(h.state().tool.request().examples.len(), 1);
    // The Examples tab came to the front with the new one open.
    assert!(h.query_by_label_contains("Examples (1)").is_some());
    // Its name over its headers and body, beside the response's own line.
    assert_eq!(h.query_all_by_label("200 OK").count(), 2);
    let st = h.state_mut();
    let mut cx = ToolContext {
        services: st.services,
        tab_id: 1,
        env_id: None,
        actions: &mut st.actions,
        is_home: false,
    };
    assert!(st.tool.run_command("file.save", &mut cx));

    let mut all = vec![tmp.path().to_path_buf()];
    let mut kept = false;
    while let Some(p) = all.pop() {
        if p.is_dir() {
            all.extend(std::fs::read_dir(&p).unwrap().flatten().map(|e| e.path()));
        } else if let Ok(bytes) = std::fs::read(&p) {
            let text = String::from_utf8_lossy(&bytes);
            assert!(!text.contains(KEY), "the token is in {}", p.display());
            kept |= text.contains("\"examples\"") && text.contains("access_token");
        }
    }
    assert!(kept, "the example is in the collection's file");
}

/// The Compare tab: a response beside the one before it, and beside a
/// saved example, whose masked secret is no difference (FEAT-0238).
#[test]
fn a_response_is_compared_with_the_last_and_with_an_example() {
    use egui_kittest::kittest::Queryable;
    use hs_core::tool::Tool;
    use std::io::{BufRead, BufReader, Write};

    let tmp = tempfile::tempdir().unwrap();
    let paths = DataDir::resolve(Some(tmp.path())).unwrap();
    let boot = crate::bootstrap::services(paths, Arc::new(NoopWaker), KdfParams::FAST).unwrap();
    let s = &boot.services;
    const KNOWN: &str = "made-up-vault-value";
    s.audit.redactor().add(KNOWN);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/n", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for (n, stream) in listener.incoming().enumerate() {
            let Ok(mut stream) = stream else { break };
            let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
            while lines.next().is_some_and(|l| l.is_ok_and(|l| !l.is_empty())) {}
            let body = format!(r#"{{"note":"{KNOWN} {n}","password":"typed-{n}","same":1}}"#);
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nX-Run: run-{n}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all((head + &body).as_bytes());
        }
    });
    let mut h = open_tab(s, &url);
    let run = |h: &mut egui_kittest::Harness<'_, ApiTab<'_>>, id: &str| {
        let st = h.state_mut();
        let mut cx = ToolContext {
            services: st.services,
            tab_id: 1,
            env_id: None,
            actions: &mut st.actions,
            is_home: false,
        };
        assert!(st.tool.run_command(id, &mut cx));
    };
    let until = |h: &mut egui_kittest::Harness<'_, ApiTab<'_>>, wanted: &str| {
        for _ in 0..1500 {
            h.step();
            if painted_texts(h).iter().any(|t| t.contains(wanted)) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("{wanted} never came: {:?}", painted_texts(h));
    };
    send_and_wait(&mut h);
    run(&mut h, "api.compare_response");
    until(&mut h, &s.t("api-compare-none"));
    run(&mut h, "api.save_example");
    run(&mut h, "api.send");
    until(&mut h, &s.i18n.t_args("diff-count", &[("n", "3")]));
    h.run_steps(3);
    let texts = painted_texts(&h);
    let has = |t: &str| texts.iter().any(|x| x == t);
    // The status and the field that stayed are not listed.
    assert!(has("x-run") && has("run-0") && has("run-1"), "{texts:?}");
    assert!(has("password") && has("\"typed-1\""), "{texts:?}");
    assert!(
        has("\"*** 0\"") && has("\"*** 1\"") && !has("same"),
        "{texts:?}"
    );
    assert!(
        !texts
            .iter()
            .any(|t| t.contains(KNOWN) && t.contains("*** "))
    );

    // The dropdown, not the column header of the same name.
    let before = s.t("api-compare-before");
    h.get_all_by_role(egui::accesskit::Role::ComboBox)
        .find(|n| n.value().is_some_and(|v| v.contains(&before)))
        .unwrap()
        .click();
    h.run_steps(3);
    h.get_all_by_label("200 OK").last().unwrap().click();
    until(&mut h, &s.i18n.t_args("diff-count", &[("n", "2")]));
    h.run_steps(3);
    let texts = painted_texts(&h);
    assert!(!texts.iter().any(|t| t == "password"), "{texts:?}");
}
