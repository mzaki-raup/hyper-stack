//! Search Everywhere finds what is saved with every tool closed (FEAT-0224).

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use hs_core::Services;
use hs_core::connections::ConnectionProfile;
use hs_core::paths::DataDir;
use hs_core::runtime::NoopWaker;
use hs_core::secrets::KdfParams;
use hs_core::tool::{OpenRequest, Tool, ToolContext, ToolFactory};

use crate::saved::{Saved, reader};

fn factories() -> Vec<Box<dyn ToolFactory>> {
    vec![
        Box::new(tool_db::DbFactory),
        Box::new(tool_api::ApiFactory),
        Box::new(tool_devtools::DevtoolsFactory),
        Box::new(tool_logs::LogsFactory),
        Box::new(crate::tools::scratchpad::ScratchpadFactory),
        // Its hosts are connections, which the shell lists itself.
        Box::new(tool_ssh::SshFactory),
    ]
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// One of everything, as the tools write it.
fn workspace(s: &Services) {
    let root = s.workspace.read().root().to_path_buf();
    let conn = ConnectionProfile {
        name: "Shop".into(),
        kind: "db".into(),
        ..Default::default()
    };
    write(
        &root.join("queries/shop/late-orders.sql"),
        &format!(
            "-- hyperstack: {{\"id\":\"1\",\"name\":\"Late Orders\",\"connection\":\"{}\"}}\nSELECT 1\n",
            conn.id
        ),
    );
    s.connections.write().upsert(conn).unwrap();
    let mut c = tool_api::model::Collection {
        id: "c1".into(),
        name: "Billing".into(),
        ..Default::default()
    };
    c.items
        .push(tool_api::model::Item::Request(tool_api::model::Request {
            id: "r1".into(),
            name: "List Invoices".into(),
            method: "GET".into(),
            ..Default::default()
        }));
    c.save(&root.join("api/collections")).unwrap();
    write(&root.join("notes/n1.md"), "# Release plan\n\nSteps\n");
    let snippet = |name: &str| tool_devtools::snippets::Snippet {
        name: name.into(),
        language: "sql".into(),
        body: "SELECT 2".into(),
        ..Default::default()
    };
    tool_devtools::snippets::save(&root, &[snippet("First"), snippet("Failed Orders")]).unwrap();
    tool_logs::source::SavedSource {
        name: "Gateway".into(),
        spec: tool_logs::source::SourceSpec::LocalFile {
            path: "gateway.log".into(),
        },
        ..Default::default()
    }
    .save(&root.join("logs"))
    .unwrap();
}

fn boot(dir: &Path) -> crate::bootstrap::Boot {
    let paths = DataDir::resolve(Some(&dir.join("data"))).unwrap();
    crate::bootstrap::services(paths, Arc::new(NoopWaker), KdfParams::FAST).unwrap()
}

fn read(s: &Services) -> Vec<Saved> {
    reader(&factories(), s)()
}

/// A fresh tab of the item's tool, opened on it.
fn open(s: &Services, saved: &Saved) -> Box<dyn Tool> {
    let factory = factories()
        .into_iter()
        .find(|f| f.descriptor().id == saved.tool)
        .unwrap();
    let mut tool = factory.create(s, None);
    let mut actions = Vec::new();
    let mut cx = ToolContext {
        services: s,
        tab_id: 1,
        env_id: None,
        actions: &mut actions,
        is_home: false,
    };
    assert!(tool.open(saved.item.request.clone(), &mut cx), "{saved:?}");
    tool
}

#[test]
fn every_saved_item_is_found_and_opens_with_no_tab_open() {
    let dir = tempfile::tempdir().unwrap();
    let boot = boot(dir.path());
    let s = &boot.services;
    assert!(read(s).is_empty(), "a new workspace has saved nothing");
    workspace(s);
    let all = read(s);
    let mut got: Vec<(&str, &str, &str)> = all
        .iter()
        .map(|x| (x.tool, x.item.title.as_str(), x.item.subtitle.as_str()))
        .collect();
    got.sort();
    assert_eq!(
        got,
        [
            ("api", "GET List Invoices", "Billing"),
            ("db", "# Late Orders", "Shop"),
            ("devtools", "Failed Orders", "Snippets / sql"),
            ("devtools", "First", "Snippets / sql"),
            ("logs", "Gateway", "Logs"),
            ("scratchpad", "Release plan", "Scratchpad"),
        ]
    );
    let find = |title: &str| all.iter().find(|x| x.item.title == title).unwrap();

    let query = open(s, find("# Late Orders"));
    assert_eq!(query.save_state()["sql"], "SELECT 1\n");
    // The address it opens by is the one its tab goes by, so a second pick
    // finds that tab.
    let OpenRequest::File { uri, .. } = &find("# Late Orders").item.request else {
        panic!("a query opens by its address");
    };
    assert_eq!(query.current_uri().as_ref(), Some(uri));
    let request = open(s, find("GET List Invoices"));
    assert_eq!(request.current_uri().as_deref(), Some("api://c1/r1"));
    let note = open(s, find("Release plan"));
    assert_eq!(note.current_uri().as_deref(), Some("note://n1"));
    let snippet = open(s, find("Failed Orders"));
    assert_eq!(
        snippet.current_uri().as_deref(),
        Some("devtools://snippets")
    );
    let log = open(s, find("Gateway"));
    assert!(log.saved_item().is_some_and(|i| i.contains("Gateway")));
}

#[test]
fn a_deleted_item_is_gone_from_the_next_reading() {
    let dir = tempfile::tempdir().unwrap();
    let boot = boot(dir.path());
    let s = &boot.services;
    workspace(s);
    let root = s.workspace.read().root().to_path_buf();
    std::fs::remove_file(root.join("queries/shop/late-orders.sql")).unwrap();
    std::fs::remove_file(root.join("notes/n1.md")).unwrap();
    let left = read(s);
    assert_eq!(left.len(), 4);
    assert!(
        !left
            .iter()
            .any(|x| x.tool == "db" || x.tool == "scratchpad")
    );
}

#[test]
fn ten_thousand_saved_items_are_ranked_within_a_frame() {
    let titles: Vec<(String, String)> = (0..10_000)
        .map(|i| {
            (
                format!("GET List Invoices {i}"),
                format!("Billing / Folder {}", i % 40),
            )
        })
        .collect();
    let items: Vec<(&str, Option<&str>)> = titles
        .iter()
        .map(|(t, s)| (t.as_str(), Some(s.as_str())))
        .collect();
    // The best of a few, so another process does not decide the result.
    let best = (0..7)
        .map(|_| {
            let t = Instant::now();
            assert!(!hs_core::fuzzy::rank("invoices 99", &items).is_empty());
            t.elapsed()
        })
        .min()
        .unwrap();
    println!("ranked in {best:?}");
    assert!(best < Duration::from_millis(16), "{best:?}");
}
