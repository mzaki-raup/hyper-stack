//! Every activity opened on an empty data folder and timed (FEAT-0160).
//!
//! The UI thread never blocks, and this is where that is measured without
//! a screen: each activity is created the way the shell creates its first
//! tab, then its pane, sidebar and toolbar are drawn for a few frames, and
//! the time each took is printed (`cargo test -p hyperstack every_activity
//! -- --nocapture`). The limit is far above a frame on purpose - this is a
//! debug build on a runner that is also compiling - so it fails only for
//! work that has no business on the UI thread at all: a process waited
//! for, a connection attempted, a folder walked.

use std::sync::Arc;
use std::time::{Duration, Instant};

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use hs_core::Services;
use hs_core::paths::DataDir;
use hs_core::runtime::NoopWaker;
use hs_core::secrets::KdfParams;
use hs_core::tool::{Action, Tool, ToolContext, ToolFactory};

/// What no call into a tool may take, even here.
const LIMIT: Duration = Duration::from_secs(2);
/// Frames drawn after the first: a tool's first frame starts its loads,
/// the next ones drain them.
const FRAMES: usize = 6;

struct Pane<'s> {
    tool: Box<dyn Tool>,
    /// Whether this is the activity's home tab, as the shell tells it.
    home: bool,
    services: &'s Services,
    fonts_ready: bool,
    /// How long each drawn frame's calls into the tool took: the sidebar,
    /// the toolbar, the pane.
    frames: Vec<[Duration; 3]>,
}

fn boot(dir: &std::path::Path) -> crate::bootstrap::Boot {
    let paths = DataDir::resolve(Some(&dir.join("data"))).unwrap();
    crate::bootstrap::services(paths, Arc::new(NoopWaker), KdfParams::FAST).unwrap()
}

/// A window that draws `tool` as the shell does - its sidebar, its toolbar
/// and its pane - and times each of the three calls on every frame. The
/// first step only installs the fonts.
fn harness<'s>(tool: Box<dyn Tool>, home: bool, services: &'s Services) -> Harness<'s, Pane<'s>> {
    Harness::builder()
        .with_size(egui::vec2(1720.0, 860.0))
        .build_ui_state(
            |ui, st: &mut Pane| {
                if !st.fonts_ready {
                    hs_ui::icons::install_fonts(ui.ctx());
                    st.fonts_ready = true;
                    return;
                }
                let mut actions: Vec<Action> = Vec::new();
                let mut cx = ToolContext {
                    services: st.services,
                    tab_id: 1,
                    env_id: None,
                    actions: &mut actions,
                    is_home: st.home,
                };
                let mut took = [Duration::ZERO; 3];
                let started = Instant::now();
                egui::Panel::left("sidebar").show(ui, |ui| {
                    st.tool.sidebar(ui, &mut cx);
                });
                took[0] = started.elapsed();
                let started = Instant::now();
                egui::Panel::top("toolbar").show(ui, |ui| {
                    st.tool.toolbar(ui, &mut cx);
                });
                took[1] = started.elapsed();
                let started = Instant::now();
                st.tool.ui(ui, &mut cx);
                took[2] = started.elapsed();
                st.frames.push(took);
            },
            Pane {
                tool,
                home,
                services,
                fonts_ready: false,
                frames: Vec::new(),
            },
        )
}

/// Each activity as the shell opens it from the rail (its home tab where
/// it has one), and again as a tab that is not the home tab - a shell, an
/// empty query, a blank page.
#[test]
fn every_activity_opens_without_holding_the_window() {
    let dir = tempfile::tempdir().unwrap();
    let boot = boot(dir.path());
    let services = &boot.services;
    for as_home in [true, false] {
        eprintln!(
            "{}",
            if as_home {
                "from the rail:"
            } else {
                "as a tab:"
            }
        );
        let factories = crate::tools::factories(
            Default::default(),
            Default::default(),
            crate::browser_host::new_hub(),
            tool_graphics::GraphicsHub::shared(services),
        );
        eprintln!(
            "{:<12} {:>9} {:>10} {:>10} {:>10} {:>10}",
            "activity", "create", "sidebar", "toolbar", "pane", "later"
        );
        for factory in &factories {
            let id = factory.descriptor().id;
            let started = Instant::now();
            let mut tool = factory.create(services, None);
            let home = as_home && tool.wants_home_tab();
            tool.set_home_tab(home, services);
            let create = started.elapsed();
            let mut h = harness(tool, home, services);
            for _ in 0..=FRAMES {
                h.step();
            }
            let frames = &h.state().frames;
            let first = frames.first().copied().unwrap_or_default();
            let later = frames
                .iter()
                .skip(1)
                .flatten()
                .copied()
                .max()
                .unwrap_or_default();
            let [sidebar, toolbar, pane] = first;
            eprintln!(
                "{id:<12} {:>6} ms {:>7} ms {:>7} ms {:>7} ms {:>7} ms",
                create.as_millis(),
                sidebar.as_millis(),
                toolbar.as_millis(),
                pane.as_millis(),
                later.as_millis()
            );
            assert!(create < LIMIT, "{id}: creating it took {create:?}");
            for (call, took) in ["sidebar", "toolbar", "pane"].iter().zip(first) {
                assert!(took < LIMIT, "{id}: its first {call} took {took:?}");
            }
            assert!(later < LIMIT, "{id}: a later frame's call took {later:?}");
        }
    }
}

/// BUG-0100: `the UI thread was held 223 ms by logs open` was seen once,
/// for a saved command source opened from the sidebar. `Tool::open` is
/// timed here for the sources that need no server - a command, a file,
/// and a tab opened again while it follows, which also ends the first
/// command - and each is printed (`-- --nocapture`). On 2026-12-05 every
/// one took under a millisecond: the parse of the saved source, the
/// tab's set-up, the start of the follower and the search registry
/// together. The process and the file are opened on the blocking pool,
/// so the hold that was seen is not in this call's own work; the limit
/// is the harness's, far above a frame, and fails only for a process
/// waited for or a file read inside the call.
#[test]
fn opening_a_saved_logs_source_does_not_hold_the_window() {
    let dir = tempfile::tempdir().unwrap();
    let boot = boot(dir.path());
    let services = &boot.services;
    let file = dir.path().join("app.log");
    let lines: String = (0..20_000)
        .map(|n| {
            format!(
                "2026-12-05 10:00:00 INFO line {n}
"
            )
        })
        .collect();
    std::fs::write(&file, lines).unwrap();
    // A command that goes on for a while, so the tab opened again has a
    // running child to end.
    let command = if cfg!(windows) {
        "ping -n 30 127.0.0.1"
    } else {
        "sleep 30"
    };
    let saved = |spec: serde_json::Value| hs_core::tool::OpenRequest::Text {
        mime: tool_logs::SPEC_MIME.into(),
        body: serde_json::json!({ "name": "saved", "spec": spec }).to_string(),
    };
    let mut tool = tool_logs::LogsFactory.create(services, None);
    tool.set_home_tab(false, services);
    for (what, spec) in [
        (
            "a command",
            serde_json::json!({ "kind": "command", "command": command }),
        ),
        (
            "the same tab again, while it follows",
            serde_json::json!({ "kind": "command", "command": command }),
        ),
        (
            "a file",
            serde_json::json!({ "kind": "local_file", "path": file.to_string_lossy() }),
        ),
    ] {
        let mut actions: Vec<Action> = Vec::new();
        let mut cx = ToolContext {
            services,
            tab_id: 1,
            env_id: None,
            actions: &mut actions,
            is_home: false,
        };
        let started = Instant::now();
        let opened = tool.open(saved(spec), &mut cx);
        let took = started.elapsed();
        eprintln!("logs open, {what}: {} µs", took.as_micros());
        assert!(opened, "{what}: the saved source was not taken");
        assert!(took < LIMIT, "{what}: opening it took {took:?}");
        // Long enough for the follower to have its child or its file.
        std::thread::sleep(Duration::from_millis(400));
    }
}

/// BUG-0083: a shell tab's first frame started the shell - a
/// pseudo-terminal and a process - before it drew anything, and the window
/// stood still for 0.5 to 1.2 s (measured here before the fix). The shell
/// is started on the blocking pool now, so the first frame only asks for
/// it and draws a waiting line. No clock in the assertion: with the shell
/// started inside the frame there is a session by the time anything is
/// drawn, and no waiting line is ever on screen.
#[test]
fn a_shell_tab_draws_before_its_shell_has_started() {
    let dir = tempfile::tempdir().unwrap();
    let boot = boot(dir.path());
    let services = &boot.services;
    let tool = tool_terminal::TerminalFactory.create(services, None);
    let mut h = harness(tool, false, services);
    // The fonts, then the tab's first frame.
    h.step();
    h.step();
    let [_, _, pane] = h.state().frames[0];
    eprintln!(
        "the first frame of a shell tab took {} ms",
        pane.as_millis()
    );
    // One of the pane's two waiting lines: "Starting <shell>…" (up to
    // the shell's name), or, in a process where the shells have not been
    // found yet, "Looking for the shells on this machine…" (BUG-0092).
    let starting = services
        .i18n
        .t_args("terminal-starting", &[("shell", "\u{1}")]);
    let starting = starting.split('\u{1}').next().unwrap_or_default();
    assert!(!starting.is_empty());
    let finding = services.t("terminal-finding-shells");
    assert!(
        h.query_all_by_label_contains(starting).next().is_some()
            || h.query_all_by_label_contains(&finding).next().is_some(),
        "the pane says it is waiting for the shell on its first frame"
    );
}

/// BUG-0096: the Editor's terminal panel did what a shell tab did before
/// BUG-0083 - it waited for the shells to be found, then opened the
/// pseudo-terminal and the process, all in the frame of the click. It
/// asks for the shell now and starts it off the UI thread, so the frame
/// after Ctrl+` draws a waiting line; started in the frame, the shell is
/// there before anything is drawn and no waiting line is ever on screen.
#[test]
fn the_editors_terminal_panel_draws_before_its_shell_has_started() {
    let dir = tempfile::tempdir().unwrap();
    let boot = boot(dir.path());
    let services = &boot.services;
    let mut tool = tool_editor::EditorFactory.create(services, None);
    let mut actions: Vec<Action> = Vec::new();
    let mut cx = ToolContext {
        services,
        tab_id: 1,
        env_id: None,
        actions: &mut actions,
        is_home: false,
    };
    assert!(tool.run_command("editor.terminal", &mut cx));
    let mut h = harness(tool, false, services);
    // The fonts, then the panel's first frame.
    h.step();
    h.step();
    let starting = services
        .i18n
        .t_args("terminal-starting", &[("shell", "\u{1}")]);
    let starting = starting.split('\u{1}').next().unwrap_or_default();
    assert!(!starting.is_empty());
    let finding = services.t("terminal-finding-shells");
    assert!(
        h.query_all_by_label_contains(starting).next().is_some()
            || h.query_all_by_label_contains(&finding).next().is_some(),
        "the panel says it is waiting for the shell on its first frame"
    );
}

/// BUG-0085: a large file opened in the Editor is not read in the call
/// that opens it. The call comes back with a document that has no text
/// yet - the read is on the blocking pool, and only a frame applies what
/// it read - and frames later the text is there. Whether a frame said
/// Loading in between depends on how fast the disk is, so that is
/// printed, not asserted.
#[test]
fn a_large_file_opened_in_the_editor_is_read_off_the_ui_thread() {
    use hs_core::tool::OpenRequest;

    let dir = tempfile::tempdir().unwrap();
    let boot = boot(dir.path());
    let services = &boot.services;
    let file = dir.path().join("big.log");
    let mut text = String::new();
    let mut n = 0;
    while text.len() < 2 * 1024 * 1024 {
        text.push_str(&format!(
            "line {n} of a large file
"
        ));
        n += 1;
    }
    std::fs::write(&file, &text).unwrap();

    let mut tool = tool_editor::EditorFactory.create(services, None);
    let mut actions: Vec<Action> = Vec::new();
    let mut cx = ToolContext {
        services,
        tab_id: 1,
        env_id: None,
        actions: &mut actions,
        is_home: false,
    };
    assert!(tool.open(
        OpenRequest::File {
            uri: file.to_string_lossy().to_string(),
            line: Some(5),
        },
        &mut cx,
    ));
    let has_text = |tool: &dyn Tool| {
        tool.speakable()
            .iter()
            .any(|s| s.text.starts_with("line 0 of a large file"))
    };
    assert!(
        !has_text(tool.as_ref()),
        "the call that opens the file did not read it"
    );

    let mut h = harness(tool, false, services);
    // The fonts, then frames until the read has been applied.
    h.step();
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut said_loading = false;
    while !has_text(h.state().tool.as_ref()) {
        assert!(Instant::now() < deadline, "the file never arrived");
        h.step();
        said_loading |= h.query_all_by_label_contains("big.log").next().is_some();
        std::thread::sleep(Duration::from_millis(5));
    }
    // Not asserted: on a fast disk the read can finish before the first
    // frame is drawn, and then there is no frame that says Loading.
    eprintln!("the pane named the file while it was read: {said_loading}");
}

/// BUG-0095: a web view has to be made on the UI thread and holds it, so
/// the host announces the page a frame ahead and the pane says Loading
/// where the page will be. Here the announcement is made by hand - there
/// is no host in a test - and the pane's next frame is read.
#[test]
fn the_browser_pane_says_loading_for_a_page_about_to_be_made() {
    let dir = tempfile::tempdir().unwrap();
    let boot = boot(dir.path());
    let services = &boot.services;
    let hub = crate::browser_host::new_hub();
    let factories = crate::tools::factories(
        Default::default(),
        Default::default(),
        hub.clone(),
        tool_graphics::GraphicsHub::shared(services),
    );
    let factory = factories
        .iter()
        .find(|f| f.descriptor().id == "browser")
        .expect("the Browser is an activity");
    let tool = factory.create(services, None);
    let mut h = harness(tool, false, services);
    // The fonts, then a frame in which the pane says which page it shows.
    h.step();
    h.step();
    let loading = services.t("browser-loading");
    assert!(
        h.query_all_by_label_contains(&loading).next().is_none(),
        "nothing is being made yet"
    );
    let page = {
        let hub = hub.lock();
        hub.tabs
            .values()
            .find_map(|tab| tab.active_page)
            .expect("the pane named its page")
    };
    hub.lock().making.insert(page, 1);
    h.step();
    assert!(
        h.query_all_by_label_contains(&loading).next().is_some(),
        "the pane says Loading where the page will be"
    );
}

/// BUG-0079: opening a Hop project. Measured on a real project folder, so
/// it runs only when `HS_HOP_PROJECT` names one (the bench's Hop samples),
/// as the live tests do; `HS_HOP_FILE` picks a file of it, relative to the
/// folder, so the canvas is in the measurement too. Every frame from the
/// tab's creation until well after the project is read is timed, and the
/// slowest are printed.
#[test]
fn an_etl_project_opens_without_holding_the_window() {
    let Ok(folder) = std::env::var("HS_HOP_PROJECT") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let boot = boot(dir.path());
    let services = &boot.services;
    let entry = hs_core::projects::ProjectEntry::for_root(&folder);
    let id = entry.id.clone();
    tool_etl::project::list(services)
        .write()
        .upsert(entry)
        .expect("the project is listed");
    let picked = std::env::var("HS_HOP_FILE")
        .ok()
        .map(|file| serde_json::json!({ "file": file }));
    let state = serde_json::json!({ "project_id": id, "browse": true, "picked": picked });
    let started = Instant::now();
    let tool = tool_etl::EtlFactory.create(services, Some(state));
    let create = started.elapsed();
    let mut h = harness(tool, false, services);
    // Frames until the project is read (its tree names its sections),
    // then a second more: the tree's first frames and the canvas are the
    // ones in question.
    let section = services.t("etl-section-pipelines");
    let deadline = Instant::now() + Duration::from_secs(180);
    let mut read_at = None;
    while Instant::now() < deadline {
        h.step();
        std::thread::sleep(Duration::from_millis(20));
        let frame = h.state().frames.len();
        match read_at {
            None if h.query_all_by_label_contains(&section).next().is_some() => {
                read_at = Some(frame);
            }
            Some(at) if frame > at + 50 => break,
            _ => {}
        }
    }
    let read_at = read_at.expect("the project was read");
    eprintln!("the project was read by frame {read_at}");
    let mut worst: Vec<(usize, [Duration; 3])> =
        h.state().frames.iter().copied().enumerate().collect();
    worst.sort_by_key(|(_, took)| std::cmp::Reverse(took.iter().sum::<Duration>()));
    eprintln!(
        "create {} ms; the slowest frames (frame: sidebar toolbar pane):",
        create.as_millis()
    );
    for (frame, [sidebar, toolbar, pane]) in worst.iter().take(8) {
        eprintln!(
            "{frame:>4}: {:>5} ms {:>5} ms {:>5} ms",
            sidebar.as_millis(),
            toolbar.as_millis(),
            pane.as_millis()
        );
    }
    let (frame, took) = worst[0];
    let held: Duration = took.iter().sum();
    assert!(create < LIMIT, "creating the tab took {create:?}");
    assert!(held < LIMIT, "frame {frame} held the window {held:?}");
}
