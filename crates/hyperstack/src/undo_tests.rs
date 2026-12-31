//! Undo a delete as it is used (FEAT-0262): the row's menu, the
//! confirmation, the toast's command, and the item back where it was.

use std::sync::Arc;
use std::time::{Duration, Instant};

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use hs_core::Services;
use hs_core::paths::DataDir;
use hs_core::runtime::NoopWaker;
use hs_core::secrets::KdfParams;
use hs_core::tool::{Action, Tool, ToolContext, ToolFactory};
use tool_api::model::{Collection, Item, Request};

struct Tab<'s> {
    tool: Box<dyn Tool>,
    services: &'s Services,
    actions: Vec<Action>,
    ready: bool,
    /// Draw the tool's sidebar instead of its pane.
    sidebar: bool,
}

impl Tab<'_> {
    /// The command of the Undo toast this tab asked for.
    fn undo(&self, factory: &str) -> Option<String> {
        self.actions.iter().find_map(|a| match a {
            Action::ToastUndo {
                factory_id,
                command,
                ..
            } if factory_id == factory => Some(command.clone()),
            _ => None,
        })
    }

    fn run(&mut self, command: &str) -> bool {
        let mut cx = ToolContext {
            services: self.services,
            tab_id: 1,
            env_id: None,
            actions: &mut self.actions,
            is_home: false,
        };
        self.tool.run_command(command, &mut cx)
    }
}

fn open<'s>(s: &'s Services, tool: Box<dyn Tool>) -> Harness<'s, Tab<'s>> {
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
                tool,
                services: s,
                actions: Vec::new(),
                ready: false,
                sidebar: true,
            },
        );
    steps(&mut h);
    h
}

fn steps(h: &mut Harness<'_, Tab<'_>>) {
    for _ in 0..6 {
        h.step();
    }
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

#[test]
fn a_deleted_collection_comes_back_from_its_toast() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = DataDir::resolve(Some(tmp.path())).unwrap();
    let boot = crate::bootstrap::services(paths, Arc::new(NoopWaker), KdfParams::FAST).unwrap();
    let s = &boot.services;
    let c = Collection {
        name: "Shop".into(),
        items: vec![Item::Request(Request {
            id: "r1".into(),
            name: "List Orders".into(),
            ..Default::default()
        })],
        ..Default::default()
    };
    let dir = s.workspace.read().root().join("api").join("collections");
    c.save(&dir).unwrap();

    let mut h = open(s, tool_api::ApiFactory.create(s, None));
    h.get_by_label("Shop").click_secondary();
    steps(&mut h);
    h.get_by_label_contains(&s.t("api-delete-collection"))
        .click();
    steps(&mut h);
    h.state_mut().sidebar = false;
    steps(&mut h);
    h.get_by_label(&s.t("api-delete")).click();
    steps(&mut h);
    assert!(Collection::load_all(&dir).is_empty(), "the delete is real");

    let command = h.state().undo("api").expect("the toast offers Undo");
    assert!(h.state_mut().run(&command));
    let back = Collection::load_all(&dir);
    assert_eq!(back.len(), 1);
    assert_eq!(back[0].id, c.id);
    assert!(back[0].find("r1").is_some(), "with its request");
    assert!(
        h.state_mut().run(&command),
        "a second Undo is taken and does nothing"
    );
    assert_eq!(Collection::load_all(&dir).len(), 1);
}

/// BUG-0231, as it is used: the collection is deleted from its menu, the
/// Undo is left alone, and the token its request had saved leaves the
/// vault on its own. It waits out the real Undo time.
#[test]
fn a_collection_that_stays_deleted_takes_its_token_out_of_the_vault() {
    use hs_core::secrets::SecretRef;
    use secrecy::SecretString;
    use tool_api::model::Auth;

    let tmp = tempfile::tempdir().unwrap();
    let paths = DataDir::resolve(Some(tmp.path())).unwrap();
    let boot = crate::bootstrap::services(paths, Arc::new(NoopWaker), KdfParams::FAST).unwrap();
    let s = &boot.services;
    s.secrets
        .initialize(&SecretString::from("pw".to_string()))
        .unwrap();
    let token = s
        .secrets
        .create(
            "API: List Orders",
            &SecretString::from("zq7-token".to_string()),
        )
        .unwrap()
        .to_string_ref();
    let c = Collection {
        name: "Shop".into(),
        items: vec![Item::Request(Request {
            id: "r1".into(),
            name: "List Orders".into(),
            auth: Auth {
                token: token.clone(),
                ..Default::default()
            },
            ..Default::default()
        })],
        ..Default::default()
    };
    let dir = s.workspace.read().root().join("api").join("collections");
    c.save(&dir).unwrap();

    let mut h = open(s, tool_api::ApiFactory.create(s, None));
    h.get_by_label("Shop").click_secondary();
    steps(&mut h);
    h.get_by_label_contains(&s.t("api-delete-collection"))
        .click();
    steps(&mut h);
    h.state_mut().sidebar = false;
    steps(&mut h);
    h.get_by_label(&s.t("api-delete")).click();
    steps(&mut h);
    assert!(Collection::load_all(&dir).is_empty(), "the delete is real");
    let held = || s.secrets.get(&SecretRef::parse(&token).unwrap()).is_ok();
    assert!(held(), "kept while Undo is offered");

    let start = Instant::now();
    while held() {
        assert!(
            start.elapsed() < Duration::from_secs(40),
            "the token is still in the vault"
        );
        std::thread::sleep(Duration::from_millis(250));
    }
}

#[test]
fn a_deleted_note_comes_back_from_its_toast() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = DataDir::resolve(Some(tmp.path())).unwrap();
    let boot = crate::bootstrap::services(paths, Arc::new(NoopWaker), KdfParams::FAST).unwrap();
    let s = &boot.services;
    let dir = s.workspace.read().root().join("notes");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("kept.md");
    let text = "# Kept\n\nevery word";
    std::fs::write(&path, text).unwrap();

    let mut h = open(
        s,
        crate::tools::scratchpad::ScratchpadFactory.create(s, None),
    );
    until(&mut h, "the note", |h| h.query_by_label("Kept").is_some());
    h.get_by_label("Kept").click_secondary();
    steps(&mut h);
    let delete = format!("{} {}", hs_ui::icons::TRASH, s.t("delete"));
    h.get_by_label(&delete).click();
    steps(&mut h);
    h.get_by_label(&s.t("delete")).click();
    steps(&mut h);
    assert!(!path.exists(), "the delete is real");

    let command = h.state().undo("scratchpad").expect("the toast offers Undo");
    assert!(h.state_mut().run(&command));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    steps(&mut h);
    assert!(h.query_by_label("Kept").is_some(), "and is listed again");
}
