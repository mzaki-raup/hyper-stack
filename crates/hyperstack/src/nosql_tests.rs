//! The NoSQL activity's Search tab driven through egui_kittest
//! (FEAT-0169, docs/tools/elk.md §6): what an Elasticsearch connection
//! shows while the cluster is being read, when it has nothing in it, and
//! when nothing answers - and that the tab is the one the kind opens.
//!
//! The cluster is a few lines of HTTP on a std thread; the tab reads it
//! on the runtime exactly as it reads a real one.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use hs_core::Services;
use hs_core::connections::ConnectionProfile;
use hs_core::elastic::ElasticFields;
use hs_core::paths::DataDir;
use hs_core::runtime::NoopWaker;
use hs_core::secrets::KdfParams;
use hs_core::tool::{Action, Tool, ToolContext, ToolFactory};

fn boot(dir: &std::path::Path) -> crate::bootstrap::Boot {
    let paths = DataDir::resolve(Some(&dir.join("data"))).unwrap();
    crate::bootstrap::services(paths, Arc::new(NoopWaker), KdfParams::FAST).unwrap()
}

const INFO: &str = r#"{"name":"n1","cluster_name":"docker-cluster","version":{"number":"8.15.3","build_flavor":"default"},"tagline":"You Know, for Search"}"#;
const HEALTH: &str = r#"{"cluster_name":"docker-cluster","status":"yellow","number_of_nodes":1,"number_of_data_nodes":1,"active_shards":3,"relocating_shards":0,"initializing_shards":0,"unassigned_shards":2}"#;
const INDICES: &str = r#"[{"health":"green","status":"open","index":"hs-logs","pri":"1","rep":"0","docs.count":"360","docs.deleted":"0","store.size":"49135"},{"health":"yellow","status":"open","index":"hs-orders","pri":"1","rep":"1","docs.count":"185","docs.deleted":"0","store.size":"14839"}]"#;

/// A cluster on a std thread: `answer` gives each path's body, and `None`
/// holds the request without ever answering it.
fn cluster(answer: fn(&str) -> Option<&'static str>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            std::thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 {
                        return;
                    }
                    let path = line.split_whitespace().nth(1).unwrap_or("").to_string();
                    // None of the tab's first reads has a body.
                    loop {
                        let mut h = String::new();
                        if reader.read_line(&mut h).unwrap_or(0) == 0 {
                            return;
                        }
                        if h.trim_end().is_empty() {
                            break;
                        }
                    }
                    let Some(body) = answer(&path) else {
                        // Held: the tab stays in its loading state.
                        std::thread::sleep(Duration::from_secs(30));
                        return;
                    };
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
                        body.len()
                    );
                    if stream.write_all(head.as_bytes()).is_err()
                        || stream.write_all(body.as_bytes()).is_err()
                    {
                        return;
                    }
                }
            });
        }
    });
    base
}

struct Tab<'s> {
    tool: Box<dyn Tool>,
    services: &'s Services,
    actions: Vec<Action>,
    ready: bool,
}

/// A NoSQL tab opened on a saved Elasticsearch profile at `url`.
fn open<'s>(services: &'s Services, url: &str) -> Harness<'s, Tab<'s>> {
    open_fields(
        services,
        ElasticFields {
            url: url.into(),
            ..Default::default()
        },
    )
}

/// A NoSQL tab opened on a saved Elasticsearch profile of these fields.
fn open_fields<'s>(services: &'s Services, fields: ElasticFields) -> Harness<'s, Tab<'s>> {
    let mut profile = ConnectionProfile {
        name: "Bench Search".into(),
        kind: "elasticsearch".into(),
        ..Default::default()
    };
    fields.write_into(&mut profile.fields);
    let id = profile.id.clone();
    services.connections.write().upsert(profile).unwrap();
    open_saved(services, &id)
}

/// The tab of a saved connection.
fn open_saved<'s>(services: &'s Services, id: &str) -> Harness<'s, Tab<'s>> {
    let tool =
        tool_nosql::NoSqlFactory.create(services, Some(serde_json::json!({ "conn_id": id })));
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
                let mut cx = ToolContext {
                    services: st.services,
                    tab_id: 1,
                    env_id: None,
                    actions: &mut st.actions,
                    is_home: false,
                };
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

fn count(h: &Harness<'_, Tab<'_>>, text: &str) -> usize {
    h.query_all_by_label_contains(text).count()
}

/// Step until `text` is on screen; the reads land from the runtime.
fn wait_for(h: &mut Harness<'_, Tab<'_>>, text: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while count(h, text) == 0 && Instant::now() < deadline {
        h.step();
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(count(h, text) > 0, "{text:?} never came on screen");
}

#[test]
fn the_search_tab_says_it_is_reading_the_cluster() {
    let dir = tempfile::tempdir().unwrap();
    let boot = boot(dir.path());
    let s = &boot.services;
    let mut h = open(s, &cluster(|_| None));
    wait_for(&mut h, &s.t("nosql-search-loading"));
    // The column's three sections and the Overview each say so.
    assert_eq!(count(&h, &s.t("nosql-search-loading")), 4);
    // The tab is the Search tab: its views are the toolbar's, and none of
    // the document stores' is there.
    for key in [
        "nosql-search-tab-overview",
        "nosql-search-tab-search",
        "nosql-search-tab-mappings",
        "nosql-search-tab-aliases",
        "nosql-search-tab-lifecycle",
        "nosql-search-refresh",
        "nosql-search-show-hidden",
    ] {
        assert!(count(&h, &s.t(key)) > 0, "{key}");
    }
    assert_eq!(count(&h, &s.t("nosql-tab-aggregate")), 0);
    assert_eq!(count(&h, &s.t("nosql-connecting")), 0);
    let st = h.state();
    let header = st.tool.header().expect("a header band");
    assert_eq!(header.name, "Bench Search");
    assert!(header.icon_uri.is_some(), "the Elasticsearch mark");
    assert!(st.tool.current_connection().is_some());
    // Its commands are the Search tab's, Run on the rebindable Run key.
    let commands = st.tool.commands();
    let ids: Vec<&str> = commands.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "nosql.db_column",
            "nosql.run",
            "nosql.search.more",
            "nosql.search.cancel",
            "nosql.refresh",
            "nosql.reconnect",
            "nosql.ai",
            "nosql.kibana",
            "nosql.search.quick",
            "nosql.search.show_hidden",
            "nosql.search.close_hit",
            "nosql.search.mapping.fields",
            "nosql.search.mapping.json",
            "nosql.search.view.overview",
            "nosql.search.view.search",
            "nosql.search.view.mappings",
            "nosql.search.view.aliases",
            "nosql.search.view.lifecycle",
            "nosql.search.hits.table",
            "nosql.search.hits.tree",
            "nosql.search.hits.json",
            "nosql.search.hits.aggregations",
        ]
    );
    assert_eq!(commands[1].shortcut_action.as_deref(), Some("run"));
    assert_eq!(commands[1].title, s.t("nosql-search-cmd-run"));
    // Only Run has a key: no new default chord (ui.md).
    assert!(
        commands
            .iter()
            .filter(|c| c.id != "nosql.run")
            .all(|c| c.shortcut_action.is_none())
    );
    // Every title is the locale's.
    assert!(commands.iter().all(|c| !c.title.starts_with("nosql-")));
}

#[test]
fn an_empty_cluster_says_it_has_nothing_yet() {
    let dir = tempfile::tempdir().unwrap();
    let boot = boot(dir.path());
    let s = &boot.services;
    let mut h = open(
        s,
        &cluster(|path| {
            Some(match path {
                "/" => INFO,
                "/_cluster/health" => HEALTH,
                "/_data_stream" => r#"{"data_streams":[]}"#,
                _ => "[]",
            })
        }),
    );
    wait_for(&mut h, &s.t("nosql-search-no-streams"));
    wait_for(&mut h, &s.t("nosql-search-no-aliases"));
    wait_for(&mut h, &s.t("nosql-search-no-indices"));
    // The column and the Overview's table both say so.
    assert_eq!(count(&h, &s.t("nosql-search-no-indices")), 2);
    assert_eq!(count(&h, &s.t("nosql-search-loading")), 0);
    // The header band names the product, its version and its health. They
    // are reads of their own, which may land after the lists (BUG-0196).
    let deadline = Instant::now() + Duration::from_secs(10);
    let blank = |h: &Harness<'_, Tab<'_>>| {
        let header = h.state().tool.header().expect("a header band");
        header.facts.iter().any(|(_, v)| v.is_empty())
    };
    h.step();
    while blank(&h) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
        h.step();
    }
    let header = h.state().tool.header().expect("a header band");
    let fact = |label: &str| {
        header
            .facts
            .iter()
            .find(|(l, _)| *l == s.t(label))
            .map(|(_, v)| v.clone())
    };
    assert_eq!(
        fact("nosql-search-fact-server").as_deref(),
        Some("Elasticsearch")
    );
    assert_eq!(fact("nosql-search-fact-version").as_deref(), Some("8.15.3"));
    assert_eq!(
        fact("nosql-search-fact-cluster").as_deref(),
        Some("docker-cluster")
    );
    assert_eq!(fact("nosql-search-fact-health").as_deref(), Some("Yellow"));

    // Search with nothing run says what to do, and Run with no target
    // says what is missing rather than sending anything.
    h.get_by_label_contains(&s.t("nosql-search-tab-search"))
        .click();
    h.run();
    assert_eq!(count(&h, &s.t("nosql-search-not-run")), 1);
    let mut actions = Vec::new();
    let st = h.state_mut();
    let mut cx = ToolContext {
        services: st.services,
        tab_id: 1,
        env_id: None,
        actions: &mut actions,
        is_home: false,
    };
    assert!(
        st.tool.run_command("run", &mut cx),
        "Ctrl+Enter's action runs the search"
    );
    h.run();
    assert_eq!(count(&h, &s.t("nosql-search-pick-target")), 1);
}

#[test]
fn the_overview_lists_the_indices_and_a_click_moves_to_search() {
    let dir = tempfile::tempdir().unwrap();
    let boot = boot(dir.path());
    let s = &boot.services;
    let mut h = open(
        s,
        &cluster(|path| {
            Some(match path {
                "/" => INFO,
                "/_cluster/health" => HEALTH,
                "/_data_stream" => r#"{"data_streams":[]}"#,
                p if p.starts_with("/_cat/indices") => INDICES,
                _ => "[]",
            })
        }),
    );
    wait_for(&mut h, "hs-orders");
    // Each index is in the column and in the Overview, with its figures.
    assert_eq!(count(&h, "hs-orders"), 2);
    assert_eq!(count(&h, "hs-logs"), 2);
    assert_eq!(count(&h, "49,135"), 1, "the size in bytes");
    assert_eq!(count(&h, "185"), 1);
    for key in [
        "nosql-search-col-health",
        "nosql-search-col-docs",
        "nosql-search-col-size",
        "nosql-search-col-replicas",
    ] {
        assert!(count(&h, &s.t(key)) > 0, "{key}");
    }
    // The line under the table says which count Documents is.
    assert_eq!(count(&h, "nested object"), 1);
    // Hiding the column leaves the Overview's own row.
    {
        let mut actions = Vec::new();
        let st = h.state_mut();
        let mut cx = ToolContext {
            services: st.services,
            tab_id: 1,
            env_id: None,
            actions: &mut actions,
            is_home: false,
        };
        assert!(st.tool.run_command("nosql.db_column", &mut cx));
    }
    h.run();
    assert_eq!(count(&h, "hs-orders"), 1);
    assert_eq!(count(&h, &s.t("nosql-search-show-hidden")), 0);
}

#[test]
fn a_cluster_that_does_not_answer_is_an_error_state_with_a_way_back() {
    let dir = tempfile::tempdir().unwrap();
    let boot = boot(dir.path());
    let s = &boot.services;
    let (_held, port) = crate::api_tests::held_port();
    let mut h = open(s, &format!("http://127.0.0.1:{port}"));
    let sentence = format!("Nothing answered at 127.0.0.1:{port}");
    wait_for(&mut h, &sentence);
    // The Overview and each of the column's sections carry the sentence.
    // Each is its own read, refused on its own time, so wait for all four.
    let deadline = Instant::now() + Duration::from_secs(10);
    while count(&h, &sentence) < 4 && Instant::now() < deadline {
        h.step();
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(count(&h, &sentence), 4);
    assert_eq!(
        count(&h, &s.t("nosql-retry")),
        1,
        "Try Again in the Overview"
    );
    assert_eq!(count(&h, &s.t("nosql-search-loading")), 0);
}

/// A profile whose secret is in a locked vault opens no tab that reads:
/// it says to unlock the vault, as the document stores do.
#[test]
fn a_locked_vault_is_said_before_anything_is_read() {
    let dir = tempfile::tempdir().unwrap();
    let boot = boot(dir.path());
    let s = &boot.services;
    let mut profile = ConnectionProfile {
        name: "Locked".into(),
        kind: "elasticsearch".into(),
        ..Default::default()
    };
    ElasticFields {
        url: "http://127.0.0.1:9".into(),
        credential: hs_core::service_auth::Credential {
            auth: "password".into(),
            user: "elastic".into(),
            secret: "secret:01HZX5J9K2M4N6P8Q0R2S4T6V8".into(),
            header: String::new(),
        },
        ..Default::default()
    }
    .write_into(&mut profile.fields);
    let id = profile.id.clone();
    s.connections.write().upsert(profile).unwrap();
    let mut tool = tool_nosql::NoSqlFactory.create(s, Some(serde_json::json!({ "conn_id": id })));
    let mut h = Harness::builder()
        .with_size(egui::vec2(900.0, 500.0))
        .build_ui(|ui| {
            let mut actions = Vec::new();
            let mut cx = ToolContext {
                services: s,
                tab_id: 1,
                env_id: None,
                actions: &mut actions,
                is_home: false,
            };
            tool.ui(ui, &mut cx);
        });
    h.run();
    assert!(
        h.query_all_by_label_contains(&s.t("nosql-vault-locked"))
            .count()
            > 0
    );
    assert_eq!(
        h.query_all_by_label_contains(&s.t("nosql-search-loading"))
            .count(),
        0
    );
}

/// BUG-0137: a cluster's tab restored while the vault is locked wore the
/// activity's plain glyph, a document store's sub-tabs and no header, and
/// stayed on "Unlock the vault" after the unlock. It is the Search tab
/// from the start, by the profile's kind, and the unlock connects it.
#[test]
fn a_cluster_tab_restored_with_the_vault_locked_is_a_search_tab_and_connects_on_unlock() {
    struct Restored<'s> {
        tool: Box<dyn Tool>,
        services: &'s Services,
        unlocked: bool,
    }
    let dir = tempfile::tempdir().unwrap();
    let boot = boot(dir.path());
    let s = &boot.services;
    let master = secrecy::SecretString::from("master".to_string());
    s.secrets.initialize(&master).unwrap();
    let secret = s
        .secrets
        .create("elastic", &secrecy::SecretString::from("pw".to_string()))
        .unwrap();
    // A cluster that never answers: once connected, the tab is loading.
    let url = cluster(|_| None);
    let mut profile = ConnectionProfile {
        name: "Restored".into(),
        kind: "elasticsearch".into(),
        ..Default::default()
    };
    ElasticFields {
        url,
        credential: hs_core::service_auth::Credential {
            auth: "password".into(),
            user: "elastic".into(),
            secret: secret.to_string_ref(),
            header: String::new(),
        },
        ..Default::default()
    }
    .write_into(&mut profile.fields);
    let id = profile.id.clone();
    s.connections.write().upsert(profile).unwrap();
    s.secrets.lock();
    let tool = tool_nosql::NoSqlFactory.create(s, Some(serde_json::json!({ "conn_id": id })));
    let mark = hs_ui::icons::conn_icon("elasticsearch", "").uri();
    assert!(mark.is_some(), "Elasticsearch has a logo");
    assert_eq!(
        tool.tab_icon_uri(),
        mark,
        "the tab wears the cluster's mark"
    );
    assert!(tool.header().is_some(), "the pane has its header band");
    let mut h = Harness::builder()
        .with_size(egui::vec2(1200.0, 600.0))
        .build_ui_state(
            |ui, st: &mut Restored| {
                let mut actions = Vec::new();
                let mut cx = ToolContext {
                    services: st.services,
                    tab_id: 1,
                    env_id: None,
                    actions: &mut actions,
                    is_home: false,
                };
                if st.unlocked {
                    st.unlocked = false;
                    st.tool
                        .on_event(&hs_core::events::Event::VaultUnlocked, &mut cx);
                }
                st.tool.toolbar(ui, &mut cx);
                st.tool.ui(ui, &mut cx);
            },
            Restored {
                tool,
                services: s,
                unlocked: false,
            },
        );
    h.run();
    let count =
        |h: &Harness<'_, Restored>, key: &str| h.query_all_by_label_contains(&s.t(key)).count();
    assert!(count(&h, "nosql-vault-locked") > 0, "it asks for the vault");
    assert_eq!(
        count(&h, "nosql-tab-find"),
        0,
        "no document store's sub-tabs"
    );
    assert!(
        count(&h, "ai-assistant") > 0,
        "the assistant stays hard right"
    );
    // The vault is unlocked, and the shell says so.
    s.secrets.unlock(&master).unwrap();
    h.state_mut().unlocked = true;
    h.run();
    assert_eq!(
        count(&h, "nosql-vault-locked"),
        0,
        "the unlock was not taken"
    );
    assert!(
        count(&h, "nosql-search-loading") > 0,
        "it reads the cluster"
    );
}

/// The bench Kibana's data view and a dashboard beside it, as `_find`
/// answers.
const KIBANA_FIND: &str = r#"{"page":1,"per_page":1000,"total":2,"saved_objects":[{"type":"index-pattern","id":"eb7f55dc-945e-4fe3-8405-82687953be34","attributes":{"title":"hs-logs","name":"HyperStack logs"}},{"type":"dashboard","id":"d-1","attributes":{"title":"Orders Overview"}}]}"#;

/// Run one of the tab's commands; what it asked the shell to do.
fn command(h: &mut Harness<'_, Tab<'_>>, id: &str) -> Vec<Action> {
    let mut actions = Vec::new();
    let st = h.state_mut();
    let mut cx = ToolContext {
        services: st.services,
        tab_id: 1,
        env_id: None,
        actions: &mut actions,
        is_home: false,
    };
    assert!(st.tool.run_command(id, &mut cx), "{id}");
    actions
}

/// Kibana's saved objects in the browse column and Open in Kibana
/// (FEAT-0170, docs/tools/elk.md §7): without a Kibana URL the section
/// says how to get one and the command opens nothing; with one, the
/// dashboards and data views are listed and Discover's address - on the
/// target's data view, over all time - goes to the Browser.
#[test]
fn saved_objects_are_listed_and_open_in_kibana_opens_discover() {
    let dir = tempfile::tempdir().unwrap();
    let boot = boot(dir.path());
    let s = &boot.services;
    // The cluster's own server answers Kibana's path too.
    let base = cluster(|path| {
        Some(match path {
            "/" => INFO,
            "/_cluster/health" => HEALTH,
            "/_data_stream" => r#"{"data_streams":[]}"#,
            p if p.starts_with("/_cat/indices") => INDICES,
            p if p.starts_with("/api/saved_objects/_find") => KIBANA_FIND,
            _ => "[]",
        })
    });

    let mut h = open(s, &base);
    wait_for(&mut h, &s.t("nosql-kibana-section-no-url"));
    assert_eq!(count(&h, &s.t("nosql-open-kibana")), 1, "drawn, disabled");
    // The palette's command opens nothing, and says why in a toast - the
    // disabled button's own reason (review of 2026-12-04).
    match command(&mut h, "nosql.kibana").as_slice() {
        [Action::Toast { text, .. }] => assert_eq!(text, &s.t("nosql-kibana-no-url")),
        other => panic!("{other:?}"),
    }

    let mut h = open_fields(
        s,
        ElasticFields {
            url: base.clone(),
            kibana_url: format!("{base}/"),
            index_pattern: "hs-logs".into(),
            ..Default::default()
        },
    );
    wait_for(&mut h, "Orders Overview");
    wait_for(&mut h, "HyperStack logs");
    assert_eq!(count(&h, &s.t("nosql-kibana-section-no-url")), 0);
    let actions = command(&mut h, "nosql.kibana");
    let url = match actions.as_slice() {
        [
            Action::OpenTool {
                factory_id,
                request: Some(hs_core::tool::OpenRequest::Url { url }),
            },
        ] if factory_id == "browser" => url.clone(),
        other => panic!("{other:?}"),
    };
    assert!(url.starts_with(&format!("{base}/app/discover#/?")), "{url}");
    assert!(
        url.contains("dataViewId:'eb7f55dc-945e-4fe3-8405-82687953be34'"),
        "{url}"
    );
    assert!(
        url.contains("from:'1970-01-01T00:00:00.000Z',to:now"),
        "{url}"
    );
}

/// How many times the health cluster below was asked for its health.
static HEALTH_ASKED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// The NoSQL dashboard's health card (FEAT-0171, docs/tools/elk.md §8): a
/// cluster's health under its card's detail, a profile whose secret is in
/// the locked vault saying so, a document store's card without a line,
/// and the health asked once per showing - again on Refresh, not every
/// frame.
#[test]
fn the_dashboard_shows_each_clusters_health_once_per_showing() {
    use std::sync::atomic::Ordering;
    let dir = tempfile::tempdir().unwrap();
    let boot = boot(dir.path());
    let s = &boot.services;
    let base = cluster(|path| {
        if path == "/_cluster/health" {
            HEALTH_ASKED.fetch_add(1, Ordering::SeqCst);
        }
        Some(match path {
            "/_cluster/health" => HEALTH,
            _ => "{}",
        })
    });
    let save = |name: &str, kind: &str, fields: Option<ElasticFields>| {
        let mut profile = ConnectionProfile {
            name: name.into(),
            kind: kind.into(),
            ..Default::default()
        };
        if let Some(f) = fields {
            f.write_into(&mut profile.fields);
        }
        s.connections.write().upsert(profile).unwrap();
    };
    save(
        "Bench Search",
        "elasticsearch",
        Some(ElasticFields {
            url: base.clone(),
            ..Default::default()
        }),
    );
    save(
        "Locked Search",
        "elasticsearch",
        Some(ElasticFields {
            url: "http://127.0.0.1:9".into(),
            credential: hs_core::service_auth::Credential {
                auth: "password".into(),
                user: "elastic".into(),
                secret: "secret:01HZX5J9K2M4N6P8Q0R2S4T6V8".into(),
                header: String::new(),
            },
            ..Default::default()
        }),
    );
    save("Orders", "mongodb", None);
    // A cluster that is not there: a port nothing listens on, read
    // through the same path as the others (review of 2026-12-04).
    let (_held, closed) = crate::api_tests::held_port();
    save(
        "Stopped Search",
        "elasticsearch",
        Some(ElasticFields {
            url: format!("http://127.0.0.1:{closed}"),
            ..Default::default()
        }),
    );

    let mut tool = tool_nosql::NoSqlFactory.create(s, None);
    let mut actions = Vec::new();
    let mut h = Harness::builder()
        .with_size(egui::vec2(1400.0, 900.0))
        .build_ui(|ui| {
            let mut cx = ToolContext {
                services: s,
                tab_id: 1,
                env_id: None,
                actions: &mut actions,
                is_home: true,
            };
            tool.ui(ui, &mut cx);
        });
    let line = "Yellow · 1 node · 2 unassigned";
    let deadline = Instant::now() + Duration::from_secs(10);
    while h.query_all_by_label_contains(line).count() == 0 && Instant::now() < deadline {
        h.step();
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(h.query_all_by_label_contains(line).count(), 1, "{line}");
    assert_eq!(
        h.query_all_by_label_contains(&s.t("nosql-health-locked"))
            .count(),
        1
    );
    // Two lines, one a cluster's: the document store's card has none.
    assert_eq!(h.query_all_by_label_contains(" unassigned").count(), 1);
    // The stopped cluster's card says nothing answered, on its card.
    let stopped = format!("Stopped Search · No health: Nothing answered at 127.0.0.1:{closed}");
    let deadline = Instant::now() + Duration::from_secs(20);
    while h.query_all_by_label_contains(&stopped).count() == 0 && Instant::now() < deadline {
        h.step();
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        h.query_all_by_label_contains(&stopped).count(),
        1,
        "{stopped}"
    );
    assert_eq!(
        h.query_all_by_label_contains(&s.t("nosql-health-refresh"))
            .count(),
        1,
        "Refresh Health in Start Here"
    );
    // Frame after frame of the same showing asks nothing more.
    for _ in 0..5 {
        h.step();
    }
    assert_eq!(HEALTH_ASKED.load(Ordering::SeqCst), 1);
    // Refresh asks again, once.
    h.get_by_label_contains(&s.t("nosql-health-refresh"))
        .click();
    let deadline = Instant::now() + Duration::from_secs(10);
    while HEALTH_ASKED.load(Ordering::SeqCst) < 2 && Instant::now() < deadline {
        h.step();
        std::thread::sleep(Duration::from_millis(20));
    }
    for _ in 0..5 {
        h.step();
    }
    assert_eq!(HEALTH_ASKED.load(Ordering::SeqCst), 2);
}

/// Refresh Cluster Health is listed where it acts - the activity's home
/// tab, the dashboard - and not in a connection's tab, where it would do
/// nothing (review of 2026-12-04).
#[test]
fn refresh_cluster_health_is_listed_only_on_the_dashboard() {
    let dir = tempfile::tempdir().unwrap();
    let boot = boot(dir.path());
    let s = &boot.services;
    let listed = |tool: &dyn Tool| {
        tool.commands()
            .iter()
            .any(|c| c.id == "nosql.health.refresh")
    };
    for home in [false, true] {
        let mut tool = tool_nosql::NoSqlFactory.create(s, None);
        assert!(!listed(&*tool), "not before it is drawn");
        {
            let mut actions = Vec::new();
            let mut h = Harness::builder()
                .with_size(egui::vec2(900.0, 500.0))
                .build_ui(|ui| {
                    let mut cx = ToolContext {
                        services: s,
                        tab_id: 1,
                        env_id: None,
                        actions: &mut actions,
                        is_home: home,
                    };
                    tool.ui(ui, &mut cx);
                });
            h.run();
        }
        assert_eq!(listed(&*tool), home, "home: {home}");
    }
}

/// New Index, Import, New View and New Replication write: a protected environment
/// refuses each before a form or a file dialog opens (FEAT-0207, FEAT-0211,
/// FEAT-0213, FEAT-0214).
#[test]
fn a_protected_environment_refuses_what_writes() {
    let dir = tempfile::tempdir().unwrap();
    let boot = boot(dir.path());
    let s = &boot.services;
    let prod = hs_core::environments::Environment {
        name: "Bench Prod".into(),
        protected: true,
        ..Default::default()
    };
    let mut profile = ConnectionProfile {
        name: "Bench Couch".into(),
        kind: "couchdb".into(),
        environment: Some(prod.id.clone()),
        ..Default::default()
    };
    s.environments.write().upsert(prod).unwrap();
    tool_nosql::profile::NoSqlFields {
        kind: "couchdb".into(),
        host: "127.0.0.1".into(),
        port: 9,
        ..Default::default()
    }
    .write_into(&mut profile.fields);
    let id = profile.id.clone();
    s.connections.write().upsert(profile).unwrap();
    let mut h = open_saved(s, &id);
    h.step();
    for id in [
        "nosql.new_index",
        "nosql.import",
        "nosql.new_view",
        "nosql.new_replication",
    ] {
        let toasts: Vec<String> = command(&mut h, id)
            .into_iter()
            .filter_map(|a| match a {
                Action::Toast { text, .. } => Some(text),
                _ => None,
            })
            .collect();
        assert_eq!(toasts.len(), 1, "{id}: {toasts:?}");
        assert!(toasts[0].contains("Bench Prod is protected"), "{toasts:?}");
    }
}
