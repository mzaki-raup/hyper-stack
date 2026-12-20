//! `hs_core::elastic` against a mock server over a real socket
//! (docs/tools/elk.md §4, §10; FEAT-0167): what the client sends - the
//! method, the path, the Authorization header and the body - and how it
//! reads the answers.
//!
//! The Elasticsearch answers were recorded from the bench's server
//! (Elasticsearch 8.15.3, `bench/README.md`, profile `elk`) on 2026-12-03
//! and trimmed. The OpenSearch answers, the closed index and the older
//! versions are written from the two products' API references: no
//! OpenSearch runs on the bench, so those prove the documented shape, not
//! a server.

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{Seen, run, serve};
use hs_core::elastic::{Elastic, ElasticConfig, Product};
use hs_core::service_auth::Auth;
use hs_core::service_http::Tls;
use serde_json::{Value, json};

const INFO_ES: &str = r#"{
  "name" : "9bdb92ccdf82",
  "cluster_name" : "docker-cluster",
  "cluster_uuid" : "LJhFuxaYRqK2Gyo7BQMVDQ",
  "version" : {
    "number" : "8.15.3",
    "build_flavor" : "default",
    "build_type" : "docker",
    "lucene_version" : "9.11.1",
    "minimum_wire_compatibility_version" : "7.17.0",
    "minimum_index_compatibility_version" : "7.0.0"
  },
  "tagline" : "You Know, for Search"
}"#;

const INFO_OS: &str = r#"{
  "name" : "opensearch-node1",
  "cluster_name" : "opensearch-cluster",
  "version" : {
    "distribution" : "opensearch",
    "number" : "2.11.0",
    "build_type" : "tar",
    "lucene_version" : "9.7.0",
    "minimum_wire_compatibility_version" : "7.10.0",
    "minimum_index_compatibility_version" : "7.0.0"
  },
  "tagline" : "The OpenSearch Project: https://opensearch.org/"
}"#;

const HEALTH: &str = r#"{"cluster_name":"docker-cluster","status":"green","timed_out":false,"number_of_nodes":1,"number_of_data_nodes":1,"active_primary_shards":33,"active_shards":33,"relocating_shards":0,"initializing_shards":0,"unassigned_shards":0,"delayed_unassigned_shards":0,"number_of_pending_tasks":0,"number_of_in_flight_fetch":0,"task_max_waiting_in_queue_millis":0,"active_shards_percent_as_number":100.0}"#;

/// Two rows as recorded, and a closed index as the reference shows one.
const INDICES: &str = r#"[
{"health":"green","status":"open","index":"hs-logs","uuid":"dT-ChXlDTliTGHEGozNVCA","pri":"1","rep":"0","docs.count":"360","docs.deleted":"0","store.size":"49135","pri.store.size":"49135","dataset.size":"49135"},
{"health":"green","status":"open","index":".internal.alerts-default.alerts-default-000001","uuid":"Gf-yqm4mQDiuBwCSqjdQiw","pri":"1","rep":"0","docs.count":"0","docs.deleted":"0","store.size":"249","pri.store.size":"249","dataset.size":"249"},
{"health":null,"status":"close","index":"archive-2025","uuid":"x","pri":"1","rep":"1","docs.count":null,"docs.deleted":null,"store.size":null,"pri.store.size":null}
]"#;

const MAPPING: &str = r#"{"hs-logs":{"mappings":{"properties":{"@timestamp":{"type":"date"},"app":{"type":"keyword"},"host":{"type":"keyword"},"level":{"type":"keyword"},"message":{"type":"text"},"trace_id":{"type":"keyword"}}}}}"#;

const ALIASES: &str = r#"[
{"alias":".kibana_ingest","index":".kibana_ingest_8.15.3_001","filter":"-","routing.index":"-","routing.search":"-","is_write_index":"-"},
{"alias":".alerts-default.alerts-default","index":".internal.alerts-default.alerts-default-000001","filter":"-","routing.index":"-","routing.search":"-","is_write_index":"true"}
]"#;

const SEARCH: &str = r#"{"took":13,"timed_out":false,"_shards":{"total":1,"successful":1,"skipped":0,"failed":0},"hits":{"total":{"value":360,"relation":"eq"},"max_score":null,"hits":[{"_index":"hs-logs","_id":"log-0359","_score":null,"_source":{"@timestamp": "2026-11-06T23:43:42Z", "app": "payments", "level": "INFO", "message": "payment 1011 authorised", "host": "payments-3", "trace_id": "250bc6e7e3aa471c"},"sort":[1794008622000,359]},{"_index":"hs-logs","_id":"log-0358","_score":null,"_source":{"@timestamp": "2026-11-06T23:13:58Z", "app": "payments", "level": "INFO", "message": "payment 1030 captured", "host": "payments-3", "trace_id": "248c6fa65db44741"},"sort":[1794006838000,358]}]}}"#;

const BAD_QUERY: &str = r#"{"error":{"root_cause":[{"type":"query_shard_exception","reason":"Failed to parse query [level:(]","index_uuid":"dT-ChXlDTliTGHEGozNVCA","index":"hs-logs"}],"type":"search_phase_execution_exception","reason":"all shards failed","phase":"query","grouped":true,"failed_shards":[{"shard":0,"index":"hs-logs","node":"fEv-uyKzQemsnz_dYrO43Q","reason":{"type":"query_shard_exception","reason":"Failed to parse query [level:(]","index_uuid":"dT-ChXlDTliTGHEGozNVCA","index":"hs-logs"}}]},"status":400}"#;

const NO_INDEX: &str = r#"{"error":{"root_cause":[{"type":"index_not_found_exception","reason":"no such index [nope-none]","resource.type":"index_or_alias","resource.id":"nope-none","index_uuid":"_na_","index":"nope-none"}],"type":"index_not_found_exception","reason":"no such index [nope-none]","resource.type":"index_or_alias","resource.id":"nope-none","index_uuid":"_na_","index":"nope-none"},"status":404}"#;

const UNAUTHORIZED: &str = r#"{"error":{"root_cause":[{"type":"security_exception","reason":"unable to authenticate user [elastic] for REST request [/]","header":{"WWW-Authenticate":["Basic realm=\"security\", charset=\"UTF-8\"","ApiKey"]}}],"type":"security_exception","reason":"unable to authenticate user [elastic] for REST request [/]","header":{"WWW-Authenticate":["Basic realm=\"security\", charset=\"UTF-8\"","ApiKey"]}},"status":401}"#;

const ILM: &str = r#"{"indices":{"hs-logs":{"index":"hs-logs","managed":false}}}"#;

fn reply(status: u16, body: &str) -> (u16, &'static str, Vec<u8>) {
    (status, "application/json", body.as_bytes().to_vec())
}

fn client(base: &str, auth: Auth) -> Elastic {
    Elastic::new(ElasticConfig {
        url: base.to_string(),
        auth,
        tls: Tls::default(),
        timeout: Duration::from_secs(5),
        index_pattern: String::new(),
    })
    .expect("client")
}

/// What the mock saw, as `METHOD path` lines.
fn asked(seen: &[Seen]) -> Vec<String> {
    seen.iter()
        .map(|r| format!("{} {}", r.method, r.path))
        .collect()
}

#[test]
fn the_cluster_says_what_it_is_and_how_it_is() {
    let mock = serve(Arc::new(|r: &Seen| match r.path.as_str() {
        "/" => reply(200, INFO_ES),
        "/_cluster/health" => reply(200, HEALTH),
        "/_cat/indices?format=json&bytes=b&expand_wildcards=all" => reply(200, INDICES),
        "/hs-logs/_mapping" => reply(200, MAPPING),
        "/_cat/aliases?format=json" => reply(200, ALIASES),
        _ => reply(404, NO_INDEX),
    }));
    let es = client(&mock.base, Auth::None);
    run(async {
        let info = es.info().await.expect("info");
        assert_eq!(info.product, Product::Elasticsearch);
        assert_eq!(info.version, "8.15.3");
        assert_eq!(info.cluster, "docker-cluster");
        // Asked once: the second answer is the first, kept.
        assert_eq!(es.info().await.expect("info again"), info);

        let health = es.health().await.expect("health");
        assert_eq!(health.status, "green");
        assert_eq!((health.nodes, health.data_nodes), (1, 1));
        assert_eq!((health.active_shards, health.unassigned_shards), (33, 0));

        let indices = es.indices().await.expect("indices");
        let names: Vec<&str> = indices.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(
            names,
            [
                ".internal.alerts-default.alerts-default-000001",
                "archive-2025",
                "hs-logs"
            ],
            "by name"
        );
        let logs = &indices[2];
        assert_eq!((logs.docs, logs.size_bytes), (360, 49_135));
        assert_eq!((logs.primaries, logs.replicas), (1, 0));
        assert_eq!(
            (logs.health.as_str(), logs.status.as_str()),
            ("green", "open")
        );
        assert!(indices[0].hidden() && !logs.hidden());
        // A closed index has no health and no counts; it is still listed.
        let closed = &indices[1];
        assert_eq!(
            (closed.health.as_str(), closed.status.as_str()),
            ("", "close")
        );
        assert_eq!((closed.docs, closed.size_bytes), (0, 0));

        let mapping = es.mapping("hs-logs").await.expect("mapping");
        assert_eq!(
            mapping
                .pointer("/hs-logs/mappings/properties/@timestamp/type")
                .and_then(Value::as_str),
            Some("date")
        );

        let aliases = es.aliases().await.expect("aliases");
        assert_eq!(aliases.len(), 2);
        assert_eq!(aliases[0].alias, ".alerts-default.alerts-default");
        assert!(aliases[0].is_write_index && !aliases[1].is_write_index);
        assert!(!aliases[0].filtered);
        assert_eq!(aliases[0].routing_index, "", "a dash is nothing");
    });
    let seen = mock.seen.lock().unwrap();
    // The index list and its `index.hidden` settings are asked together,
    // so their order is the network's; the rest is in the calls' order.
    let mut asked = asked(&seen);
    asked[2..4].sort();
    assert_eq!(
        asked,
        [
            "GET /",
            "GET /_cluster/health",
            "GET /_all/_settings/index.hidden?expand_wildcards=all&flat_settings=true",
            "GET /_cat/indices?format=json&bytes=b&expand_wildcards=all",
            "GET /hs-logs/_mapping",
            "GET /_cat/aliases?format=json",
        ]
    );
}

#[test]
fn a_search_is_posted_as_given_and_read_into_a_page() {
    let mock = serve(Arc::new(|r: &Seen| match r.path.as_str() {
        "/hs-*/_search" => reply(200, SEARCH),
        _ => reply(404, NO_INDEX),
    }));
    let es = client(&mock.base, Auth::None);
    let body = json!({
        "size": 2,
        "sort": [{ "@timestamp": { "order": "desc" } }],
        "query": { "match_all": {} }
    });
    let page = run(es.search("hs-*", &body)).expect("page");
    assert_eq!(page.hits.len(), 2);
    assert_eq!((page.total, page.total_is_lower_bound), (360, false));
    assert_eq!((page.took_ms, page.shards), (13, 1));
    assert_eq!(page.shard_failure, None);
    let newest = &page.hits[0];
    assert_eq!(
        (newest.index.as_str(), newest.id.as_str()),
        ("hs-logs", "log-0359")
    );
    assert_eq!(
        newest.source.get("message").and_then(Value::as_str),
        Some("payment 1011 authorised")
    );
    assert_eq!(newest.sort, vec![json!(1794008622000i64), json!(359)]);
    let seen = mock.seen.lock().unwrap();
    assert_eq!(asked(&seen), ["POST /hs-*/_search"]);
    assert_eq!(seen[0].json(), body, "the body goes as it was given");
    assert!(
        seen[0]
            .headers
            .get("content-type")
            .is_some_and(|c| c.starts_with("application/json"))
    );
}

#[test]
fn elasticsearch_is_asked_in_its_own_spelling() {
    let mock = serve(Arc::new(|r: &Seen| {
        match (r.method.as_str(), r.path.as_str()) {
            ("GET", "/") => reply(200, INFO_ES),
            ("POST", "/hs-logs/_pit?keep_alive=1m") => reply(200, r#"{"id":"es-pit"}"#),
            ("POST", "/_search") => reply(200, SEARCH),
            ("DELETE", "/_pit") => reply(200, r#"{"succeeded":true,"num_freed":1}"#),
            ("GET", "/hs-logs/_ilm/explain") => reply(200, ILM),
            _ => reply(404, NO_INDEX),
        }
    }));
    let es = client(&mock.base, Auth::None);
    run(async {
        let pit = es.open_pit("hs-logs").await.expect("open").expect("a pit");
        assert_eq!(pit, "es-pit");
        let page = es
            .search_pit(&pit, json!({ "size": 2, "search_after": [1, 2] }))
            .await
            .expect("page");
        assert_eq!(page.hits.len(), 2);
        es.close_pit(&pit).await.expect("close");
        let ilm = es.lifecycle("hs-logs").await.expect("lifecycle");
        assert_eq!(
            ilm.and_then(|v| v.pointer("/indices/hs-logs/managed").cloned()),
            Some(json!(false))
        );
        // An index the server explains nothing for is none, not an error.
        assert_eq!(es.lifecycle("nope-none").await.expect("none"), None);
    });
    let seen = mock.seen.lock().unwrap();
    assert_eq!(
        asked(&seen),
        [
            "GET /",
            "POST /hs-logs/_pit?keep_alive=1m",
            "POST /_search",
            "DELETE /_pit",
            "GET /hs-logs/_ilm/explain",
            "GET /nope-none/_ilm/explain",
        ]
    );
    // The page names its point in time, and keeps what the caller sent.
    assert_eq!(
        seen[2].json(),
        json!({ "size": 2, "search_after": [1, 2],
                "pit": { "id": "es-pit", "keep_alive": "1m" } })
    );
    assert_eq!(seen[3].json(), json!({ "id": "es-pit" }));
}

#[test]
fn opensearch_is_told_apart_and_asked_in_its_own_spelling() {
    let mock = serve(Arc::new(|r: &Seen| {
        match (r.method.as_str(), r.path.as_str()) {
            ("GET", "/") => reply(200, INFO_OS),
            ("POST", "/logs-*/_search/point_in_time?keep_alive=1m") => reply(
                200,
                r#"{"pit_id":"os-pit","_shards":{"total":1,"successful":1,"skipped":0,"failed":0},"creation_time":1700000000000}"#,
            ),
            ("POST", "/_search") => reply(200, SEARCH),
            ("DELETE", "/_search/point_in_time") => {
                reply(200, r#"{"pits":[{"successful":true,"pit_id":"os-pit"}]}"#)
            }
            ("GET", "/_plugins/_ism/explain/logs-2026") => reply(
                200,
                r#"{"logs-2026":{"index.plugins.index_state_management.policy_id":"hot-warm"},"total_managed_indices":1}"#,
            ),
            _ => reply(404, NO_INDEX),
        }
    }));
    let es = client(&mock.base, Auth::None);
    run(async {
        let info = es.info().await.expect("info");
        assert_eq!(info.product, Product::OpenSearch);
        assert_eq!(info.describe(), "OpenSearch 2.11.0 · opensearch-cluster");
        let pit = es.open_pit("logs-*").await.expect("open").expect("a pit");
        assert_eq!(pit, "os-pit");
        es.search_pit(&pit, json!({ "size": 1 }))
            .await
            .expect("page");
        es.close_pit(&pit).await.expect("close");
        assert!(es.lifecycle("logs-2026").await.expect("ism").is_some());
    });
    let seen = mock.seen.lock().unwrap();
    assert_eq!(
        asked(&seen),
        [
            "GET /",
            "POST /logs-*/_search/point_in_time?keep_alive=1m",
            "POST /_search",
            "DELETE /_search/point_in_time",
            "GET /_plugins/_ism/explain/logs-2026",
        ]
    );
    assert_eq!(
        seen[2].json().pointer("/pit/id").and_then(Value::as_str),
        Some("os-pit")
    );
    assert_eq!(seen[3].json(), json!({ "pit_id": ["os-pit"] }));
}

/// Elasticsearch before 7.10 and OpenSearch before 2.4 have no point in
/// time: the client says so without asking for one.
#[test]
fn a_server_without_a_point_in_time_is_not_asked_for_one() {
    for (number, distribution) in [("7.9.3", None), ("1.3.14", Some("opensearch"))] {
        let mut version = json!({ "number": number });
        if let Some(d) = distribution {
            version["distribution"] = json!(d);
        }
        let info = json!({ "cluster_name": "old", "version": version }).to_string();
        let mock = serve(Arc::new(move |r: &Seen| match r.path.as_str() {
            "/" => reply(200, &info),
            _ => reply(405, r#"{"error":"Incorrect HTTP method","status":405}"#),
        }));
        let es = client(&mock.base, Auth::None);
        assert_eq!(
            run(es.open_pit("logs-*")).expect("no pit"),
            None,
            "{number}"
        );
        assert_eq!(asked(&mock.seen.lock().unwrap()), ["GET /"], "{number}");
    }
}

/// A version that should have a point in time and a server that refuses
/// to open one - a build without the API behind a 7.10 number, a proxy
/// that does not pass it: the client says there is none, and the caller
/// pages by time. The 405 is the sentence Elasticsearch gives a path it
/// has no handler for, written from its reference; the 400 and the 404
/// are a gateway's.
#[test]
fn a_refused_point_in_time_is_none_not_a_failure() {
    for (status, body) in [
        (
            405,
            r#"{"error":"Incorrect HTTP method for uri [/logs-*/_pit?keep_alive=1m] and method [POST], allowed: [GET, PUT, HEAD, DELETE]","status":405}"#,
        ),
        (
            400,
            r#"{"error":{"root_cause":[{"type":"illegal_argument_exception","reason":"request [/logs-*/_pit] contains unrecognized parameter: [keep_alive]"}],"type":"illegal_argument_exception","reason":"request [/logs-*/_pit] contains unrecognized parameter: [keep_alive]"},"status":400}"#,
        ),
        (404, r#"{"message":"no such route"}"#),
    ] {
        let mock = serve(Arc::new(move |r: &Seen| match r.path.as_str() {
            "/" => reply(200, INFO_ES),
            _ => reply(status, body),
        }));
        let es = client(&mock.base, Auth::None);
        assert_eq!(
            run(es.open_pit("logs-*")).expect("no pit"),
            None,
            "{status}"
        );
        assert_eq!(
            asked(&mock.seen.lock().unwrap()),
            ["GET /", "POST /logs-*/_pit?keep_alive=1m"],
            "{status}"
        );
    }
    // A refused credential is still a failure: there is nothing to page.
    let mock = serve(Arc::new(|r: &Seen| match r.path.as_str() {
        "/" => reply(200, INFO_ES),
        _ => reply(401, UNAUTHORIZED),
    }));
    let es = client(&mock.base, Auth::None);
    assert!(run(es.open_pit("logs-*")).is_err());
}

/// A point in time can be opened and closed in a named spelling without
/// `GET /`: a key that may search an index may not read the cluster's
/// root. The spelling the server does not have answers none.
#[test]
fn a_point_in_time_is_opened_in_a_named_spelling_without_asking_the_root() {
    use hs_core::elastic::PitApi;
    let mock = serve(Arc::new(|r: &Seen| {
        match (r.method.as_str(), r.path.as_str()) {
            // A key without the cluster's `monitor` privilege.
            (_, "/") => reply(403, UNAUTHORIZED),
            ("POST", "/hs-logs/_search/point_in_time?keep_alive=1m") => {
                reply(200, r#"{"pit_id":"os-pit"}"#)
            }
            ("DELETE", "/_search/point_in_time") => reply(200, r#"{"pits":[]}"#),
            _ => reply(
                405,
                r#"{"error":"Incorrect HTTP method for uri [/hs-logs/_pit?keep_alive=1m] and method [POST], allowed: [GET, PUT, HEAD, DELETE]","status":405}"#,
            ),
        }
    }));
    let es = client(&mock.base, Auth::None);
    run(async {
        assert_eq!(
            es.open_pit_as(PitApi::Elasticsearch, "hs-logs").await,
            Ok(None)
        );
        let pit = es.open_pit_as(PitApi::OpenSearch, "hs-logs").await;
        assert_eq!(pit, Ok(Some("os-pit".to_string())));
        es.close_pit_as(PitApi::OpenSearch, "os-pit")
            .await
            .expect("close");
    });
    assert_eq!(
        asked(&mock.seen.lock().unwrap()),
        [
            "POST /hs-logs/_pit?keep_alive=1m",
            "POST /hs-logs/_search/point_in_time?keep_alive=1m",
            "DELETE /_search/point_in_time",
        ],
        "the root is never asked"
    );
}

/// An index pattern is checked before it is put in a path: `..` would
/// leave a base that has a path of its own, and a slash would reach
/// another endpoint. What is refused is never sent.
#[test]
fn an_index_that_would_leave_its_path_is_refused_unsent() {
    let mock = serve(Arc::new(|_: &Seen| reply(200, SEARCH)));
    // A cluster behind a gateway, below a path.
    let es = client(&format!("{}/es", mock.base), Auth::None);
    for bad in [
        "",
        "  ",
        ".",
        "..",
        "logs-*,..",
        "logs-*,,app-*",
        "../_cluster/settings",
        "a/b",
        "a\\b",
        "a b",
        "a?pretty",
        "a#b",
        "a\u{7}b",
        "<logs-{now/d}>",
    ] {
        let e = run(es.search(bad, &json!({}))).unwrap_err();
        assert!(e.starts_with("the index pattern"), "{bad:?}: {e}");
        assert!(run(es.mapping(bad)).is_err(), "{bad:?}");
    }
    assert!(
        mock.seen.lock().unwrap().is_empty(),
        "nothing refused was sent"
    );
    for good in [
        "hs-logs",
        "logs-*,app-*",
        ".kibana",
        "-logs-old",
        "logs-2026.12.03",
    ] {
        run(es.search(good, &json!({}))).unwrap_or_else(|e| panic!("{good}: {e}"));
    }
    assert_eq!(
        asked(&mock.seen.lock().unwrap()),
        [
            "POST /es/hs-logs/_search",
            "POST /es/logs-*,app-*/_search",
            "POST /es/.kibana/_search",
            "POST /es/-logs-old/_search",
            "POST /es/logs-2026.12.03/_search",
        ]
    );
}

#[test]
fn a_refusal_is_the_servers_own_sentence() {
    let mock = serve(Arc::new(|r: &Seen| match r.path.as_str() {
        "/hs-logs/_search" => reply(400, BAD_QUERY),
        "/nope-none/_search" => reply(404, NO_INDEX),
        "/_cluster/health" => reply(401, UNAUTHORIZED),
        // A proxy's page, not the cluster's answer.
        "/_cat/aliases?format=json" => (502, "text/html", b"<html>Bad Gateway</html>".to_vec()),
        // Something that answers JSON at the root but is no cluster.
        "/" => reply(200, r#"{"service":"something else"}"#),
        _ => reply(404, "{}"),
    }));
    let es = client(
        &mock.base,
        Auth::Password {
            user: "elastic".into(),
            password: "wrong-pw-5c1e".into(),
        },
    );
    run(async {
        let body = json!({ "query": { "query_string": { "query": "level:(" } } });
        assert_eq!(
            es.search("hs-logs", &body).await.unwrap_err(),
            "Failed to parse query [level:(] (query_shard_exception)"
        );
        assert_eq!(
            es.search("nope-none", &json!({})).await.unwrap_err(),
            "no such index [nope-none] (index_not_found_exception)"
        );
        let refused = es.health().await.unwrap_err();
        assert_eq!(
            refused,
            "unable to authenticate user [elastic] for REST request [/] (security_exception)"
        );
        assert!(!refused.contains("wrong-pw-5c1e"));
        assert_eq!(es.aliases().await.unwrap_err(), "the server answered 502");
        let other = es.info().await.unwrap_err();
        assert!(other.starts_with("this address answered"), "{other}");
    });
}

/// Each credential kind on the wire, and the secret nowhere else: not in
/// an address, not in a body, not in the sentence of a refusal.
#[test]
fn each_credential_kind_rides_the_authorization_header() {
    let secret = "s3cr3t-9d41";
    let cases = [
        (Auth::None, None),
        (
            Auth::Password {
                user: "elastic".into(),
                password: secret.into(),
            },
            // elastic:s3cr3t-9d41
            Some("Basic ZWxhc3RpYzpzM2NyM3QtOWQ0MQ==".to_string()),
        ),
        (
            Auth::Token {
                user: "ignored".into(),
                token: secret.into(),
            },
            Some(format!("Bearer {secret}")),
        ),
        (
            // Whatever header the profile holds, the key goes in
            // Authorization with its scheme word.
            Auth::ApiKey {
                header: "X-Api-Key".into(),
                key: secret.into(),
            },
            Some(format!("ApiKey {secret}")),
        ),
    ];
    for (auth, expected) in cases {
        let mock = serve(Arc::new(|r: &Seen| match r.path.as_str() {
            "/" => reply(200, INFO_ES),
            "/hs-logs/_search" => reply(200, SEARCH),
            _ => reply(401, UNAUTHORIZED),
        }));
        let es = client(&mock.base, auth.clone());
        let refusal = run(async {
            es.info().await.expect("info");
            es.search("hs-logs", &json!({ "size": 1 }))
                .await
                .expect("page");
            es.health().await.unwrap_err()
        });
        assert!(!refusal.contains(secret), "{auth:?}: {refusal}");
        let seen = mock.seen.lock().unwrap();
        assert_eq!(seen.len(), 3);
        for r in seen.iter() {
            assert_eq!(
                r.headers.get("authorization").cloned(),
                expected,
                "{auth:?} on {} {}",
                r.method,
                r.path
            );
            assert!(!r.headers.contains_key("x-api-key"), "{auth:?}");
            assert!(!r.path.contains(secret), "{auth:?}: {}", r.path);
            assert!(
                !String::from_utf8_lossy(&r.body).contains(secret),
                "{auth:?}"
            );
        }
    }
}

#[test]
fn a_cluster_that_is_not_there_is_named() {
    // A port held by a socket that does not listen, so nothing answers and
    // no other test is given it (BUG-0159); port 9 is open on a machine
    // that runs Windows' Simple TCP/IP Services (BUG-0150).
    let held = socket2::Socket::new(
        socket2::Domain::IPV4,
        socket2::Type::STREAM,
        Some(socket2::Protocol::TCP),
    )
    .expect("a socket");
    held.bind(&std::net::SocketAddr::from(([127, 0, 0, 1], 0)).into())
        .expect("bound");
    let port = held
        .local_addr()
        .ok()
        .and_then(|a| a.as_socket())
        .expect("its address")
        .port();
    let es = client(&format!("http://127.0.0.1:{port}"), Auth::None);
    assert_eq!(
        run(es.info()).unwrap_err(),
        format!(
            "nothing answered at 127.0.0.1:{port}: is the server running, and is the URL right?"
        )
    );
}

/// Data streams are read where the server has them; a server without the
/// API has none rather than an error, and a refusal is still a sentence.
#[test]
fn data_streams_are_read_where_the_server_has_them() {
    let mock = serve(Arc::new(|r: &Seen| match r.path.as_str() {
        "/_data_stream" => reply(
            200,
            r#"{"data_streams":[{"name":"logs-web","status":"GREEN","indices":[{"index_name":".ds-logs-web-2026.11.27-000001"}]}]}"#,
        ),
        _ => reply(404, NO_INDEX),
    }));
    let streams = run(client(&mock.base, Auth::None).data_streams()).expect("streams");
    assert_eq!(streams.len(), 1);
    assert_eq!(
        (
            streams[0].name.as_str(),
            streams[0].health.as_str(),
            streams[0].backing
        ),
        ("logs-web", "green", 1)
    );
    assert_eq!(asked(&mock.seen.lock().unwrap()), ["GET /_data_stream"]);

    // The bench's own answer: it has none.
    let none = serve(Arc::new(|_: &Seen| reply(200, r#"{"data_streams":[]}"#)));
    assert!(
        run(client(&none.base, Auth::None).data_streams())
            .expect("none")
            .is_empty()
    );

    // A server with no such API.
    let old = serve(Arc::new(|_: &Seen| {
        reply(405, r#"{"error":"Incorrect HTTP method","status":405}"#)
    }));
    assert!(
        run(client(&old.base, Auth::None).data_streams())
            .expect("no API")
            .is_empty()
    );

    let refused = serve(Arc::new(|_: &Seen| reply(401, UNAUTHORIZED)));
    assert_eq!(
        run(client(&refused.base, Auth::None).data_streams()).unwrap_err(),
        "unable to authenticate user [elastic] for REST request [/] (security_exception)"
    );
}

/// The index settings' `index.hidden` as the bench answers it (only the
/// indices that set it), with an index made hidden whose name has no dot.
const HIDDEN: &str = r#"{".internal.alerts-default.alerts-default-000001":{"settings":{"index.hidden":"true"}},"top_queries-2026.12.04":{"settings":{"index.hidden":"true"}},"archive-2025":{"settings":{"index.hidden":false}}}"#;

/// An index is hidden when its name starts with a dot or the server says
/// so (`index.hidden`): `expand_wildcards=all` lists both kinds. Where the
/// settings may not be read, the dot alone decides.
#[test]
fn an_index_the_server_hides_is_hidden_whatever_its_name() {
    const WITH_HIDDEN: &str = r#"[
{"health":"green","status":"open","index":"hs-logs","pri":"1","rep":"0","docs.count":"360","docs.deleted":"0","store.size":"49135"},
{"health":"green","status":"open","index":"top_queries-2026.12.04","pri":"1","rep":"0","docs.count":"3","docs.deleted":"0","store.size":"900"},
{"health":"green","status":"open","index":".internal.alerts-default.alerts-default-000001","pri":"1","rep":"0","docs.count":"0","docs.deleted":"0","store.size":"249"}
]"#;
    let mock = serve(Arc::new(|r: &Seen| match r.path.as_str() {
        "/_cat/indices?format=json&bytes=b&expand_wildcards=all" => reply(200, WITH_HIDDEN),
        "/_all/_settings/index.hidden?expand_wildcards=all&flat_settings=true" => {
            reply(200, HIDDEN)
        }
        _ => reply(404, NO_INDEX),
    }));
    let indices = run(client(&mock.base, Auth::None).indices()).expect("indices");
    let hidden: Vec<(&str, bool)> = indices
        .iter()
        .map(|i| (i.name.as_str(), i.hidden()))
        .collect();
    assert_eq!(
        hidden,
        [
            (".internal.alerts-default.alerts-default-000001", true),
            ("hs-logs", false),
            ("top_queries-2026.12.04", true),
        ]
    );
    // The settings are refused (a key without `view_index_metadata`):
    // the dot decides, and the list is still read.
    let refusing = serve(Arc::new(|r: &Seen| match r.path.as_str() {
        "/_cat/indices?format=json&bytes=b&expand_wildcards=all" => reply(200, WITH_HIDDEN),
        _ => reply(403, UNAUTHORIZED),
    }));
    let indices = run(client(&refusing.base, Auth::None).indices()).expect("indices");
    assert_eq!(indices.iter().filter(|i| i.hidden()).count(), 1);
}
