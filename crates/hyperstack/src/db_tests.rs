//! The Database tab's phase-H schema tools, driven through the `Tool` trait
//! with real services, a real SQLite database and a real connection profile.
//!
//! The four features are dialogs and a cross-tool hand-over, which unit
//! tests in `tool-db` cannot reach: they need a connected session, the
//! snapshot round trip and the shell's action queue. kittest runs the frames
//! headlessly, so the dialogs are opened, read and clicked here rather than
//! only by hand (`docs/GOTCHAS.md`, "Headless and GUI Testing").

use std::sync::Arc;
use std::time::Duration;

use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use hs_core::Services;
use hs_core::connections::ConnectionProfile;
use hs_core::paths::DataDir;
use hs_core::runtime::NoopWaker;
use hs_core::secrets::KdfParams;
use hs_core::tool::{Action, GRAPHICS_MIME, OpenRequest, Tool, ToolContext, ToolFactory};

/// Creates a SQLite database with two related tables and returns its path.
fn make_db(path: &std::path::Path, with_note: bool) {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let cfg = tool_db::driver::ConnectConfig {
            engine: tool_db::driver::Engine::Sqlite,
            path: path.to_string_lossy().into(),
            ..Default::default()
        };
        let mut s = tool_db::driver::connect(&cfg).await.expect("sqlite opens");
        let note = if with_note { ", note TEXT" } else { "" };
        for sql in [
            "CREATE TABLE customers (id INTEGER PRIMARY KEY AUTOINCREMENT, email TEXT NOT NULL)"
                .to_string(),
            format!(
                "CREATE TABLE orders (id INTEGER PRIMARY KEY AUTOINCREMENT, \
                 customer_id INTEGER NOT NULL REFERENCES customers(id){note})"
            ),
        ] {
            let mut c = tool_db::driver::Collect::default();
            s.execute(&sql, &mut c)
                .await
                .unwrap_or_else(|e| panic!("{sql}: {e}"));
        }
    });
}

/// Runs statements against an existing SQLite file.
fn seed(path: &std::path::Path, statements: &[&str]) {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let cfg = tool_db::driver::ConnectConfig {
            engine: tool_db::driver::Engine::Sqlite,
            path: path.to_string_lossy().into(),
            ..Default::default()
        };
        let mut s = tool_db::driver::connect(&cfg).await.expect("sqlite opens");
        for sql in statements {
            let mut c = tool_db::driver::Collect::default();
            s.execute(sql, &mut c)
                .await
                .unwrap_or_else(|e| panic!("{sql}: {e}"));
        }
    });
}

/// A saved `db` profile pointing at a SQLite file.
fn profile(name: &str, path: &std::path::Path) -> ConnectionProfile {
    let mut db = toml::Table::new();
    db.insert("engine".into(), "sqlite".into());
    db.insert("path".into(), path.to_string_lossy().to_string().into());
    let mut fields = toml::Table::new();
    fields.insert("db".into(), toml::Value::Table(db));
    ConnectionProfile {
        name: name.into(),
        kind: "db".into(),
        fields,
        ..Default::default()
    }
}

struct Tab<'s> {
    tool: Box<dyn Tool>,
    services: &'s Services,
    actions: Vec<Action>,
    /// A palette command to run on the next frame.
    command: Option<String>,
    /// Draw the tool's toolbar above its pane, as the shell does.
    toolbar: bool,
    fonts_ready: bool,
}

fn harness<'s>(services: &'s Services, conn_id: String) -> Harness<'s, Tab<'s>> {
    harness_with_sql(services, conn_id, "")
}

/// As [`harness`], with the query editor already holding `sql`, which is how
/// a restored tab arrives and what `db.compare_data` reads its table from.
fn harness_with_sql<'s>(
    services: &'s Services,
    conn_id: String,
    sql: &str,
) -> Harness<'s, Tab<'s>> {
    let factory = tool_db::DbFactory;
    let restore = (!sql.is_empty()).then(|| serde_json::json!({ "sql": sql }));
    let mut tool = factory.create(services, restore);
    let mut actions = Vec::new();
    let mut cx = ToolContext {
        services,
        tab_id: 1,
        env_id: None,
        actions: &mut actions,
        is_home: false,
    };
    // Opening the connection is what starts the session.
    assert!(tool.open(OpenRequest::Connection { id: conn_id }, &mut cx));

    Harness::new_ui_state(
        |ui, st: &mut Tab| {
            if !st.fonts_ready {
                // The editor and the icons draw with the named families the
                // app installs at startup; a fresh context has none.
                hs_ui::icons::install_fonts(ui.ctx());
                st.fonts_ready = true;
                return;
            }
            ui.set_width(900.0);
            ui.set_height(640.0);
            let services = st.services;
            let mut actions = std::mem::take(&mut st.actions);
            let mut cx = ToolContext {
                services,
                tab_id: 1,
                env_id: None,
                actions: &mut actions,
                is_home: false,
            };
            if let Some(c) = st.command.take() {
                st.tool.run_command(&c, &mut cx);
            }
            if st.toolbar {
                ui.horizontal_wrapped(|ui| st.tool.toolbar(ui, &mut cx));
            }
            st.tool.ui(ui, &mut cx);
            st.actions = actions;
        },
        Tab {
            tool,
            services,
            actions,
            command: None,
            toolbar: false,
            fonts_ready: false,
        },
    )
}

/// Runs frames until `done` is satisfied, giving the session's own task time
/// to answer between them. The work is real I/O on another thread, so the
/// test waits for it rather than assuming one frame is enough.
fn pump(
    h: &mut Harness<'_, Tab<'_>>,
    what: &str,
    mut done: impl FnMut(&mut Harness<'_, Tab<'_>>) -> bool,
) {
    for _ in 0..200 {
        h.run();
        if done(h) {
            return;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    panic!("timed out waiting for {what}");
}

fn boot(dir: &std::path::Path) -> crate::bootstrap::Boot {
    let paths = DataDir::resolve(Some(&dir.join("data"))).unwrap();
    crate::bootstrap::services(paths, Arc::new(NoopWaker), KdfParams::FAST).unwrap()
}

#[test]
fn the_er_diagram_reaches_the_graphics_tool() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("shop.db");
    make_db(&db, true);
    let boot = boot(tmp.path());
    let s = &boot.services;
    let p = profile("shop", &db);
    let id = p.id.clone();
    s.connections.write().upsert(p).unwrap();

    let mut h = harness(s, id);
    // Wait for the schema tree's first answer, so the session is up.
    pump(&mut h, "the connection", |h| {
        h.state().tool.current_connection().is_some()
    });
    h.state_mut().command = Some("db.erd".into());

    pump(&mut h, "the diagram hand-over", |h| {
        h.state()
            .actions
            .iter()
            .any(|a| matches!(a, Action::OpenTool { factory_id, .. } if factory_id == "graphics"))
    });

    // The hand-over carries a whole ERD, not a path or a blank document.
    let body = h
        .state()
        .actions
        .iter()
        .find_map(|a| match a {
            Action::OpenTool {
                factory_id,
                request: Some(OpenRequest::Text { mime, body }),
            } if factory_id == "graphics" && mime == GRAPHICS_MIME => Some(body.clone()),
            _ => None,
        })
        .expect("the ER diagram goes out as a graphics Text request");
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    let doc: hs_diagram::DiagramDoc =
        serde_json::from_value(v["open_diagram"].clone()).expect("an open_diagram document");
    let mut names: Vec<&str> = doc.nodes.iter().map(|n| n.label.as_str()).collect();
    names.sort();
    assert_eq!(names, ["customers", "orders"]);
    assert_eq!(doc.edges.len(), 1, "the foreign key is one edge");
    // The key column carries its badge, which is what makes it an ERD
    // rather than a box of text.
    let orders = doc.nodes.iter().find(|n| n.label == "orders").unwrap();
    let cols = &orders.erd.as_ref().unwrap().columns;
    assert_eq!(cols[0].name, "id");
    assert_eq!(cols[0].key, hs_diagram::model::ColumnKey::Primary);
    assert_eq!(cols[1].key, hs_diagram::model::ColumnKey::Foreign);
}

#[test]
fn the_ddl_dialog_opens_with_the_schemas_statements() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("shop.db");
    make_db(&db, true);
    let boot = boot(tmp.path());
    let s = &boot.services;
    let p = profile("shop", &db);
    let id = p.id.clone();
    s.connections.write().upsert(p).unwrap();

    let mut h = harness(s, id);
    pump(&mut h, "the connection", |h| {
        h.state().tool.current_connection().is_some()
    });
    h.state_mut().command = Some("db.ddl".into());
    pump(&mut h, "the DDL dialog", |h| {
        h.query_by_label("Generated DDL").is_some()
    });

    // Its controls are all there and named as the locale file says.
    for label in [
        "Dialect",
        "IF NOT EXISTS",
        "DROP First",
        "Indexes",
        "Foreign Keys",
        "Open in Editor",
    ] {
        assert!(
            h.query_by_label(label).is_some(),
            "the DDL dialog should offer {label}"
        );
    }
    // Toggling an option re-generates without panicking, and the dialog
    // stays up.
    h.get_by_label("DROP First").click();
    h.run();
    assert!(h.query_by_label("Generated DDL").is_some());

    // Open in Editor puts the script in the query editor.
    h.get_by_label("Open in Editor").click();
    h.run();
    let sql = h.state().tool.save_state()["sql"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(sql.contains("CREATE TABLE orders"), "{sql}");
    assert!(sql.contains("CREATE TABLE customers"), "{sql}");
    assert!(sql.contains("AUTOINCREMENT"), "{sql}");
    // DROP First was ticked before the script was taken.
    assert!(sql.contains("DROP TABLE IF EXISTS"), "{sql}");
    // SQLite has no ALTER TABLE ADD CONSTRAINT, so the key is inline.
    assert!(sql.contains("FOREIGN KEY (customer_id)"), "{sql}");
    assert!(!sql.contains("ADD CONSTRAINT"), "{sql}");
}

#[test]
fn a_schema_compare_reports_the_column_the_target_lacks() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("source.db");
    let target = tmp.path().join("target.db");
    // The target is the same schema without `orders.note`.
    make_db(&source, true);
    make_db(&target, false);
    let boot = boot(tmp.path());
    let s = &boot.services;
    let src = profile("source", &source);
    let src_id = src.id.clone();
    let tgt = profile("target", &target);
    {
        let mut c = s.connections.write();
        c.upsert(src).unwrap();
        c.upsert(tgt).unwrap();
    }

    let mut h = harness(s, src_id);
    pump(&mut h, "the connection", |h| {
        h.state().tool.current_connection().is_some()
    });
    h.state_mut().command = Some("db.compare_schema".into());
    pump(&mut h, "the compare picker", |h| {
        h.query_by_label("Compare Against").is_some()
    });

    // The combo carries its text in a child node rather than its own
    // label, so it is reached by role.
    h.get_by_role(egui::accesskit::Role::ComboBox).click();
    h.run();
    // The other saved profile is offered; this tab's own is not, being the
    // source side of the compare.
    assert!(
        h.query_by_label("source").is_none(),
        "the tab's own connection is the source, so it is not a target"
    );
    h.get_by_label("target").click();
    h.run();
    h.get_by_label("Compare").click();

    // Generate Migration is only drawn once the compare came back with
    // differences, so waiting for it proves the whole round trip.
    pump(&mut h, "the compare result", |h| {
        h.query_by_label("Generate Migration").is_some()
    });
    // The difference is reported from the target's point of view.
    assert!(h.query_by_label("orders.note").is_some());

    // The migration is additive SQL for that column.
    h.get_by_label("Generate Migration").click();
    h.run();
    h.get_by_label("Open in Editor").click();
    h.run();
    let sql = h.state().tool.save_state()["sql"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(sql.contains("ADD COLUMN note"), "{sql}");
    // Nothing destructive is ever live SQL.
    for line in sql.lines().filter(|l| l.contains("DROP")) {
        assert!(line.trim_start().starts_with("--"), "{line}");
    }
}

#[test]
fn a_data_compare_reports_the_rows_that_differ() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("source.db");
    let target = tmp.path().join("target.db");
    make_db(&source, true);
    make_db(&target, true);
    // Same keys 1 and 2 on both sides: row 1 differs, row 2 matches, and
    // row 3 is only on the source.
    seed(
        &source,
        &["INSERT INTO customers (id, email) VALUES (1, 'a@x'), (2, 'b@x'), (3, 'c@x')"],
    );
    seed(
        &target,
        &["INSERT INTO customers (id, email) VALUES (1, 'CHANGED'), (2, 'b@x')"],
    );

    let boot = boot(tmp.path());
    let s = &boot.services;
    let src = profile("source", &source);
    let src_id = src.id.clone();
    let tgt = profile("target", &target);
    {
        let mut c = s.connections.write();
        c.upsert(src).unwrap();
        c.upsert(tgt).unwrap();
    }

    // `db.compare_data` takes its table from the statement in the editor,
    // the same way Export and the editable grid do.
    let mut h = harness_with_sql(s, src_id, "SELECT * FROM customers");
    pump(&mut h, "the connection", |h| {
        h.state().tool.current_connection().is_some()
    });
    h.state_mut().command = Some("db.compare_data".into());
    pump(&mut h, "the data compare picker", |h| {
        h.query_by_label("Row Limit").is_some()
    });
    h.get_by_role(egui::accesskit::Role::ComboBox).click();
    h.run();
    h.get_by_label("target").click();
    h.run();
    h.get_by_label("Compare").click();

    pump(&mut h, "the data compare result", |h| {
        h.query_by_label("Generate Row Changes").is_some()
    });
    h.get_by_label("Generate Row Changes").click();
    h.run();
    h.get_by_label("Open in Editor").click();
    h.run();
    let sql = h.state().tool.save_state()["sql"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    // Row 3 is only on the source, so the target needs it.
    assert!(sql.contains("INSERT INTO customers"), "{sql}");
    assert!(sql.contains("'c@x'"), "{sql}");
    // Row 1 differs, and only the column that differs is set.
    assert!(
        sql.contains("UPDATE customers SET email = 'a@x' WHERE id = '1'"),
        "{sql}"
    );
    // Row 2 matches on both sides, so it is not mentioned at all.
    assert!(
        !sql.contains("'b@x'"),
        "a matching row needs no statement: {sql}"
    );
    // Nothing destructive is ever live SQL.
    for line in sql.lines().filter(|l| l.contains("DELETE")) {
        assert!(line.trim_start().starts_with("--"), "{line}");
    }
}

/// How many customers the SQLite file holds, read through its own session.
fn customers(path: &std::path::Path) -> usize {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let cfg = tool_db::driver::ConnectConfig {
            engine: tool_db::driver::Engine::Sqlite,
            path: path.to_string_lossy().into(),
            ..Default::default()
        };
        let mut s = tool_db::driver::connect(&cfg).await.expect("sqlite opens");
        let mut c = tool_db::driver::Collect::default();
        s.execute("SELECT id FROM customers", &mut c)
            .await
            .expect("the count reads");
        c.rows.len()
    })
}

/// A protected environment, saved; the caller makes it the active one.
fn protected_env(s: &Services, name: &str) -> String {
    let env = hs_core::environments::Environment {
        name: name.into(),
        protected: true,
        ..Default::default()
    };
    let id = env.id.clone();
    s.environments.write().upsert(env).unwrap();
    id
}

fn offers(h: &Harness<'_, Tab<'_>>, label: &str) -> bool {
    h.query_all_by_label_contains(label).next().is_some()
}

/// BUG-0108: a tab on a profile with no environment of its own, connected
/// while nothing was protected, refuses its writes from the frame the
/// active environment is a protected one - with no event to tell it - and
/// runs them again once it is not.
#[test]
fn a_tab_open_before_its_environment_was_protected_refuses_its_writes() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("shop.db");
    make_db(&db, true);
    let boot = boot(tmp.path());
    let s = &boot.services;
    let p = profile("shop", &db);
    let id = p.id.clone();
    s.connections.write().upsert(p).unwrap();

    let mut h = harness_with_sql(s, id, "INSERT INTO customers (email) VALUES ('late@x')");
    h.state_mut().toolbar = true;
    pump(&mut h, "the connection", |h| {
        h.state().tool.current_connection().is_some()
    });
    assert!(!offers(&h, "Allow Writes"), "nothing is protected yet");

    let prod = protected_env(s, "PROD");
    s.environments.write().active = Some(prod);
    pump(&mut h, "the tab to lock", |h| offers(h, "Allow Writes"));
    h.state_mut().command = Some("db.run_script".into());
    for _ in 0..20 {
        h.step();
        std::thread::sleep(Duration::from_millis(25));
    }
    assert_eq!(
        customers(&db),
        0,
        "the INSERT ran on a protected environment"
    );

    s.environments.write().active = None;
    pump(&mut h, "the tab to open again", |h| {
        !offers(h, "Allow Writes")
    });
    // The session reconnects writable; the statement is sent once it is up.
    // A running statement draws a spinner, so frames are stepped one by one.
    let mut ran = false;
    for _ in 0..200 {
        h.state_mut().command = Some("db.run_script".into());
        h.step();
        std::thread::sleep(Duration::from_millis(50));
        if customers(&db) > 0 {
            ran = true;
            break;
        }
    }
    assert!(ran, "the INSERT runs once the environment is not protected");
}

/// Run `sql` in the tab as Run does, and wait until `done`.
fn run_until(h: &mut Harness<'_, Tab<'_>>, sql_done: &mut dyn FnMut() -> bool) -> bool {
    for _ in 0..200 {
        h.state_mut().command = Some("db.run_script".into());
        h.step();
        std::thread::sleep(Duration::from_millis(50));
        if sql_done() {
            return true;
        }
    }
    false
}

/// FEAT-0228: a write is in the audit log with its connection, a read is
/// not, a write a protected environment refuses is there as refused, and
/// none of the three leaves its value in the log's folder.
#[test]
fn the_audit_log_has_the_writes_and_the_refusals_and_no_value() {
    use hs_core::audit::Outcome;
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("shop.db");
    make_db(&db, true);
    let boot = boot(tmp.path());
    let s = &boot.services;
    let p = profile("shop", &db);
    let id = p.id.clone();
    s.connections.write().upsert(p).unwrap();
    let records = || s.audit.read().expect("the log reads").0;

    let read = "SELECT * FROM customers WHERE email = 'hunter22@x'";
    let mut h = harness_with_sql(s, id.clone(), read);
    pump(&mut h, "the connection", |h| {
        h.state().tool.current_connection().is_some()
    });
    let mut frames = 0;
    run_until(&mut h, &mut || {
        frames += 1;
        frames > 20
    });
    assert_eq!(records(), [], "a read is not recorded");
    drop(h);

    let write = "INSERT INTO customers (email) VALUES ('hunter22@x')";
    let mut h = harness_with_sql(s, id.clone(), write);
    pump(&mut h, "the connection", |h| {
        h.state().tool.current_connection().is_some()
    });
    assert!(run_until(&mut h, &mut || !records().is_empty()));
    let r = records().remove(0);
    assert_eq!((r.verb.as_str(), r.outcome), ("insert", Outcome::Ok));
    assert_eq!((r.tool.as_str(), r.connection.as_str()), ("db", "shop"));
    assert_eq!(r.connection_id, id);
    assert_eq!(r.detail, "INSERT INTO customers (email) VALUES (?)");

    let prod = protected_env(s, "PROD");
    s.environments.write().active = Some(prod);
    let refused = || {
        records()
            .into_iter()
            .find(|r| r.outcome == Outcome::Refused)
    };
    assert!(run_until(&mut h, &mut || refused().is_some()));
    let r = refused().expect("just seen");
    assert_eq!((r.environment.as_str(), r.protected), ("PROD", true));
    assert_eq!(r.detail, "INSERT INTO customers (email) VALUES (?)");

    let mut files = vec![s.audit.dir().to_path_buf()];
    let mut seen = 0;
    while let Some(at) = files.pop() {
        if at.is_dir() {
            files.extend(std::fs::read_dir(at).unwrap().map(|e| e.unwrap().path()));
        } else {
            seen += 1;
            let text = String::from_utf8_lossy(&std::fs::read(&at).unwrap()).into_owned();
            assert!(!text.contains("hunter22"), "{}: {text}", at.display());
        }
    }
    assert!(seen > 0, "the audit folder has its file");
}

/// BUG-0108: Allow Writes is given for one connection. A saved query of
/// another connection opened in the tab reconnects it there, locked.
#[test]
fn allow_writes_does_not_carry_to_another_connection() {
    let tmp = tempfile::tempdir().unwrap();
    let one = tmp.path().join("one.db");
    let two = tmp.path().join("two.db");
    make_db(&one, true);
    make_db(&two, true);
    let boot = boot(tmp.path());
    let s = &boot.services;
    let first = profile("one", &one);
    let first_id = first.id.clone();
    let second = profile("two", &two);
    let second_id = second.id.clone();
    {
        let mut c = s.connections.write();
        c.upsert(first).unwrap();
        c.upsert(second).unwrap();
    }
    let prod = protected_env(s, "PROD");
    s.environments.write().active = Some(prod);

    let mut h = harness(s, first_id);
    h.state_mut().toolbar = true;
    pump(&mut h, "the connection", |h| {
        h.state().tool.current_connection().is_some() && offers(h, "Allow Writes")
    });
    let button = |h: &Harness<'_, Tab<'_>>| {
        h.query_all_by(|n| {
            n.role() == egui::accesskit::Role::Button
                && n.label().is_some_and(|l| l.contains("Allow Writes"))
        })
        .last()
        .expect("an Allow Writes button")
        .click();
    };
    button(&h);
    pump(&mut h, "the Allow Writes dialog", |h| {
        offers(h, "Allow Writes?")
    });
    // The dialog's own button is drawn after the toolbar's.
    button(&h);
    pump(&mut h, "writes to be allowed", |h| {
        offers(h, "Writes Allowed")
    });

    let saved = s.workspace.read().root().join("queries").join("two");
    std::fs::create_dir_all(&saved).unwrap();
    let file = saved.join("late.sql");
    std::fs::write(
        &file,
        format!(
            "-- hyperstack: {}\nSELECT 1",
            serde_json::json!({ "id": "q1", "name": "late", "connection": second_id })
        ),
    )
    .unwrap();
    {
        let st = h.state_mut();
        let mut cx = ToolContext {
            services: st.services,
            tab_id: 1,
            env_id: None,
            actions: &mut st.actions,
            is_home: false,
        };
        assert!(st.tool.open(
            OpenRequest::File {
                uri: file.to_string_lossy().into(),
                line: None,
            },
            &mut cx,
        ));
    }
    assert_eq!(
        h.state().tool.current_connection(),
        Some(second_id.as_str())
    );
    pump(&mut h, "the tab to lock for the other connection", |h| {
        !offers(h, "Writes Allowed") && offers(h, "Allow Writes")
    });
}

/// BUG-0047: with a Design tab in front, New Query on the tab strip brings
/// the query tab it makes to the front; the designer does not stay over it.
#[test]
fn a_new_query_comes_in_front_of_the_design_tab() {
    use egui::accesskit::Role;
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("shop.db");
    make_db(&db, false);
    let boot = boot(tmp.path());
    let s = &boot.services;
    let p = profile("shop", &db);
    let id = p.id.clone();
    s.connections.write().upsert(p).unwrap();

    let mut h = harness(s, id);
    pump(&mut h, "the connection", |h| {
        h.state().tool.current_connection().is_some()
    });
    assert!(!offers(&h, "Apply"), "no designer is open yet");
    h.state_mut().command = Some("db.new_table".into());
    pump(&mut h, "the designer in front", |h| offers(h, "Apply"));
    h.get_by_role_and_label(Role::Button, "New Query").click();
    pump(&mut h, "the query tab in front", |h| !offers(h, "Apply"));
}

/// What a drag from `from` carries, and that letting go ends it.
fn drag(h: &mut Harness<'_, Tab<'_>>, from: egui::Pos2) -> Option<(String, bool)> {
    h.hover_at(from);
    h.step();
    h.drag_at(from);
    h.step();
    for i in 1..4 {
        h.hover_at(from + egui::vec2(8.0 * i as f32, 0.0));
        h.step();
    }
    let got = hs_ui::drops::dragged(&h.ctx).map(|d| d.item.clone());
    h.drop_at(from + egui::vec2(24.0, 0.0));
    h.step();
    h.step();
    match got? {
        hs_core::tool::DragItem::Text { body, json } => Some((body, json)),
        other => panic!("a result is dragged as text, not {other:?}"),
    }
}

/// FEAT-0223: a cell is dragged as its value, a row number as the row, the
/// `#` as every row shown.
#[test]
fn a_result_is_dragged_by_its_cells_and_its_row_numbers() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("drag.db");
    make_db(&file, false);
    seed(
        &file,
        &["INSERT INTO customers (id, email) VALUES (1, 'a@x'), (2, 'b@x')"],
    );
    let boot = boot(tmp.path());
    let s = &boot.services;
    let p = profile("drag", &file);
    let id = p.id.clone();
    s.connections.write().upsert(p).unwrap();
    let mut h = harness_with_sql(s, id, "SELECT * FROM customers ORDER BY id");
    // Until the session is up Run is disabled, and the command does nothing.
    h.state_mut().toolbar = true;
    pump(&mut h, "the session", |h| {
        h.query_all_by_label_contains("Run Script")
            .any(|n| !n.accesskit_node().is_disabled())
    });
    h.state_mut().command = Some("db.run_script".into());
    // `step`, not `pump`: a spinner turns while the statement runs.
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while h.query_by_label("b@x").is_none() {
        assert!(std::time::Instant::now() < deadline, "no result");
        h.step();
        std::thread::sleep(Duration::from_millis(20));
    }

    let cell = h.get_by_label("b@x").rect();
    let (body, json) = drag(&mut h, cell.left_center() + egui::vec2(4.0, 0.0)).expect("the cell");
    assert_eq!((body.as_str(), json), ("b@x", false));

    let one = h.get_by_label("2").rect();
    let gutter = egui::pos2(one.right() - 85.0, one.center().y);
    let (body, json) = drag(&mut h, gutter).expect("the row");
    assert!(json);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&body).unwrap(),
        serde_json::json!({ "id": 2, "email": "b@x" })
    );

    let top = h.get_by_label("a@x").rect().center().y - hs_ui::table::header_height();
    let (body, json) = drag(&mut h, egui::pos2(gutter.x, top)).expect("every row");
    assert!(json);
    let rows: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(rows.as_array().map(Vec::len), Some(2));
    assert_eq!(rows[0]["email"], "a@x");
}

/// FEAT-0243: a pinned result is compared with the next run by the table's
/// key, stays with its query tab, and none of its rows reach the disk.
#[test]
fn a_pinned_result_is_compared_with_the_next_run() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("pin.db");
    make_db(&file, false);
    let insert = |from: i64, to: i64| {
        (from..=to)
            .map(|i| format!("INSERT INTO customers (id, email) VALUES ({i}, 'pinned{i}@x')"))
            .collect::<Vec<_>>()
    };
    let rows = insert(8, 11);
    seed(&file, &rows.iter().map(String::as_str).collect::<Vec<_>>());
    let boot = boot(tmp.path());
    let s = &boot.services;
    let p = profile("pin", &file);
    let id = p.id.clone();
    s.connections.write().upsert(p).unwrap();
    let mut h = harness_with_sql(s, id, "SELECT * FROM customers ORDER BY id");
    h.state_mut().toolbar = true;
    // `step`, not `pump`: a spinner turns while a statement runs.
    let until = |h: &mut Harness<'_, Tab<'_>>, text: &str| {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while h.query_all_by_label_contains(text).next().is_none() {
            assert!(std::time::Instant::now() < deadline, "no {text:?}");
            h.step();
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    // Rows show before the run they come from has ended, and until then
    // Run, Pin and another tab's results wait for it.
    let ready = |h: &mut Harness<'_, Tab<'_>>| {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !h
            .query_all_by_label_contains("Run Script")
            .any(|n| !n.accesskit_node().is_disabled())
        {
            assert!(std::time::Instant::now() < deadline, "still running");
            h.step();
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    ready(&mut h);
    h.state_mut().command = Some("db.run_script".into());
    until(&mut h, "pinned11@x");
    ready(&mut h);
    h.state_mut().command = Some("db.pin".into());
    until(&mut h, "Pinned");

    seed(
        &file,
        &[
            "DELETE FROM customers WHERE id = 8",
            "UPDATE customers SET email = 'other@x' WHERE id = 10",
            "INSERT INTO customers (id, email) VALUES (12, 'late@x')",
        ],
    );
    h.state_mut().command = Some("db.run_script".into());
    until(&mut h, "late@x");
    ready(&mut h);
    until(&mut h, "Compare to Pinned");
    h.state_mut().command = Some("db.compare_pinned".into());
    until(&mut h, "1 added, 1 removed, 1 changed, 2 the same.");
    until(&mut h, "email: pinned10@x → other@x");

    // Another query tab has none; the pin is there on the way back.
    h.get_by_role_and_label(egui::accesskit::Role::Button, "New Query")
        .click();
    h.step();
    h.step();
    assert!(h.query_all_by_label_contains("1 added").next().is_none());

    let kept: String = crate::settings_tests::files_under(&tmp.path().join("data"))
        .iter()
        .filter_map(|p| std::fs::read(p).ok())
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .collect();
    assert!(!kept.contains("pinned10@x"), "a row is not on the disk");
}

/// Every query tab's unsaved text comes back after a restart, not only the
/// front one's; a layout from before keeps its one text in front (BUG-0224).
#[test]
fn three_unsaved_query_tabs_come_back_with_their_text() {
    let tmp = tempfile::tempdir().unwrap();
    let boot = boot(tmp.path());
    let s = &boot.services;
    let texts = |v: &serde_json::Value| -> Vec<String> {
        v["texts"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|t| t.as_str().unwrap_or_default().to_string())
                    .collect()
            })
            .unwrap_or_default()
    };
    let before = serde_json::json!({
        "queries": [null, null, null],
        "active_query": 1,
        "texts": ["SELECT 1;", "SELECT 2;", "SELECT 3;"],
    });
    let first = tool_db::DbFactory.create(s, Some(before)).save_state();
    assert_eq!(texts(&first), ["SELECT 1;", "SELECT 2;", "SELECT 3;"]);
    assert_eq!(first["sql"], "SELECT 2;", "the front tab's text");
    // Over a second restart too: what was written is what is read.
    let second = tool_db::DbFactory.create(s, Some(first)).save_state();
    assert_eq!(texts(&second), ["SELECT 1;", "SELECT 2;", "SELECT 3;"]);

    // A layout written before this kept one text, the front tab's.
    let old = serde_json::json!({
        "queries": [null, null],
        "active_query": 1,
        "sql": "SELECT 9;",
    });
    let got = tool_db::DbFactory.create(s, Some(old)).save_state();
    assert_eq!(texts(&got), ["", "SELECT 9;"]);

    // A text over the limit is not written; the tab comes back empty.
    let big = "x".repeat(tool_db::KEPT_TEXT_MAX + 1);
    let over = serde_json::json!({
        "queries": [null, null],
        "active_query": 0,
        "texts": ["SELECT 1;", big],
    });
    let got = tool_db::DbFactory.create(s, Some(over)).save_state();
    assert_eq!(texts(&got), ["SELECT 1;", ""]);
}
