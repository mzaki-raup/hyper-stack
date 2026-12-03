//! `hs_core::elastic` against a real cluster (docs/tools/elk.md §10;
//! FEAT-0167). It skips itself without `HS_ELASTIC`:
//!
//! ```text
//! HS_ELASTIC=http://<host>:9200|elastic|<password> cargo test -p hs-core --test elastic_live
//! ```
//!
//! The server is the bench's (`bench/README.md`, profile `elk`:
//! Elasticsearch 8.15.3 with the seeded indices `hs-logs` 360,
//! `hs-orders` 60 and `hs-products` 24). With `HS_ELASTIC_API_KEY` set to
//! the seed's read-only key (`bench/.state/elastic-api-key`) the same
//! reads are made with it, which is the one proof that a real server
//! takes `Authorization: ApiKey`.

use std::time::Duration;

use hs_core::elastic::{Elastic, ElasticConfig, Product};
use hs_core::service_auth::Auth;
use hs_core::service_http::Tls;
use serde_json::{Value, json};

fn client(url: &str, auth: Auth) -> Elastic {
    Elastic::new(ElasticConfig {
        url: url.trim_end_matches('/').to_string(),
        auth,
        tls: Tls::default(),
        timeout: Duration::from_secs(30),
        index_pattern: String::new(),
    })
    .expect("client")
}

/// `url|user|password`, or nothing to test against.
fn bench() -> Option<(String, String, String)> {
    let spec = std::env::var("HS_ELASTIC").ok()?;
    let mut parts = spec.splitn(3, '|');
    Some((
        parts.next()?.to_string(),
        parts.next()?.to_string(),
        parts.next()?.to_string(),
    ))
}

fn run<F: std::future::Future>(f: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime")
        .block_on(f)
}

#[test]
fn the_bench_cluster_is_read_with_a_password() {
    let Some((url, user, password)) = bench() else {
        return;
    };
    let es = client(
        &url,
        Auth::Password {
            user,
            password: password.clone(),
        },
    );
    run(async {
        let info = es.info().await.expect("info");
        assert_eq!(info.product, Product::Elasticsearch);
        assert!(info.numbers() >= [7, 10, 0], "{info:?}");
        assert!(!info.cluster.is_empty());

        let health = es.health().await.expect("health");
        assert!(
            matches!(health.status.as_str(), "green" | "yellow"),
            "{health:?}"
        );
        assert!(health.nodes >= 1);

        let indices = es.indices().await.expect("indices");
        let docs = |name: &str| indices.iter().find(|i| i.name == name).map(|i| i.docs);
        assert_eq!(docs("hs-logs"), Some(360));
        assert_eq!(docs("hs-products"), Some(24));
        // `_cat/indices` counts what Lucene holds, and each nested item of
        // an order is a document of its own there: 60 orders read as 185.
        assert!(docs("hs-orders") > Some(60), "{:?}", docs("hs-orders"));
        let orders = es
            .search("hs-orders", &json!({ "size": 0, "track_total_hits": true }))
            .await
            .expect("orders");
        assert_eq!(orders.total, 60, "a search counts the orders themselves");
        assert!(indices.iter().any(|i| i.hidden()), "the server's own");

        let mapping = es.mapping("hs-logs").await.expect("mapping");
        assert_eq!(
            mapping
                .pointer("/hs-logs/mappings/properties/@timestamp/type")
                .and_then(Value::as_str),
            Some("date")
        );
        es.aliases().await.expect("aliases");
        assert!(es.lifecycle("hs-logs").await.expect("lifecycle").is_some());

        // A page, newest first, and the one after it inside a point in
        // time: no hit twice, and every later one older.
        let pit = es.open_pit("hs-logs").await.expect("open").expect("a pit");
        let sort = json!([{ "@timestamp": { "order": "desc" } }, { "_shard_doc": "desc" }]);
        let first = es
            .search_pit(&pit, json!({ "size": 100, "sort": sort }))
            .await
            .expect("first page");
        assert_eq!(first.hits.len(), 100);
        assert_eq!(first.total, 360);
        let after = first.hits[99].sort.clone();
        let second = es
            .search_pit(
                first.pit_id.as_deref().unwrap_or(&pit),
                json!({ "size": 100, "sort": sort, "search_after": after }),
            )
            .await
            .expect("second page");
        assert_eq!(second.hits.len(), 100);
        assert!(
            second
                .hits
                .iter()
                .all(|h| first.hits.iter().all(|f| f.id != h.id))
        );
        assert!(second.hits[0].sort[0].as_i64() <= first.hits[99].sort[0].as_i64());
        es.close_pit(second.pit_id.as_deref().unwrap_or(&pit))
            .await
            .expect("close");

        // The server's own sentences.
        let bad = es
            .search(
                "hs-logs",
                &json!({ "query": { "query_string": { "query": "level:(" } } }),
            )
            .await
            .unwrap_err();
        assert!(bad.starts_with("Failed to parse query"), "{bad}");
        let missing = es.search("hs-nope-none", &json!({})).await.unwrap_err();
        assert!(missing.starts_with("no such index"), "{missing}");
        // A pattern that matches nothing is not a refusal: no shard answers.
        let nothing = es.search("hs-nope-*", &json!({})).await.expect("empty");
        assert_eq!((nothing.shards, nothing.hits.len()), (0, 0));
    });

    // A wrong password is refused in words, and they do not repeat it.
    let wrong = "not-the-password-31f0";
    let refused = run(client(
        &url,
        Auth::Password {
            user: "elastic".into(),
            password: wrong.into(),
        },
    )
    .info())
    .unwrap_err();
    assert!(refused.contains("unable to authenticate"), "{refused}");
    assert!(!refused.contains(wrong) && !refused.contains(&password));
}

#[test]
fn the_bench_cluster_takes_an_api_key() {
    let (Some((url, _, _)), Ok(key)) = (bench(), std::env::var("HS_ELASTIC_API_KEY")) else {
        return;
    };
    let es = client(
        &url,
        Auth::ApiKey {
            header: String::new(),
            key: key.trim().to_string(),
        },
    );
    run(async {
        assert_eq!(
            es.info().await.expect("info").product,
            Product::Elasticsearch
        );
        let page = es
            .search("hs-logs", &json!({ "size": 1, "track_total_hits": true }))
            .await
            .expect("page");
        assert_eq!(page.total, 360);
    });
    // A key the server does not know is refused in words.
    let refused = run(client(
        &url,
        Auth::ApiKey {
            header: String::new(),
            key: "bm90LWEta2V5".into(),
        },
    )
    .info())
    .unwrap_err();
    assert!(refused.contains("unable to authenticate"), "{refused}");
}

/// Kibana beside the bench cluster (FEAT-0170): its saved objects read
/// with the cluster's password, the data view the seed made found by its
/// pattern, the seed's API key taken, and a wrong password refused in
/// words. Skips itself without `HS_KIBANA` (`http://<host>:5601`).
#[test]
fn the_bench_kibana_lists_its_saved_objects() {
    use hs_core::elastic::kibana::{DiscoverTime, Kibana, KibanaConfig, SavedKind, discover_for};
    let (Some((_, user, password)), Ok(base)) = (bench(), std::env::var("HS_KIBANA")) else {
        return;
    };
    let kibana = |auth: Auth| {
        Kibana::new(KibanaConfig {
            url: base.trim_end_matches('/').to_string(),
            auth,
            tls: Tls::default(),
            timeout: Duration::from_secs(30),
        })
        .expect("client")
    };
    let saved = run(kibana(Auth::Password {
        user: user.clone(),
        password: password.clone(),
    })
    .saved_objects())
    .expect("saved objects");
    let view = saved
        .objects
        .iter()
        .find(|o| o.kind == SavedKind::DataView && o.title == "HyperStack logs")
        .expect("the seed's data view");
    assert_eq!(view.pattern, "hs-logs");
    let (url, picked) = discover_for(
        &base,
        &saved.objects,
        "hs-logs",
        "level:ERROR",
        DiscoverTime::Since(0),
    )
    .expect("an address");
    assert_eq!(picked.map(|o| o.id.as_str()), Some(view.id.as_str()));
    assert!(url.contains(&view.id), "{url}");
    assert!(!url.contains(&password), "{url}");
    // Kibana takes the API key in Elasticsearch's own scheme. The seed's
    // key reads indices only and holds no Kibana privilege, so Kibana
    // answers with no saved object rather than a refusal.
    if let Ok(key) = std::env::var("HS_ELASTIC_API_KEY") {
        let by_key = run(kibana(Auth::ApiKey {
            header: String::new(),
            key: key.trim().to_string(),
        })
        .saved_objects())
        .expect("taken");
        assert!(by_key.objects.is_empty(), "{:?}", by_key.objects);
    }
    let wrong = "not-the-password-8c1d";
    let refused = run(kibana(Auth::Password {
        user,
        password: wrong.into(),
    })
    .saved_objects())
    .unwrap_err();
    assert_eq!(refused, "Kibana refused this connection's credential (401)");
}
