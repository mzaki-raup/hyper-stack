//! The Search tab's session against a real cluster (docs/tools/elk.md §6;
//! FEAT-0169). It skips itself without `HS_ELASTIC`:
//!
//! ```text
//! HS_ELASTIC=http://<host>:9200|elastic|<password> cargo test -p tool-nosql --test search_live
//! ```
//!
//! The server is the bench's (`bench/README.md`, profile `elk`:
//! Elasticsearch 8.15.3 with the seeded indices `hs-logs` 360,
//! `hs-orders` 60 and `hs-products` 24). It reads only.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use hs_core::elastic::{ElasticConfig, Product};
use hs_core::service_auth::Auth;
use hs_core::service_http::Tls;
use serde_json::{Value, json};
use tool_nosql::search::{self, RunState, Session};

/// `url|user|password`, or nothing to test against.
fn bench() -> Option<Arc<Session>> {
    let spec = std::env::var("HS_ELASTIC").ok()?;
    let mut parts = spec.splitn(3, '|');
    let (url, user, password) = (parts.next()?, parts.next()?, parts.next()?);
    Some(Session::new(ElasticConfig {
        url: url.trim_end_matches('/').to_string(),
        auth: Auth::Password {
            user: user.to_string(),
            password: password.to_string(),
        },
        tls: Tls::default(),
        timeout: Duration::from_secs(30),
        index_pattern: String::new(),
    }))
}

fn run<F: std::future::Future>(f: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime")
        .block_on(f)
}

/// One search, and its answer.
fn find(session: &Session, index: &str, body: Value) -> Arc<search::Answer> {
    let no = session.begin_run(false);
    run(session.run(no, index.to_string(), body, false)).expect("the search");
    session.read(|s| s.answer.clone()).expect("an answer")
}

/// The next page of the answer on screen, added to it.
fn more(session: &Session) -> Arc<search::Answer> {
    let answer = session.read(|s| s.answer.clone()).expect("an answer");
    let last_sort = answer
        .last_hit()
        .map(|h| h.sort.clone())
        .unwrap_or_default();
    let next = search::next_body(&answer.body, answer.len(), &last_sort).expect("a next page");
    let no = session.begin_run(true);
    run(session.run(no, answer.index.clone(), next, true)).expect("the next page");
    session.read(|s| s.answer.clone()).expect("an answer")
}

#[test]
fn the_bench_cluster_fills_the_overview_and_the_views() {
    let Some(session) = bench() else {
        return;
    };
    let generation = session.cluster_loading();
    run(session.load_cluster(generation));
    session.read(|s| {
        let info = s.info.ready().expect("info");
        assert_eq!(info.product, Product::Elasticsearch);
        assert!(!s.health.ready().expect("health").status.is_empty());
        let indices = s.indices.ready().expect("indices");
        let shown = search::shown_indices(indices, false, "hs-");
        let rows: Vec<Vec<String>> = shown
            .iter()
            .map(|i| search::index_row(i, ("Open", "Closed")))
            .collect();
        let figures = |name: &str| -> (String, String) {
            let row = rows
                .iter()
                .find(|r| r[2] == name)
                .unwrap_or_else(|| panic!("{name}"));
            (row[1].clone(), row[3].clone())
        };
        assert_eq!(figures("hs-logs"), ("Open".to_string(), "360".to_string()));
        // 60 orders; the index's own count has each nested item as well.
        assert_eq!(figures("hs-orders").1, "185");
        assert_eq!(figures("hs-products").1, "24");
        // The server's own indices are there once Show Hidden asks.
        assert!(search::shown_indices(indices, true, "").len() > rows.len());
        assert!(
            search::shown_indices(indices, false, "")
                .iter()
                .all(|i| !i.hidden())
        );
        s.aliases.ready().expect("aliases");
        s.streams.ready().expect("data streams");
    });

    // The mapping: a nested field's children are rows of their own.
    assert!(session.want_mapping("hs-orders"));
    run(session.load_mapping("hs-orders".into()));
    let fields = session.read(|s| search::field_rows(s.mapping.1.ready().expect("the mapping")));
    let ty = |path: &str| {
        fields
            .iter()
            .find(|f| f.path == path)
            .map(|f| f.ty.as_str())
    };
    assert_eq!(ty("items"), Some("nested"));
    assert_eq!(ty("items.sku"), Some("keyword"));
    assert_eq!(ty("total"), Some("double"));
    // A pattern's mapping names each index it matched.
    assert!(session.want_mapping("hs-*"));
    run(session.load_mapping("hs-*".into()));
    let indices: HashSet<String> = session.read(|s| {
        search::field_rows(s.mapping.1.ready().expect("the mappings"))
            .into_iter()
            .map(|f| f.index)
            .collect()
    });
    assert_eq!(indices.len(), 3, "{indices:?}");

    // The lifecycle: the bench manages none of its indices.
    assert!(session.want_lifecycle("hs-orders"));
    run(session.load_lifecycle("hs-orders".into()));
    session.read(|s| {
        let explained = s
            .lifecycle
            .1
            .ready()
            .expect("read")
            .clone()
            .expect("explained");
        let rows = search::lifecycle_rows(Product::Elasticsearch, &explained);
        assert_eq!(rows.len(), 1);
        assert_eq!(
            (rows[0].index.as_str(), rows[0].managed),
            ("hs-orders", false)
        );
    });
}

#[test]
fn the_bench_orders_are_searched_paged_and_aggregated() {
    let Some(session) = bench() else {
        return;
    };
    // A `match` query, as the quick bar writes it, and a page after it.
    let body: Value =
        serde_json::from_str(&search::quick_body(r#"{"match": {"status": "paid"}}"#, 5).unwrap())
            .unwrap();
    let first = find(&session, "hs-orders", body);
    assert_eq!(first.len(), 5);
    assert!(
        first.total > 5 && !first.total_is_lower_bound,
        "{}",
        first.total
    );
    assert!(first.has_more());
    assert!(first.hits().all(|h| h.source["status"] == "paid"));
    let table = search::hit_table(&first.hits().cloned().collect::<Vec<_>>());
    assert_eq!(&table.columns[..2], ["_id", "_score"]);
    assert!(table.columns.contains(&"customer".to_string()));
    let second = more(&session);
    assert_eq!(second.len(), 10);
    let ids: HashSet<&str> = second.hits().map(|h| h.id.as_str()).collect();
    assert_eq!(ids.len(), 10, "no hit twice");

    // The same in Lucene: the same total.
    let lucene: Value =
        serde_json::from_str(&search::quick_body("status:paid", 1).unwrap()).unwrap();
    assert_eq!(find(&session, "hs-orders", lucene).total, first.total);

    // Sorted: every order once, in order, by `search_after`.
    let sorted = json!({ "size": 25, "sort": [{ "order_id": "asc" }] });
    let mut answer = find(&session, "hs-orders", sorted);
    assert_eq!(answer.total, 60);
    let mut pages = 1;
    while answer.has_more() {
        answer = more(&session);
        pages += 1;
        assert!(pages <= 4, "the paging does not end");
    }
    assert_eq!(pages, 3);
    let order_ids: Vec<i64> = answer
        .hits()
        .map(|h| h.source["order_id"].as_i64().expect("an order id"))
        .collect();
    assert_eq!(order_ids.len(), 60);
    assert!(
        order_ids.windows(2).all(|w| w[0] < w[1]),
        "in order, none twice"
    );

    // An aggregation: the buckets count every order.
    let aggregated = json!({ "size": 0,
        "aggs": { "by_status": { "terms": { "field": "status" } } } });
    let answer = find(&session, "hs-orders", aggregated);
    let counted: u64 = answer.aggregations["by_status"]["buckets"]
        .as_array()
        .expect("buckets")
        .iter()
        .map(|b| b["doc_count"].as_u64().unwrap_or(0))
        .sum();
    assert_eq!(counted, 60);
    assert!(
        search::outline_of(&answer.aggregations)
            .iter()
            .any(|r| r.key == "doc_count")
    );
    assert!(
        !answer.has_more(),
        "a body that asks for no hits has no next page"
    );

    // A pattern over the three seeded indices says which index a hit is of.
    let all = find(
        &session,
        "hs-*",
        json!({ "size": 200, "sort": [{ "_index": "desc" }] }),
    );
    assert_eq!(
        search::hit_table(&all.hits().cloned().collect::<Vec<_>>()).columns[2],
        "_index"
    );

    // A refusal is the server's own sentence.
    let no = session.begin_run(false);
    let bad = json!({ "query": { "query_string": { "query": "status:(" } } });
    run(session.run(no, "hs-orders".into(), bad, false)).unwrap_err();
    session.read(|s| match &s.run {
        RunState::Failed(why) => assert!(why.contains("Failed to parse query"), "{why}"),
        other => panic!("{other:?}"),
    });
}
