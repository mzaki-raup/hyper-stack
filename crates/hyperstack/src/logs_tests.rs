//! The Logs activity's Add Source dialog and sidebar driven through
//! egui_kittest.

use std::sync::Arc;

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use hs_core::Services;
use hs_core::paths::DataDir;
use hs_core::runtime::NoopWaker;
use hs_core::secrets::KdfParams;
use hs_core::tool::{Action, OpenRequest, Tool, ToolContext, ToolFactory};

fn boot(dir: &std::path::Path) -> crate::bootstrap::Boot {
    let paths = DataDir::resolve(Some(&dir.join("data"))).unwrap();
    crate::bootstrap::services(paths, Arc::new(NoopWaker), KdfParams::FAST).unwrap()
}

struct Home<'s> {
    tool: Box<dyn Tool>,
    services: &'s Services,
    fonts_ready: bool,
    command: Option<&'static str>,
    /// Draw the sidebar too, where the saved sources and their menus are.
    sidebar: bool,
    /// The dashboard; off for a tab of its own.
    is_home: bool,
    /// What the tool asked the shell for, every frame's.
    actions: Vec<Action>,
}

/// The Logs dashboard in a 1400 x 1000 window, as the shell draws it.
fn harness(services: &Services, sidebar: bool) -> Harness<'_, Home<'_>> {
    let tool = tool_logs::LogsFactory.create(services, None);
    Harness::builder()
        .with_size(egui::vec2(1400.0, 1000.0))
        .build_ui_state(
            |ui, st: &mut Home| {
                if !st.fonts_ready {
                    hs_ui::icons::install_fonts(ui.ctx());
                    st.fonts_ready = true;
                    return;
                }
                let mut cx = ToolContext {
                    services: st.services,
                    tab_id: 1,
                    env_id: None,
                    actions: &mut st.actions,
                    is_home: st.is_home,
                };
                if let Some(id) = st.command.take() {
                    st.tool.run_command(id, &mut cx);
                }
                if st.sidebar {
                    st.tool.sidebar(ui, &mut cx);
                }
                st.tool.ui(ui, &mut cx);
            },
            Home {
                tool,
                services,
                fonts_ready: false,
                command: None,
                sidebar,
                is_home: true,
                actions: Vec::new(),
            },
        )
}

fn open_add_source(h: &mut Harness<'_, Home<'_>>) {
    h.state_mut().command = Some("logs.add_source");
    h.run();
}

/// Pick `kind` (a Fluent key) in Add Source's Source dropdown, the
/// dialog's top one.
fn pick_kind(h: &mut Harness<'_, Home<'_>>, services: &Services, kind: &str) {
    h.get_all_by_role(egui::accesskit::Role::ComboBox)
        .min_by(|a, b| a.rect().min.y.total_cmp(&b.rect().min.y))
        .unwrap()
        .click();
    h.run();
    h.get_by_label(&services.t(kind)).click();
    h.run();
}

/// BUG-0136: switching the kind drew the new kind's form, in the same
/// frame, inside the old kind's modal, which remembered that size. Cancel
/// and Add Source again opened the first kind's few rows in the tall box
/// of the other kind, its buttons floating halfway down.
#[test]
fn add_source_opens_at_its_own_size_after_a_kind_switch() {
    let dir = tempfile::tempdir().unwrap();
    let boot = boot(dir.path());
    let services = &boot.services;
    let mut h = harness(services, false);
    let cancel = services.t("cancel");
    // The dialog is centred in the window, so its heading's height says
    // how tall it is: the taller the box, the higher its top.
    let title = services.t("logs-add-source-title");
    let top = |h: &Harness<'_, Home>| h.get_by_label(&title).rect().min.y;
    h.run();
    open_add_source(&mut h);
    let first = top(&h);
    // To Elasticsearch, whose form is much taller, and back out.
    pick_kind(&mut h, services, "logs-kind-elastic");
    assert!(
        top(&h) < first - 100.0,
        "the Elasticsearch form is the taller one"
    );
    h.get_by_label_contains(&cancel).click();
    h.run();
    open_add_source(&mut h);
    let again = top(&h);
    assert!(
        (again - first).abs() < 2.0,
        "the dialog's top was at {first}, now at {again}: it kept the other kind's size"
    );
}

/// BUG-0140: the owner saw Add Source → Local File taller than the other
/// kinds' forms. The box fits its form when the room under its buttons
/// is the dialog's own margin, the same for every kind, Local File
/// last, after every other kind has been through the dialog.
#[test]
fn every_add_source_kind_is_as_tall_as_its_form() {
    let dir = tempfile::tempdir().unwrap();
    let boot = boot(dir.path());
    let services = &boot.services;
    let mut h = harness(services, false);
    let cancel = services.t("cancel");
    let title = services.t("logs-add-source-title");
    // Centred in a 1000 px window: the room under Cancel down to the
    // box's bottom edge, plus a constant.
    let spare = |h: &Harness<'_, Home>| {
        let top = h.get_by_label(&title).rect().min.y;
        let bottom = h.get_by_label_contains(&cancel).rect().max.y;
        1000.0 - top - bottom
    };
    h.run();
    open_add_source(&mut h);
    let local = spare(&h);
    let mut off = Vec::new();
    for kind in [
        "logs-kind-ssh",
        "logs-kind-command",
        "logs-kind-remote-command",
        "logs-kind-paste",
        "logs-kind-journald",
        "logs-kind-eventlog",
        "logs-kind-grafana",
        "logs-kind-http",
        "logs-kind-elastic",
        "logs-kind-local",
    ] {
        pick_kind(&mut h, services, kind);
        let now = spare(&h);
        if (now - local).abs() >= 2.0 {
            let top = h.get_by_label(&title).rect().min.y;
            let bottom = h.get_by_label_contains(&cancel).rect().max.y;
            off.push(format!(
                "{kind}: {now:.0} (top {top:.0}, bottom {bottom:.0})"
            ));
        }
    }
    assert!(
        off.is_empty(),
        "px under the buttons against Local File's first {local:.0}: {off:?}"
    );
}

/// CR-0112: the Windows Event Log's channel is a dropdown (typed or
/// chosen), not a row of Application / System / Security buttons.
#[test]
fn the_event_log_channel_is_a_dropdown() {
    let dir = tempfile::tempdir().unwrap();
    let boot = boot(dir.path());
    let services = &boot.services;
    let mut h = harness(services, false);
    h.run();
    open_add_source(&mut h);
    pick_kind(&mut h, services, "logs-kind-eventlog");
    assert!(
        h.query_by_label_contains("Security").is_none(),
        "no channel buttons"
    );
    h.get_by_label(hs_ui::icons::CARET_DOWN).click();
    h.run();
    for log in ["Application", "System", "Security"] {
        assert!(
            h.query_by_label(log).is_some(),
            "{log} is in the channel dropdown"
        );
    }
    // The option's button and its text both read System.
    h.get_all_by_label("System")
        .next()
        .expect("System in the dropdown")
        .click();
    h.run();
    assert!(
        h.query_all_by_value("System").next().is_some(),
        "the choice fills the field"
    );
}

/// BUG-0139: deleting a saved source left the tab opened from it. The
/// delete now asks the shell to close the tabs showing that source, by
/// the key the source's tab answers - and a tab opened by hand on the
/// same file answers none, so it stays.
#[test]
fn deleting_a_saved_source_closes_the_tab_opened_from_it() {
    let dir = tempfile::tempdir().unwrap();
    let boot = boot(dir.path());
    let services = &boot.services;
    let log = dir.path().join("app.log");
    std::fs::write(&log, "2026-12-14 INFO started\n").unwrap();
    let spec = tool_logs::source::SourceSpec::LocalFile {
        path: log.to_string_lossy().to_string(),
    };
    let src = tool_logs::source::SavedSource {
        name: "App Log".into(),
        spec: spec.clone(),
        ..Default::default()
    };
    src.save(&services.workspace.read().root().join("logs"))
        .unwrap();

    // The tab the sidebar would open for it, and one opened by hand.
    let mut actions = Vec::new();
    let mut cx = ToolContext {
        services,
        tab_id: 2,
        env_id: None,
        actions: &mut actions,
        is_home: false,
    };
    let mut saved_tab = tool_logs::LogsFactory.create(services, None);
    assert!(saved_tab.open(
        OpenRequest::Text {
            mime: tool_logs::SPEC_MIME.into(),
            body: serde_json::to_string(&src).unwrap(),
        },
        &mut cx,
    ));
    let key = saved_tab
        .saved_item()
        .expect("a tab opened from a saved source names it");
    let mut by_hand = tool_logs::LogsFactory.create(services, None);
    assert!(by_hand.open(
        OpenRequest::File {
            uri: log.to_string_lossy().to_string(),
            line: None,
        },
        &mut cx,
    ));
    assert_eq!(
        by_hand.saved_item(),
        None,
        "a file opened by hand is not the source"
    );

    // Delete it from the sidebar's right-click menu, and confirm.
    let mut h = harness(services, true);
    h.run();
    h.run();
    // The home dashboard lists it too; the sidebar is drawn first.
    h.get_all_by_label("App Log")
        .next()
        .expect("App Log in the sidebar")
        .click_secondary();
    h.run();
    h.get_by_label_contains(&services.t("logs-delete-source"))
        .click();
    h.run();
    // The confirmation's heading and its button both say Delete Source;
    // the button is the lower one.
    h.get_all_by_label_contains(&services.t("logs-delete-source"))
        .max_by(|a, b| a.rect().min.y.total_cmp(&b.rect().min.y))
        .expect("the confirmation's Delete Source button")
        .click();
    h.run();
    let closes: Vec<&String> = h
        .state()
        .actions
        .iter()
        .filter_map(|a| match a {
            Action::CloseTabsShowing { item } => Some(item),
            _ => None,
        })
        .collect();
    assert_eq!(closes, vec![&key], "the source's tabs are closed with it");
}

/// A jump to a line picks that record, and Find Everywhere takes its id,
/// while a filter leaves other records out (BUG-0223).
#[test]
fn a_jump_picks_the_record_it_names_behind_a_filter() {
    let tmp = tempfile::tempdir().unwrap();
    let boot = boot(tmp.path());
    let log = tmp.path().join("app.log");
    let lines: Vec<String> = (1..=6)
        .map(|i| {
            let level = if i % 2 == 0 { "ERROR" } else { "INFO" };
            format!("2026-12-29T10:00:0{i}Z {level} record-{i}")
        })
        .collect();
    std::fs::write(&log, lines.join("\n") + "\n").unwrap();
    let chip = tool_logs::filter::Chip::new(tool_logs::filter::ChipKind::LevelAtLeast(
        hs_core::loglevel::Level::Error,
    ));
    let state = tool_logs::State {
        spec: Some(tool_logs::source::SourceSpec::LocalFile {
            path: log.to_string_lossy().into_owned(),
        }),
        tail_lines: 100,
        chips: vec![chip],
        detail_open: true,
        ..Default::default()
    };
    let state = serde_json::to_value(&state).unwrap();
    let mut h = harness(&boot.services, false);
    h.state_mut().tool = tool_logs::LogsFactory.create(&boot.services, Some(state));
    h.state_mut().is_home = false;
    for _ in 0..300 {
        h.step();
        if h.query_all_by_label_contains("record-6").next().is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let go = |h: &mut Harness<'_, Home<'_>>, line: &str| {
        let st = h.state_mut();
        let mut cx = ToolContext {
            services: st.services,
            tab_id: 1,
            env_id: None,
            actions: &mut st.actions,
            is_home: false,
        };
        let request = OpenRequest::Text {
            mime: tool_logs::GOTO_MIME.into(),
            body: line.into(),
        };
        let took = st.tool.open(request, &mut cx);
        h.run_steps(4);
        took
    };
    assert!(go(&mut h, "4"));
    h.state_mut().command = Some("logs.timeline");
    h.run_steps(3);
    let asked = h.state().actions.iter().any(
        |a| matches!(a, Action::RunCommand { id } if id == "home.timeline:2026-12-29T10:00:04+00:00"),
    );
    assert!(asked, "{:?}", h.state().actions);
    // One the filter hides is said to be hidden.
    assert!(!go(&mut h, "3"));
    let told = |a: &Action| matches!(a, Action::Toast { .. });
    assert!(h.state().actions.iter().any(told));
}

/// The Patterns panel (FEAT-0250): one row a kind of message, what is new
/// since a time, and a click that filters the list to the row.
#[test]
fn a_click_on_a_pattern_filters_the_list_to_it() {
    let tmp = tempfile::tempdir().unwrap();
    let boot = boot(tmp.path());
    let log = tmp.path().join("app.log");
    let mut lines: Vec<String> = (0..30)
        .map(|i| format!("2026-12-29T10:00:{i:02}Z INFO request {i} served in {i}ms"))
        .collect();
    lines.push("2026-12-29T10:01:00Z ERROR payment 7 refused by 10.0.0.4".into());
    lines.push("2026-12-29T10:02:00Z ERROR payment 9 refused by 10.0.0.5".into());
    std::fs::write(&log, lines.join("\n") + "\n").unwrap();
    let state = tool_logs::State {
        spec: Some(tool_logs::source::SourceSpec::LocalFile {
            path: log.to_string_lossy().into_owned(),
        }),
        tail_lines: 100,
        ..Default::default()
    };
    let state = serde_json::to_value(&state).unwrap();
    let mut h = harness(&boot.services, false);
    h.state_mut().tool = tool_logs::LogsFactory.create(&boot.services, Some(state));
    h.state_mut().is_home = false;
    h.state_mut().command = Some("logs.patterns");
    let wait = |h: &mut Harness<'_, Home<'_>>, text: &str| {
        for _ in 0..500 {
            h.step();
            if h.query_all_by_label_contains(text).next().is_some() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("no {text}");
    };
    wait(&mut h, "2 patterns");
    let served = "request 29 served";
    assert!(h.query_all_by_label_contains(served).next().is_some());
    // The rows move up once the count is in; click where they come to rest.
    h.run_steps(4);
    h.get_by_label_contains("refused by <ip>").click();
    h.run_steps(4);
    assert!(
        h.query_all_by_label_contains("payment 7 refused")
            .next()
            .is_some()
    );
    assert!(h.query_all_by_label_contains(served).next().is_none());
    // The panel still has both, and a second click takes the filter off.
    wait(&mut h, "2 patterns");
    h.run_steps(4);
    let row = h.query_all_by_label_contains("refused by <ip>").last();
    row.unwrap().click();
    h.run_steps(4);
    assert!(h.query_all_by_label_contains(served).next().is_some());
    let hint = h.get_by_role(egui::accesskit::Role::TextInput);
    hint.focus();
    h.run_steps(1);
    h.get_by_role(egui::accesskit::Role::TextInput)
        .type_text("2026-12-29T10:00:30Z");
    h.run_steps(3);
    assert!(h.query_all_by_label_contains("1 new").next().is_some());
}
