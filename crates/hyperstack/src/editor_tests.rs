//! The editor tab with several projects, driven through the `Tool` trait
//! with real services on a throwaway data folder.

use std::path::Path;
use std::sync::Arc;

use hs_core::paths::DataDir;
use hs_core::runtime::NoopWaker;
use hs_core::secrets::KdfParams;
use hs_core::tool::{OpenRequest, ToolContext, ToolFactory};
use serde_json::{Value, json};

fn files(state: &Value, project: usize) -> Vec<String> {
    state["projects"][project]["files"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|f| {
                    Path::new(f["path"].as_str().unwrap())
                        .file_name()
                        .unwrap()
                        .to_string_lossy()
                        .to_string()
                })
                .collect()
        })
        .unwrap_or_default()
}

fn requests(actions: &[hs_core::tool::Action], new_tab: bool) -> Vec<String> {
    actions
        .iter()
        .filter_map(|a| match a {
            hs_core::tool::Action::OpenTool {
                factory_id,
                request: Some(OpenRequest::File { uri, .. }),
            } if factory_id == "editor" && !new_tab => Some(uri.clone()),
            hs_core::tool::Action::OpenToolNewTab {
                factory_id,
                request: Some(OpenRequest::File { uri, .. }),
            } if factory_id == "editor" && new_tab => Some(uri.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn one_tab_per_project_with_its_files_inside() {
    let tmp = std::env::temp_dir().join(format!("hs-editor-projects-{}", hs_core::new_id()));
    std::fs::create_dir_all(&tmp).unwrap();
    // The editor reports canonical paths; on the CI runner `%TEMP%` is
    // spelled `C:\WINDOWS\SystemTemp` while the volume says `C:\Windows`,
    // so expected paths are built from the canonical folder (without the
    // `\\?\` prefix `canonicalize` adds on Windows).
    let canonical = std::fs::canonicalize(&tmp).unwrap();
    let canonical = canonical.to_string_lossy().to_string();
    let tmp = std::path::PathBuf::from(
        canonical
            .strip_prefix(r"\\?\")
            .unwrap_or(&canonical)
            .to_string(),
    );
    let (a, b, other) = (tmp.join("alpha"), tmp.join("beta"), tmp.join("loose"));
    std::fs::create_dir_all(a.join("sub")).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(a.join("a.rs"), "fn a() {}\n").unwrap();
    std::fs::write(a.join("sub/b.rs"), "one\ntwo\nthree\n").unwrap();
    std::fs::write(b.join("c.md"), "# c\n").unwrap();
    std::fs::write(other.join("o.txt"), "o\n").unwrap();

    let paths = DataDir::resolve(Some(&tmp.join("data"))).unwrap();
    let boot = crate::bootstrap::services(paths, Arc::new(NoopWaker), KdfParams::FAST).unwrap();
    let s = &boot.services;
    let factory = tool_editor::EditorFactory;
    let p = |p: &Path| p.to_string_lossy().to_string();
    let file = |path: &Path, line: Option<u32>| OpenRequest::File { uri: p(path), line };
    let mut actions = Vec::new();
    let mut cx = ToolContext {
        services: s,
        tab_id: 1,
        env_id: None,
        actions: &mut actions,
        is_home: false,
    };

    // A layout saved before several projects existed: one folder, one
    // file. The window tab is the project, titled with its folder.
    let legacy = json!({ "root": a, "path": a.join("a.rs"), "cursor": 3 });
    let mut t = factory.create(s, Some(legacy));
    assert_eq!(t.title(), "alpha");
    // The shell routes to this tab: its files and folder, any file inside
    // it; not another project or a file elsewhere.
    assert_eq!(t.uri_affinity(&p(&a.join("a.rs"))), Some(0));
    assert_eq!(t.uri_affinity(&p(&a)), Some(0));
    assert_eq!(
        t.uri_affinity(&p(&a.join("sub/.."))),
        Some(0),
        "a normalized spelling of an existing project root has exact affinity"
    );
    #[cfg(windows)]
    assert_eq!(
        t.uri_affinity(&p(&a.join("sub\\.."))),
        Some(0),
        "Windows-style separator variants still identify the same project root"
    );
    assert_eq!(t.uri_affinity(&p(&a.join("sub/b.rs"))), Some(3));
    assert_eq!(t.uri_affinity(&p(&b)), None);
    assert_eq!(t.uri_affinity(&p(&other.join("o.txt"))), None);

    // A file of the project opens as another file tab inside it.
    assert!(t.open(file(&a.join("sub/b.rs"), Some(2)), &mut cx));
    assert_eq!(t.title(), "alpha");
    let state = t.save_state();
    assert_eq!(state["projects"].as_array().unwrap().len(), 1);
    assert_eq!(files(&state, 0), ["a.rs", "b.rs"]);
    // The cursor followed the requested line (line 2 starts at char 4).
    assert_eq!(state["projects"][0]["files"][1]["cursor"], 4);
    assert!(
        state.get("path").is_none(),
        "the old one-file fields are not written"
    );
    let t2 = factory.create(s, Some(state.clone()));
    assert_eq!(
        t2.save_state(),
        state,
        "the saved layout restores as it was"
    );

    // Another folder never joins this tab: it goes to a new one.
    assert!(t.open(file(&b, None), &mut cx));
    assert_eq!(requests(cx.actions, true), [p(&b)]);
    assert_eq!(t.save_state()["projects"].as_array().unwrap().len(), 1);

    // A fresh tab takes the folder and becomes that project.
    let mut tb = factory.create(s, None);
    assert_eq!(tb.uri_affinity(&p(&b)), Some(200));
    assert!(tb.open(file(&b, None), &mut cx));
    assert_eq!(tb.title(), "beta");
    assert!(tb.open(file(&b.join("c.md"), None), &mut cx));
    assert_eq!(files(&tb.save_state(), 0), ["c.md"]);

    // A file outside every project: an Other Files tab collects them.
    let mut to = factory.create(s, None);
    assert!(to.open(file(&other.join("o.txt"), None), &mut cx));
    assert_eq!(to.title(), "o.txt");
    assert_eq!(to.uri_affinity(&p(&tmp.join("x.txt"))), Some(200));
    assert_eq!(
        to.uri_affinity(&p(&b)),
        None,
        "a folder is not an Other File"
    );

    // Next/previous walk the file tabs; closing the last leaves Untitled.
    assert!(t.run_command("editor.next_file", &mut cx));
    assert!(t.run_command("editor.close_file", &mut cx));
    assert_eq!(files(&t.save_state(), 0).len(), 1);
    assert!(t.run_command("editor.close_file", &mut cx));
    assert!(files(&t.save_state(), 0).is_empty());
    assert!(!t.dirty());

    // A tab saved with several projects keeps one; the others move to
    // tabs of their own on its first frame (not saved back here).
    let multi = json!({
        "projects": [
            { "root": a, "files": [{ "path": a.join("a.rs") }] },
            { "root": b, "files": [{ "path": b.join("c.md") }] }
        ],
        "active": 1
    });
    let tm = factory.create(s, Some(multi));
    assert_eq!(tm.title(), "beta");
    assert_eq!(tm.save_state()["projects"].as_array().unwrap().len(), 1);

    // The home tab is a dashboard and answers for nothing. It used to
    // report the file it happened to hold, which meant the first file
    // opened anywhere landed in it - and the activity then had no
    // dashboard for the rest of the workspace's life, with no way back
    // (owner's report, 2026-10-27).
    let home = json!({ "root": a, "path": a.join("a.rs") });
    let mut th = factory.create(s, Some(home));
    assert_eq!(
        th.uri_affinity(&p(&a.join("a.rs"))),
        Some(0),
        "a working tab still answers for the file it holds"
    );
    th.set_home_tab(true, s);
    assert_eq!(
        th.current_uri(),
        None,
        "a dashboard shows nothing of its own"
    );
    assert_eq!(
        th.uri_affinity(&p(&a.join("a.rs"))),
        None,
        "and claims no file, so the shell gives the file a tab beside it"
    );
    assert_eq!(th.uri_affinity(&p(&a)), None);
    assert!(
        th.project_roots().is_empty(),
        "a dashboard holds no project, so removing one never closes it"
    );
    assert!(
        !th.draws_toolbar(),
        "and has nothing for a toolbar of editor verbs to act on"
    );
    assert!(
        !th.open(file(&a.join("a.rs"), None), &mut cx),
        "a request routed here directly is refused rather than filling the dashboard"
    );

    drop(boot);
    let _ = std::fs::remove_dir_all(&tmp);
}

/// A picture asked of the editor from outside - the command line, another
/// tool - goes to the graphics tool, as one clicked in the tree does; it
/// was opened as a buffer of bytes (BUG-0057). A text file still opens
/// here.
#[test]
fn a_picture_sent_to_the_editor_opens_in_graphics() {
    let tmp = std::env::temp_dir().join(format!("hs-editor-picture-{}", hs_core::new_id()));
    std::fs::create_dir_all(tmp.join("proj")).unwrap();
    let pic = tmp.join("proj/logo.png");
    std::fs::write(&pic, b"\x89PNG\r\n\x1a\n").unwrap();
    std::fs::write(tmp.join("proj/notes.txt"), "notes\n").unwrap();
    let paths = DataDir::resolve(Some(&tmp.join("data"))).unwrap();
    let boot = crate::bootstrap::services(paths, Arc::new(NoopWaker), KdfParams::FAST).unwrap();
    let s = &boot.services;
    let mut t = tool_editor::EditorFactory.create(s, Some(json!({ "root": tmp.join("proj") })));
    let mut actions = Vec::new();
    let mut cx = ToolContext {
        services: s,
        tab_id: 1,
        env_id: None,
        actions: &mut actions,
        is_home: false,
    };
    let uri = pic.to_string_lossy().to_string();
    assert!(t.open(
        OpenRequest::File {
            uri: uri.clone(),
            line: None
        },
        &mut cx
    ));
    assert!(
        files(&t.save_state(), 0).is_empty(),
        "the picture is not opened as a buffer"
    );
    let to_graphics = actions.iter().any(|a| {
        matches!(a, hs_core::tool::Action::OpenTool {
            factory_id,
            request: Some(OpenRequest::File { uri: u, .. }),
        } if factory_id == "graphics" && *u == uri)
    });
    assert!(
        to_graphics,
        "the picture goes to the graphics tool: {actions:?}"
    );

    let mut actions = Vec::new();
    let mut cx = ToolContext {
        services: s,
        tab_id: 1,
        env_id: None,
        actions: &mut actions,
        is_home: false,
    };
    let text = tmp.join("proj/notes.txt").to_string_lossy().to_string();
    assert!(t.open(
        OpenRequest::File {
            uri: text,
            line: None
        },
        &mut cx
    ));
    assert_eq!(files(&t.save_state(), 0), ["notes.txt"]);
    drop(boot);
    let _ = std::fs::remove_dir_all(&tmp);
}

/// The debug panel keeps the height it was given: its Console tab must not
/// creep up the window frame after frame. The console reserved 26 px for
/// its input row, which is a field (about 32 px) tall, so the content came
/// out taller than the panel and `egui::Panel` - which remembers the size
/// its content produced - grew it to its 600 px ceiling, covering the
/// editor (BUG-0051).
#[test]
fn the_debug_panel_keeps_its_height_frame_after_frame() {
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    let tmp = std::env::temp_dir().join(format!("hs-editor-debug-{}", hs_core::new_id()));
    std::fs::create_dir_all(tmp.join("proj")).unwrap();
    std::fs::write(tmp.join("proj/main.py"), "print('hi')\n").unwrap();
    let paths = DataDir::resolve(Some(&tmp.join("data"))).unwrap();
    let boot = crate::bootstrap::services(paths, Arc::new(NoopWaker), KdfParams::FAST).unwrap();
    let s = boot.services.clone();
    let root = tmp.join("proj");
    let mut t = tool_editor::EditorFactory.create(&s, Some(json!({ "root": root })));
    let mut actions = Vec::new();
    {
        let mut cx = ToolContext {
            services: &s,
            tab_id: 1,
            env_id: None,
            actions: &mut actions,
            is_home: false,
        };
        assert!(t.run_command("debug.panel", &mut cx), "the panel opens");
    }
    let mut fonts_ready = false;
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1400.0, 640.0))
        .build_ui(|ui| {
            if !fonts_ready {
                // The editor draws with the named families the app installs
                // at startup; a fresh context has none.
                hs_ui::icons::install_fonts(ui.ctx());
                fonts_ready = true;
                return;
            }
            let mut actions = Vec::new();
            let mut cx = ToolContext {
                services: &s,
                tab_id: 1,
                env_id: None,
                actions: &mut actions,
                is_home: false,
            };
            t.ui(ui, &mut cx);
        });
    harness.run_steps(3);
    let first = harness.get_by_label_contains("Console").rect().top();
    harness.run_steps(60);
    let later = harness.get_by_label_contains("Console").rect().top();
    assert!(
        (first - later).abs() < 1.0,
        "the panel grew: its Console tab moved from y={first} to y={later}"
    );
}

/// An Editor tab drawn over a data folder of its own.
struct Bench {
    tmp: tempfile::TempDir,
    pane: egui_kittest::Harness<'static, BenchPane>,
}

struct BenchPane {
    tool: Box<dyn hs_core::tool::Tool>,
    boot: crate::bootstrap::Boot,
    fonts_ready: bool,
}

impl BenchPane {
    fn with<R>(
        &mut self,
        f: impl FnOnce(&mut dyn hs_core::tool::Tool, &mut ToolContext) -> R,
    ) -> R {
        let mut actions = Vec::new();
        let mut cx = ToolContext {
            services: &self.boot.services,
            tab_id: 1,
            env_id: None,
            actions: &mut actions,
            is_home: false,
        };
        f(self.tool.as_mut(), &mut cx)
    }
}

impl Bench {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let paths = DataDir::resolve(Some(&tmp.path().join("data"))).unwrap();
        let boot = crate::bootstrap::services(paths, Arc::new(NoopWaker), KdfParams::FAST).unwrap();
        let tool = tool_editor::EditorFactory.create(&boot.services, None);
        let pane = egui_kittest::Harness::builder()
            .with_size(egui::vec2(1300.0, 800.0))
            .build_ui_state(
                |ui, st: &mut BenchPane| {
                    if !st.fonts_ready {
                        hs_ui::icons::install_fonts(ui.ctx());
                        st.fonts_ready = true;
                        return;
                    }
                    st.with(|tool, cx| tool.ui(ui, cx));
                },
                BenchPane {
                    tool,
                    boot,
                    fonts_ready: false,
                },
            );
        Self { tmp, pane }
    }

    fn open(&mut self, name: &str, text: &str) -> std::path::PathBuf {
        let path = self.tmp.path().join(name);
        std::fs::write(&path, text).unwrap();
        let uri = path.to_string_lossy().to_string();
        let open = |tool: &mut dyn hs_core::tool::Tool, cx: &mut ToolContext| {
            tool.open(OpenRequest::File { uri, line: None }, cx)
        };
        assert!(self.pane.state_mut().with(open));
        self.pane.run_steps(3);
        path
    }

    fn command(&mut self, id: &str) {
        assert!(
            self.pane
                .state_mut()
                .with(|tool, cx| tool.run_command(id, cx))
        );
        self.pane.run_steps(2);
    }

    /// Click into the text and type at its start.
    fn type_at_start(&mut self, text: &str) {
        self.click_text();
        self.pane
            .key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Home);
        self.pane.run_steps(2);
        self.pane.event(egui::Event::Text(text.into()));
        self.pane.run_steps(2);
    }

    fn click_text(&mut self) {
        let at = egui::pos2(900.0, 400.0);
        self.pane.hover_at(at);
        self.pane.drag_at(at);
        self.pane.drop_at(at);
        self.pane.run_steps(2);
    }

    fn until(&mut self, what: &str, ready: impl Fn(&Self) -> bool) {
        let start = std::time::Instant::now();
        while !ready(self) {
            assert!(start.elapsed().as_secs() < 20, "no {what}");
            std::thread::sleep(std::time::Duration::from_millis(10));
            self.pane.run_steps(1);
        }
    }

    fn kept(&self) -> Vec<String> {
        fn walk(dir: &Path, out: &mut Vec<String>) {
            for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                if e.path().is_dir() {
                    walk(&e.path(), out);
                // A version still being written has a name of its own,
                // and is gone by the time it is read (BUG-0238).
                } else if !e.file_name().to_string_lossy().starts_with('.') {
                    out.push(std::fs::read_to_string(e.path()).unwrap_or_default());
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.tmp.path().join("data/local-history"), &mut out);
        out.sort();
        out
    }
}

#[test]
fn an_earlier_version_is_restored_as_one_undo_step() {
    use egui_kittest::kittest::Queryable;
    let mut b = Bench::new();
    let file = b.open("notes.txt", "one\ntwo\n");
    let disk = || std::fs::read_to_string(&file).unwrap();
    b.type_at_start("X");
    b.command("file.save");
    assert_eq!(disk(), "Xone\ntwo\n");
    // Not a count of files: a version is written under another name
    // first, and that file counts as one while it is there (BUG-0237).
    b.until("two versions", |b| {
        b.kept() == ["Xone\ntwo\n", "one\ntwo\n"]
    });
    assert_eq!(b.kept(), ["Xone\ntwo\n", "one\ntwo\n"]);

    b.command("editor.local_history");
    // The newest is what is in the editor: the one before it is picked.
    b.until("comparison", |b| b.pane.query_by_label("+1").is_some());
    b.pane.get_by_label_contains("Restore").click();
    b.until("editor", |b| {
        b.pane.query_by_label_contains("Local History of").is_none()
    });
    assert_eq!(disk(), "Xone\ntwo\n", "the file waits for a save");
    b.command("file.save");
    assert_eq!(disk(), "one\ntwo\n");
    b.click_text();
    b.pane
        .key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
    b.pane.run_steps(2);
    b.command("file.save");
    assert_eq!(disk(), "Xone\ntwo\n", "one undo takes it back");
}

#[test]
fn an_environment_file_leaves_no_copy_and_the_setting_stops_all() {
    use egui_kittest::kittest::Queryable;
    let mut b = Bench::new();
    let env = b.open(".env.local", "DB_PASSWORD=needle-7413\n");
    b.type_at_start("#");
    b.command("file.save");
    assert!(std::fs::read_to_string(&env).unwrap().starts_with('#'));
    b.command("editor.local_history");
    b.until("reason", |b| {
        b.pane
            .query_by_label_contains("versions are not encrypted")
            .is_some()
    });
    let s = b.pane.state().boot.services.clone();
    s.settings.write().editor.local_history = false;
    b.open("plain.txt", "needle-7413\n");
    b.type_at_start("#");
    b.command("file.save");
    b.command("editor.local_history");
    b.until("reason", |b| {
        b.pane
            .query_by_label_contains("Local History is off")
            .is_some()
    });
    assert!(b.kept().is_empty());
}
