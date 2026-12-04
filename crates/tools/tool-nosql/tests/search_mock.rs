//! The Search tab's session against a mock cluster over a real socket
//! (docs/tools/elk.md §6): what it reads into its slots, where a search
//! body is sent, how the next page is asked for, and what becomes of a
//! read that answers after the tab moved on.
//!
//! The Elasticsearch answers were recorded from the bench's 8.15.3
//! (`hs-orders`, `hs-logs`); nothing here needs a server.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use hs_core::elastic::kibana::KibanaConfig;
use hs_core::elastic::{ElasticConfig, Product};
use hs_core::service_auth::Auth;
use hs_core::service_http::Tls;
use serde_json::{Value, json};
use tool_nosql::runner::Load;
use tool_nosql::search::{self, KibanaSetup, RunState, Session};

/// One request as the mock saw it.
#[derive(Debug, Clone)]
struct Seen {
    method: String,
    path: String,
    body: Vec<u8>,
}

impl Seen {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }
}

type Handler = Arc<dyn Fn(&Seen) -> (u16, String) + Send + Sync>;

struct Mock {
    base: String,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl Mock {
    /// What was asked, as `METHOD path` lines in the order it arrived.
    fn asked(&self) -> Vec<String> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .map(|r| format!("{} {}", r.method, r.path))
            .collect()
    }
}

/// A blocking HTTP/1.1 server on a std thread: enough for JSON answers.
fn serve(handler: Handler) -> Mock {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let seen: Arc<Mutex<Vec<Seen>>> = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { break };
            let (handler, log) = (handler.clone(), log.clone());
            thread::spawn(move || handle(stream, handler, log));
        }
    });
    Mock { base, seen }
}

fn handle(mut stream: TcpStream, handler: Handler, log: Arc<Mutex<Vec<Seen>>>) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        let mut parts = line.split_whitespace();
        let method = parts.next().unwrap_or("").to_string();
        let path = parts.next().unwrap_or("").to_string();
        let mut headers = HashMap::new();
        loop {
            let mut h = String::new();
            if reader.read_line(&mut h).unwrap_or(0) == 0 {
                return;
            }
            let h = h.trim_end();
            if h.is_empty() {
                break;
            }
            if let Some((k, v)) = h.split_once(':') {
                headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
            }
        }
        let len: usize = headers
            .get("content-length")
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        let mut body = vec![0u8; len];
        if len > 0 && reader.read_exact(&mut body).is_err() {
            return;
        }
        let seen = Seen { method, path, body };
        log.lock().unwrap().push(seen.clone());
        let (status, out) = handler(&seen);
        let head = format!(
            "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n",
            out.len()
        );
        // The client may be gone by now: a read the tab gave up.
        if stream.write_all(head.as_bytes()).is_err() || stream.write_all(out.as_bytes()).is_err() {
            return;
        }
        let _ = stream.flush();
    }
}

fn connect(base: &str) -> Arc<Session> {
    Session::new(ElasticConfig {
        url: base.to_string(),
        auth: Auth::None,
        tls: Tls::default(),
        timeout: Duration::from_secs(5),
        index_pattern: String::new(),
    })
}

fn run<F: std::future::Future>(f: F) -> F::Output {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
        .block_on(f)
}

const INFO: &str = r#"{"name":"9bdb92ccdf82","cluster_name":"docker-cluster","cluster_uuid":"LJhFuxaYRqK2Gyo7BQMVDQ","version":{"number":"8.15.3","build_flavor":"default","build_type":"docker","build_snapshot":false,"lucene_version":"9.11.1"},"tagline":"You Know, for Search"}"#;

const HEALTH: &str = r#"{"cluster_name":"docker-cluster","status":"green","timed_out":false,"number_of_nodes":1,"number_of_data_nodes":1,"active_primary_shards":33,"active_shards":33,"relocating_shards":0,"initializing_shards":0,"unassigned_shards":0}"#;

const INDICES: &str = r#"[
{"health":"green","status":"open","index":"hs-logs","uuid":"dT-ChXlDTliTGHEGozNVCA","pri":"1","rep":"0","docs.count":"360","docs.deleted":"0","store.size":"49135","pri.store.size":"49135"},
{"health":"green","status":"open","index":"hs-orders","uuid":"u2","pri":"1","rep":"0","docs.count":"185","docs.deleted":"0","store.size":"14839","pri.store.size":"14839"},
{"health":"green","status":"open","index":".kibana_8.15.3_001","uuid":"u3","pri":"1","rep":"0","docs.count":"107","docs.deleted":"0","store.size":"64695","pri.store.size":"64695"}
]"#;

const ALIASES: &str = r#"[{"alias":".kibana","index":".kibana_8.15.3_001","filter":"-","routing.index":"-","routing.search":"-","is_write_index":"-"}]"#;

const MAPPING: &str = r#"{"hs-orders":{"mappings":{"properties":{"created":{"type":"date","format":"yyyy-MM-dd"},"customer":{"type":"keyword"},"items":{"type":"nested","properties":{"qty":{"type":"integer"},"sku":{"type":"keyword"}}},"order_id":{"type":"integer"},"status":{"type":"keyword"},"total":{"type":"double"}}}}}"#;

const ILM: &str = r#"{"indices":{"hs-orders":{"index":"hs-orders","managed":false}}}"#;

/// The first two orders, and the two after them (`from: 2`).
const PAGE_1: &str = r#"{"took":1,"timed_out":false,"_shards":{"total":1,"successful":1,"skipped":0,"failed":0},"hits":{"total":{"value":60,"relation":"eq"},"max_score":1.0,"hits":[{"_index":"hs-orders","_id":"o-0000","_score":1.0,"_source":{"order_id": 1000, "customer": "Linus", "items": [{"sku": "HS-1003", "qty": 2}], "total": 75.19, "status": "paid", "created": "2026-11-01"}},{"_index":"hs-orders","_id":"o-0001","_score":1.0,"_source":{"order_id": 1001, "customer": "Barbara", "items": [{"sku": "HS-1003", "qty": 3}], "total": 57.77, "status": "paid", "created": "2026-11-01"}}]},"aggregations":{"by_status":{"doc_count_error_upper_bound":0,"sum_other_doc_count":0,"buckets":[{"key":"paid","doc_count":33},{"key":"shipped","doc_count":15},{"key":"pending","doc_count":7},{"key":"cancelled","doc_count":5}]}}}"#;

const PAGE_2: &str = r#"{"took":0,"timed_out":false,"_shards":{"total":1,"successful":1,"skipped":0,"failed":0},"hits":{"total":{"value":60,"relation":"eq"},"max_score":1.0,"hits":[{"_index":"hs-orders","_id":"o-0002","_score":1.0,"_source":{"order_id": 1002, "customer": "Dennis", "items": [{"sku": "HS-1020", "qty": 1}], "total": 148.69, "status": "paid", "created": "2026-11-02"}},{"_index":"hs-orders","_id":"o-0003","_score":1.0,"_source":{"order_id": 1003, "customer": "Ada", "items": [{"sku": "HS-1005", "qty": 2}], "total": 201.22, "status": "paid", "created": "2026-11-02"}}]}}"#;

/// Two pages of `hs-logs` sorted by time, each hit with its sort values.
const SORTED_1: &str = r#"{"took":13,"timed_out":false,"_shards":{"total":1,"successful":1,"skipped":0,"failed":0},"hits":{"total":{"value":360,"relation":"eq"},"max_score":null,"hits":[{"_index":"hs-logs","_id":"log-0359","_score":null,"_source":{"@timestamp": "2026-11-06T23:43:42Z", "level": "INFO", "message": "payment 1011 authorised"},"sort":[1794008622000,359]},{"_index":"hs-logs","_id":"log-0358","_score":null,"_source":{"@timestamp": "2026-11-06T23:13:58Z", "level": "INFO", "message": "payment 1030 captured"},"sort":[1794006838000,358]}]}}"#;

const SORTED_2: &str = r#"{"took":1,"timed_out":false,"_shards":{"total":1,"successful":1,"skipped":0,"failed":0},"hits":{"total":{"value":360,"relation":"eq"},"max_score":null,"hits":[{"_index":"hs-logs","_id":"log-0357","_score":null,"_source":{"@timestamp": "2026-11-06T22:48:22Z", "level": "DEBUG", "message": "refund 1053 issued"},"sort":[1794005302000,357]}]}}"#;

const BAD_QUERY: &str = r#"{"error":{"root_cause":[{"type":"query_shard_exception","reason":"Failed to parse query [level:(]","index_uuid":"dT-ChXlDTliTGHEGozNVCA","index":"hs-logs"}],"type":"search_phase_execution_exception","reason":"all shards failed","phase":"query","grouped":true},"status":400}"#;

const NO_INDEX: &str = r#"{"error":{"root_cause":[{"type":"index_not_found_exception","reason":"no such index [nope]","index":"nope"}],"type":"index_not_found_exception","reason":"no such index [nope]","index":"nope"},"status":404}"#;

/// The bench's cluster, as far as the tab asks.
fn cluster() -> Mock {
    serve(Arc::new(|r: &Seen| {
        let reply = |body: &str| (200, body.to_string());
        match (r.method.as_str(), r.path.as_str()) {
            ("GET", "/") => reply(INFO),
            ("GET", "/_cluster/health") => reply(HEALTH),
            ("GET", "/_cat/indices?format=json&bytes=b&expand_wildcards=all") => reply(INDICES),
            ("GET", "/_cat/aliases?format=json") => reply(ALIASES),
            ("GET", "/_data_stream") => reply(r#"{"data_streams":[]}"#),
            ("GET", "/hs-orders/_mapping") => reply(MAPPING),
            ("GET", "/hs-orders/_ilm/explain") => reply(ILM),
            ("POST", "/hs-orders/_search") => match r.json().get("from").and_then(Value::as_u64) {
                Some(2) => reply(PAGE_2),
                _ => reply(PAGE_1),
            },
            ("POST", "/hs-logs/_search") => {
                let body = r.json();
                if body.pointer("/query/query_string/query") == Some(&json!("level:(")) {
                    (400, BAD_QUERY.to_string())
                } else if body.get("search_after").is_some() {
                    reply(SORTED_2)
                } else {
                    reply(SORTED_1)
                }
            }
            _ => (404, NO_INDEX.to_string()),
        }
    }))
}

#[test]
fn the_cluster_is_read_into_the_tabs_slots() {
    let mock = cluster();
    let session = connect(&mock.base);
    assert!(session.read(|s| s.indices == Load::Idle && s.version == 0));
    let generation = session.cluster_loading();
    assert!(session.read(|s| s.indices == Load::Loading && s.info == Load::Loading));
    run(session.load_cluster(generation));
    session.read(|s| {
        let info = s.info.ready().expect("info");
        assert_eq!(info.product, Product::Elasticsearch);
        assert_eq!(
            (info.version.as_str(), info.cluster.as_str()),
            ("8.15.3", "docker-cluster")
        );
        let health = s.health.ready().expect("health");
        assert_eq!((health.status.as_str(), health.nodes), ("green", 1));
        let indices = s.indices.ready().expect("indices");
        let shown = search::shown_indices(indices, false, "");
        assert_eq!(
            shown
                .iter()
                .map(|i| search::index_row(i, ("Open", "Closed")))
                .collect::<Vec<_>>(),
            [
                ["Green", "Open", "hs-logs", "360", "0", "49,135", "1", "0"],
                // 60 orders: the index's own count has their nested items.
                ["Green", "Open", "hs-orders", "185", "0", "14,839", "1", "0"],
            ]
        );
        assert_eq!(search::shown_indices(indices, true, "").len(), 3);
        assert_eq!(s.aliases.ready().map(Vec::len), Some(1));
        assert_eq!(s.streams.ready().map(Vec::len), Some(0));
    });
    // The tab reads: every request was a GET.
    let mut asked = mock.asked();
    asked.sort();
    assert_eq!(
        asked,
        [
            "GET /",
            "GET /_all/_settings/index.hidden?expand_wildcards=all&flat_settings=true",
            "GET /_cat/aliases?format=json",
            "GET /_cat/indices?format=json&bytes=b&expand_wildcards=all",
            "GET /_cluster/health",
            "GET /_data_stream",
        ]
    );
}

#[test]
fn a_mapping_and_a_lifecycle_are_read_for_the_target_on_screen() {
    let mock = cluster();
    let session = connect(&mock.base);
    assert!(session.want_mapping("hs-orders"), "not read yet");
    assert!(!session.want_mapping("hs-orders"), "on its way: asked once");
    run(session.load_mapping("hs-orders".into()));
    let fields = session.read(|s| {
        assert_eq!(s.mapping.0, "hs-orders");
        search::field_rows(s.mapping.1.ready().expect("the mapping"))
    });
    assert!(
        fields
            .iter()
            .any(|f| f.path == "items.sku" && f.ty == "keyword")
    );
    assert!(!session.want_mapping("hs-orders"), "read: not asked again");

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
        assert!(!rows[0].managed);
    });

    // A mapping that arrives for a target the tab has left is dropped.
    assert!(session.want_mapping("nope"));
    assert!(
        session.want_mapping("hs-logs"),
        "the tab moved to another target"
    );
    run(session.load_mapping("nope".into()));
    session.read(|s| {
        assert_eq!(s.mapping.0, "hs-logs");
        assert_eq!(
            s.mapping.1,
            Load::Loading,
            "the late answer was not written"
        );
    });
    // A refusal is the server's sentence, in the target's own slot.
    run(session.load_mapping("hs-logs".into()));
    session.read(|s| {
        assert_eq!(
            s.mapping.1,
            Load::Failed("No such index [nope] (index_not_found_exception)".into())
        );
    });
    // Refresh forgets both, so the views ask again.
    session.forget_target();
    assert!(session.want_mapping("hs-orders") && session.want_lifecycle("hs-orders"));
}

/// The body goes to `<index>/_search` and nowhere else, whatever it says:
/// the tab cannot write.
#[test]
fn a_search_body_is_sent_to_search_only() {
    let mock = cluster();
    let session = connect(&mock.base);
    // A body dressed as a write is still only a search body to the server.
    let body = json!({ "query": { "match_all": {} }, "size": 2,
        "script": { "source": "ctx._source.total = 0" }, "doc": { "status": "deleted" },
        "aggs": { "by_status": { "terms": { "field": "status" } } } });
    let no = session.begin_run(false);
    assert!(session.read(|s| s.run == RunState::Running));
    run(session.run(no, "hs-orders".into(), body.clone(), false)).expect("a page");
    {
        let seen = mock.seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!(
            (seen[0].method.as_str(), seen[0].path.as_str()),
            ("POST", "/hs-orders/_search")
        );
        assert_eq!(seen[0].json(), body, "sent as it was written");
    }
    session.read(|s| {
        assert_eq!(s.run, RunState::Done);
        let answer = s.answer.as_ref().expect("an answer");
        assert_eq!((answer.len(), answer.total, answer.took_ms), (2, 60, 1));
        assert_eq!(answer.index, "hs-orders");
        assert!(answer.has_more());
        assert!(answer.aggregations.get("by_status").is_some());
    });

    // A target that reaches for another API never leaves the machine.
    for target in [
        "hs-orders/_delete_by_query",
        "hs-orders/_doc/o-0000",
        "..",
        "a b",
    ] {
        let no = session.begin_run(false);
        let refusal = run(session.run(no, target.into(), json!({}), false)).unwrap_err();
        assert!(refusal.contains("index pattern"), "{target}: {refusal}");
        assert!(
            session.read(|s| matches!(s.run, RunState::Failed(_))),
            "{target}"
        );
    }
    let asked = mock.asked();
    assert_eq!(asked, ["POST /hs-orders/_search"], "nothing else was asked");
}

#[test]
fn the_next_page_is_asked_by_from_without_a_sort_and_by_search_after_with_one() {
    // Without a sort: `from`, on from what is held.
    let mock = cluster();
    let session = connect(&mock.base);
    let first = json!({ "query": { "match_all": {} }, "size": 2 });
    let no = session.begin_run(false);
    run(session.run(no, "hs-orders".into(), first.clone(), false)).expect("page 1");
    let answer = session.read(|s| s.answer.clone()).expect("an answer");
    let next = search::next_body(&answer.body, answer.len(), &[]).expect("a next page");
    let no = session.begin_run(true);
    assert!(
        session.read(|s| s.answer.is_some()),
        "the hits stay while the next page loads"
    );
    run(session.run(no, answer.index.clone(), next, true)).expect("page 2");
    session.read(|s| {
        let answer = s.answer.as_ref().expect("an answer");
        let ids: Vec<&str> = answer.hits().map(|h| h.id.as_str()).collect();
        assert_eq!(
            ids,
            ["o-0000", "o-0001", "o-0002", "o-0003"],
            "added, in order"
        );
        assert_eq!(answer.body, first, "the answer keeps the first page's body");
        assert_eq!(answer.last_page, 2);
        assert!(
            answer.aggregations.get("by_status").is_some(),
            "the first page's stay"
        );
    });
    {
        let seen = mock.seen.lock().unwrap();
        assert_eq!(seen.len(), 2);
        assert_eq!(seen[1].path, "/hs-orders/_search");
        assert_eq!(
            seen[1].json(),
            json!({ "query": { "match_all": {} }, "size": 2, "from": 2 })
        );
    }

    // With a sort: `search_after` the last hit's sort values, and no `from`.
    let mock = cluster();
    let session = connect(&mock.base);
    let first = json!({ "size": 2, "sort": [{ "@timestamp": "desc" }, { "_doc": "desc" }] });
    let no = session.begin_run(false);
    run(session.run(no, "hs-logs".into(), first.clone(), false)).expect("page 1");
    let answer = session.read(|s| s.answer.clone()).expect("an answer");
    let last_sort = answer
        .last_hit()
        .map(|h| h.sort.clone())
        .unwrap_or_default();
    let next = search::next_body(&answer.body, answer.len(), &last_sort).expect("next");
    let no = session.begin_run(true);
    run(session.run(no, answer.index.clone(), next, true)).expect("page 2");
    session.read(|s| {
        let answer = s.answer.as_ref().expect("an answer");
        let ids: Vec<&str> = answer.hits().map(|h| h.id.as_str()).collect();
        assert_eq!(ids, ["log-0359", "log-0358", "log-0357"]);
        assert!(!answer.has_more(), "a short page is the last");
    });
    let seen = mock.seen.lock().unwrap();
    assert_eq!(
        seen[1].json(),
        json!({ "size": 2, "sort": [{ "@timestamp": "desc" }, { "_doc": "desc" }],
            "search_after": [1794006838000i64, 358] })
    );
}

#[test]
fn a_refusal_is_the_servers_sentence_and_the_hits_on_screen_stay() {
    let mock = cluster();
    let session = connect(&mock.base);
    let no = session.begin_run(false);
    let bad = json!({ "query": { "query_string": { "query": "level:(" } } });
    let refusal = run(session.run(no, "hs-logs".into(), bad.clone(), false)).unwrap_err();
    assert_eq!(
        refusal,
        "Failed to parse query [level:(] (query_shard_exception)"
    );
    session.read(|s| {
        assert_eq!(s.run, RunState::Failed(refusal.clone()));
        assert!(s.answer.is_none());
    });
    // A missing index, by its own sentence.
    let no = session.begin_run(false);
    run(session.run(no, "nope".into(), json!({}), false)).unwrap_err();
    assert!(session.read(|s| {
        s.run == RunState::Failed("No such index [nope] (index_not_found_exception)".into())
    }));

    // A next page that is refused leaves the hits already shown.
    let no = session.begin_run(false);
    run(session.run(no, "hs-logs".into(), json!({ "size": 2 }), false)).expect("page 1");
    let no = session.begin_run(true);
    run(session.run(no, "hs-logs".into(), bad, true)).unwrap_err();
    session.read(|s| {
        assert!(matches!(s.run, RunState::Failed(_)));
        assert_eq!(s.answer.as_ref().map(|a| a.len()), Some(2));
    });
}

#[test]
fn a_search_that_was_given_up_is_dropped_when_it_answers() {
    let mock = cluster();
    let session = connect(&mock.base);
    // Cancelled before it answered: its number is no longer the run's.
    let old = session.begin_run(false);
    session.end_run();
    assert!(session.read(|s| s.run == RunState::Idle));
    run(session.run(old, "hs-orders".into(), json!({ "size": 2 }), false)).expect("answered");
    session.read(|s| {
        assert_eq!(s.run, RunState::Idle, "the late answer changed nothing");
        assert!(s.answer.is_none());
    });
    // A newer run wins over an older one that answers after it started.
    let older = session.begin_run(false);
    let newer = session.begin_run(false);
    run(session.run(older, "hs-orders".into(), json!({ "size": 2 }), false)).expect("answered");
    assert!(session.read(|s| s.run == RunState::Running && s.answer.is_none()));
    run(session.run(newer, "hs-logs".into(), json!({ "size": 2 }), false)).expect("answered");
    assert!(session.read(|s| s.answer.as_ref().is_some_and(|a| a.index == "hs-logs")));
    // Giving up a next page keeps the hits and says the search is done.
    session.begin_run(true);
    session.end_run();
    assert!(session.read(|s| s.run == RunState::Done && s.answer.is_some()));
}

/// The tab closed, or reconnected: a read that is still on its way is
/// dropped - it does not wait for the server, and it writes nothing.
#[test]
fn a_read_that_answers_after_the_tab_moved_on_is_dropped() {
    let slow = serve(Arc::new(|r: &Seen| {
        thread::sleep(Duration::from_millis(1500));
        match r.path.as_str() {
            "/" => (200, INFO.to_string()),
            "/_cluster/health" => (200, HEALTH.to_string()),
            _ => (200, "[]".to_string()),
        }
    }));
    let session = connect(&slow.base);
    let generation = session.cluster_loading();
    let no = session.begin_run(false);
    let version = session.read(|s| s.version);
    let started = std::time::Instant::now();
    run(async {
        let reading = {
            let session = session.clone();
            tokio::spawn(async move { session.load_cluster(generation).await })
        };
        let searching = {
            let session = session.clone();
            tokio::spawn(async move { session.run(no, "hs-logs".into(), json!({}), false).await })
        };
        // The requests are on the wire; the tab moves on.
        tokio::time::sleep(Duration::from_millis(200)).await;
        session.stop();
        reading.await.expect("the read ended");
        // Nobody is left to show a failure to: the job just ends.
        assert_eq!(searching.await.expect("the search ended"), Ok(()));
    });
    assert!(
        started.elapsed() < Duration::from_millis(1200),
        "the reads were dropped, not waited for: {:?}",
        started.elapsed()
    );
    assert!(session.stopped());
    session.read(|s| {
        assert_eq!(s.version, version, "nothing was written after the stop");
        assert_eq!(s.info, Load::Loading);
        assert_eq!(s.indices, Load::Loading);
        assert_eq!(s.run, RunState::Running);
        assert!(s.answer.is_none());
    });
    // And nothing new is started for a session that has stopped.
    assert!(!session.want_mapping("hs-orders"));
    assert!(!session.want_lifecycle("hs-orders"));
    run(session.load_cluster(generation));
    assert_eq!(session.read(|s| s.version), version);
}

/// A server that manages no lifecycle answers the explain with 404: the
/// view says so, it is not an error.
#[test]
fn a_server_without_lifecycle_management_says_none() {
    let mock = serve(Arc::new(|r: &Seen| match r.path.as_str() {
        "/" => (200, INFO.to_string()),
        _ => (404, NO_INDEX.to_string()),
    }));
    let session = connect(&mock.base);
    assert!(session.want_lifecycle("hs-orders"));
    run(session.load_lifecycle("hs-orders".into()));
    assert!(session.read(|s| s.lifecycle.1 == Load::Ready(None)));
}

/// The bench Kibana's 401 for a wrong password (recorded 2026-12-04).
const KIBANA_401: &str = r#"{"statusCode":401,"error":"Unauthorized","message":"[security_exception\n\tRoot causes:\n\t\tsecurity_exception: unable to authenticate user [elastic] for REST request [/_security/_authenticate]]: unable to authenticate user [elastic] for REST request [/_security/_authenticate]"}"#;

/// The bench Kibana's data view, with a dashboard written from the API's
/// reference beside it.
const KIBANA_FIND: &str = r#"{"page":1,"per_page":1000,"total":2,"saved_objects":[{"type":"index-pattern","id":"eb7f55dc-945e-4fe3-8405-82687953be34","namespaces":["default"],"attributes":{"title":"hs-logs","timeFieldName":"@timestamp","name":"HyperStack logs"},"references":[],"score":0},{"type":"dashboard","id":"d-1","attributes":{"title":"Orders Overview"},"references":[],"score":0}]}"#;

fn kibana_at(base: &str) -> KibanaSetup {
    KibanaSetup::Ready(KibanaConfig {
        url: base.to_string(),
        auth: Auth::None,
        tls: Tls::default(),
        timeout: Duration::from_secs(5),
    })
}

/// A Kibana that refuses the credential fails the Saved Objects section
/// alone (elk.md §7): the cluster's reads land as ever, and its refusal
/// is a short sentence. One that answers fills the section.
#[test]
fn a_refused_kibana_leaves_the_rest_of_the_tab_working() {
    let es = cluster();
    let refusing = serve(Arc::new(|_: &Seen| (401, KIBANA_401.to_string())));
    let session = connect(&es.base);
    session.set_kibana(kibana_at(&refusing.base));
    let generation = session.cluster_loading();
    let saved = session.saved_loading().expect("a Kibana to ask");
    assert!(session.read(|s| s.saved == Load::Loading));
    run(async { tokio::join!(session.load_cluster(generation), session.load_saved(saved)) });
    session.read(|s| {
        assert_eq!(
            s.saved,
            Load::Failed("Kibana refused this connection's credential (401)".into())
        );
        assert!(s.info.ready().is_some());
        assert_eq!(s.indices.ready().map(Vec::len), Some(3));
        assert_eq!(s.aliases.ready().map(Vec::len), Some(1));
    });
    // The list and the data views' own read, both refused.
    let mut asked = refusing.asked();
    asked.sort();
    assert_eq!(
        asked,
        [
            "GET /api/saved_objects/_find?type=dashboard&type=search&type=index-pattern&fields=title&fields=name&per_page=1000",
            "GET /api/saved_objects/_find?type=index-pattern&fields=title&fields=name&per_page=1000",
        ]
    );
    // The cluster was not asked anything of Kibana's.
    assert!(es.asked().iter().all(|a| !a.contains("saved_objects")));
    // A search still runs.
    let no = session.begin_run(false);
    run(session.run(no, "hs-orders".into(), json!({ "size": 2 }), false)).expect("searched");
    assert_eq!(session.read(|s| s.run.clone()), RunState::Done);

    // A Kibana that answers fills the section.
    let answering = serve(Arc::new(|_: &Seen| (200, KIBANA_FIND.to_string())));
    session.set_kibana(kibana_at(&answering.base));
    let saved = session.saved_loading().expect("a Kibana to ask");
    run(session.load_saved(saved));
    session.read(|s| {
        let saved = s.saved.ready().expect("saved objects");
        assert_eq!(saved.total, 2);
        let titles: Vec<&str> = saved.objects.iter().map(|o| o.title.as_str()).collect();
        assert_eq!(titles, ["Orders Overview", "HyperStack logs"]);
    });

    // No Kibana URL: nothing is asked, and the section stays idle.
    session.set_kibana(KibanaSetup::NoUrl);
    assert_eq!(session.saved_loading(), None);
    run(session.load_saved(saved + 1));
    assert_eq!(session.read(|s| s.saved.clone()), Load::Idle);
    assert_eq!(answering.asked().len(), 2, "the list and the data views");
}

/// A cluster whose searches never answer: what is running stays running
/// until it is cancelled.
fn held_search() -> Mock {
    serve(Arc::new(|r: &Seen| {
        if r.path.ends_with("/_search") {
            thread::sleep(Duration::from_secs(30));
        }
        (200, INFO.to_string())
    }))
}

/// Wait for `done`, five seconds at most.
fn wait_until(what: &str, done: impl Fn() -> bool) {
    let start = std::time::Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(5), "{what}");
        thread::sleep(Duration::from_millis(10));
    }
}

/// A search cancelled from the Jobs panel - the job's own cancel, as the
/// dock sends it - ends its run: the tab does not stay in Running, and the
/// job is Cancelled with its sentence (review of 2026-12-04).
#[test]
fn a_search_cancelled_from_the_jobs_panel_ends_its_run() {
    use hs_core::jobs::{JobStatus, Jobs};
    use hs_core::runtime::{AppRuntime, NoopWaker};
    let mock = held_search();
    let session = connect(&mock.base);
    let jobs = Jobs::new(AppRuntime::new(Arc::new(NoopWaker)).expect("runtime"));
    let spawn = |session: &Arc<Session>| {
        search::spawn_search(
            &jobs,
            "Searching hs-logs".into(),
            "Cancelled".into(),
            session.clone(),
            "hs-logs".into(),
            json!({ "size": 2 }),
            false,
        )
    };
    let id = spawn(&session);
    assert_eq!(session.read(|s| s.run.clone()), RunState::Running);
    jobs.cancel(id);
    wait_until("the run ended", || {
        session.read(|s| s.run.clone()) != RunState::Running
    });
    assert_eq!(session.read(|s| s.run.clone()), RunState::Idle);
    wait_until("the job ended", || {
        jobs.snapshot()
            .iter()
            .any(|j| j.status == JobStatus::Cancelled)
    });

    // Run, then Run again: the first job's cancel ends the first run
    // only, and the second stays Running until it is cancelled in turn.
    let first = spawn(&session);
    let second = spawn(&session);
    jobs.cancel(first);
    wait_until("the first job ended", || {
        jobs.snapshot()
            .iter()
            .filter(|j| j.status == JobStatus::Cancelled)
            .count()
            == 2
    });
    assert_eq!(session.read(|s| s.run.clone()), RunState::Running);
    jobs.cancel(second);
    wait_until("the second run ended", || {
        session.read(|s| s.run.clone()) != RunState::Running
    });
}

/// Refresh pressed twice: the first read of the cluster answers after
/// the second was asked for, and is dropped (review of 2026-12-04).
#[test]
fn an_earlier_read_of_the_cluster_is_dropped() {
    let mock = cluster();
    let session = connect(&mock.base);
    let first = session.cluster_loading();
    let second = session.cluster_loading();
    run(session.load_cluster(first));
    session.read(|s| {
        assert_eq!(s.indices, Load::Loading, "the earlier read wrote nothing");
        assert_eq!(s.info, Load::Loading);
    });
    run(session.load_cluster(second));
    assert_eq!(session.read(|s| s.indices.ready().map(Vec::len)), Some(3));
}

/// Load More pushes its page beside the pages held: they are shared, not
/// copied (review of 2026-12-04: every hit was copied under the lock).
#[test]
fn a_next_page_shares_the_pages_held() {
    let mock = cluster();
    let session = connect(&mock.base);
    let no = session.begin_run(false);
    run(session.run(no, "hs-orders".into(), json!({ "size": 2 }), false)).expect("page 1");
    let before = session.read(|s| s.answer.clone()).expect("an answer");
    let next = search::next_body(&before.body, before.len(), &[]).expect("a next page");
    let no = session.begin_run(true);
    run(session.run(no, "hs-orders".into(), next, true)).expect("page 2");
    let after = session.read(|s| s.answer.clone()).expect("an answer");
    assert_eq!((before.pages.len(), after.pages.len()), (1, 2));
    assert!(
        Arc::ptr_eq(&before.pages[0], &after.pages[0]),
        "held, not copied"
    );
    // The answer on screen and the one after it hold the page: two
    // handles, one copy.
    assert_eq!(Arc::strong_count(&before.pages[0]), 2);
    assert!(search::continues(&before, &after));
    assert_eq!(after.len(), 4);
}
