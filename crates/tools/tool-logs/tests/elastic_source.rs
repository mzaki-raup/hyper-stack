//! The Elasticsearch source against a mock server over a real socket
//! (docs/tools/elk.md §5; FEAT-0168): what each read sends, and what the
//! window holds afterwards. Nothing here leaves 127.0.0.1.
//!
//! The hits have the shape the bench's Elasticsearch 8.15.3 answers with
//! for `hs-logs` (`bench/README.md`, profile `elk`), and the two
//! refusals are its own, recorded on 2026-12-03. The server without a
//! point in time (7.9) is written from the API reference.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use hs_core::elastic::{Elastic, ElasticConfig};
use hs_core::service_auth::Auth;
use hs_core::service_http::Tls;
use serde_json::{Value, json};
use tool_logs::elastic::{self, Count, FIRST_WINDOW_MS, Failure, Search, Tail};
use tool_logs::engine::{self, Shared, Status};
use tool_logs::parse::{Level, Record};

/// The window a tab reads into, as the engine holds it.
type Window = parking_lot::Mutex<Shared>;

/// A time in November 2026, in epoch milliseconds; the tests' documents
/// are a few seconds after it.
const T: i64 = 1_794_000_000_000;

/// One request the mock saw.
#[derive(Debug, Clone)]
struct Seen {
    method: String,
    path: String,
    body: Value,
}

type Handler = Arc<dyn Fn(&Seen) -> (u16, String) + Send + Sync>;

struct Mock {
    base: String,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl Mock {
    fn asked(&self) -> Vec<String> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .map(|r| format!("{} {}", r.method, r.path))
            .collect()
    }

    /// The bodies of the searches, in the order they were asked.
    fn searches(&self) -> Vec<Value> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.path.ends_with("/_search"))
            .map(|r| r.body.clone())
            .collect()
    }
}

/// A JSON server on a free port: every request is recorded before the
/// handler answers it, so a handler that waits is seen while it waits.
fn serve(handler: Handler) -> Mock {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let seen: Arc<Mutex<Vec<Seen>>> = Arc::default();
    let log = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { break };
            let (handler, log) = (handler.clone(), log.clone());
            std::thread::spawn(move || answer(stream, handler, log));
        }
    });
    Mock { base, seen }
}

fn answer(mut stream: TcpStream, handler: Handler, log: Arc<Mutex<Vec<Seen>>>) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        let mut parts = line.split_whitespace();
        let method = parts.next().unwrap_or("").to_string();
        let path = parts.next().unwrap_or("").to_string();
        let mut length = 0usize;
        loop {
            let mut header = String::new();
            if reader.read_line(&mut header).unwrap_or(0) == 0 || header.trim().is_empty() {
                break;
            }
            if let Some((k, v)) = header.split_once(':')
                && k.eq_ignore_ascii_case("content-length")
            {
                length = v.trim().parse().unwrap_or(0);
            }
        }
        let mut body = vec![0u8; length];
        if length > 0 && reader.read_exact(&mut body).is_err() {
            return;
        }
        let seen = Seen {
            method,
            path,
            body: serde_json::from_slice(&body).unwrap_or(Value::Null),
        };
        log.lock().unwrap().push(seen.clone());
        let (status, reply) = handler(&seen);
        let head = format!(
            "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n",
            reply.len()
        );
        // The client may be gone: a read that was stopped drops its request.
        if stream.write_all(head.as_bytes()).is_err() || stream.write_all(reply.as_bytes()).is_err()
        {
            return;
        }
    }
}

fn client(base: &str) -> Arc<Elastic> {
    Arc::new(
        Elastic::new(ElasticConfig {
            url: base.to_string(),
            auth: Auth::None,
            tls: Tls::default(),
            timeout: Duration::from_secs(10),
            index_pattern: String::new(),
        })
        .expect("client"),
    )
}

fn search(query: &str, lines: u32) -> Search {
    Search::new("hs-logs", query, "@timestamp", lines).expect("search")
}

/// One hit of `hs-logs` at `at` (epoch milliseconds), sorted by its time.
fn hit(id: &str, at: i64, level: &str, message: &str) -> Value {
    json!({
        "_index": "hs-logs", "_id": id, "_score": null,
        "_source": { "@timestamp": at, "app": "payments", "level": level,
                     "message": message, "host": "payments-3" },
        "sort": [at]
    })
}

/// A hit as a search inside a point in time sorts it: the time, then the
/// tiebreaker the server adds.
fn pit_hit(id: &str, at: i64, tiebreak: i64) -> Value {
    let mut h = hit(id, at, "INFO", &format!("line {id}"));
    h["sort"] = json!([at, tiebreak]);
    h
}

fn page(hits: Vec<Value>) -> String {
    json!({
        "took": 3, "timed_out": false,
        "_shards": { "total": 1, "successful": 1, "skipped": 0, "failed": 0 },
        "hits": { "max_score": null, "hits": hits }
    })
    .to_string()
}

/// A page of a search inside the point in time `pit-1`.
fn pit_page(hits: Vec<Value>) -> String {
    let mut v: Value = serde_json::from_str(&page(hits)).unwrap();
    v["pit_id"] = json!("pit-1");
    v.to_string()
}

fn info(version: &str) -> String {
    json!({ "cluster_name": "docker-cluster", "version": { "number": version } }).to_string()
}

const BAD_QUERY: &str = r#"{"error":{"root_cause":[{"type":"query_shard_exception","reason":"Failed to parse query [level:(]","index_uuid":"dT-ChXlDTliTGHEGozNVCA","index":"hs-logs"}],"type":"search_phase_execution_exception","reason":"all shards failed","phase":"query","grouped":true},"status":400}"#;

const NO_INDEX: &str = r#"{"error":{"root_cause":[{"type":"index_not_found_exception","reason":"no such index [nope-none]","resource.type":"index_or_alias","resource.id":"nope-none","index_uuid":"_na_","index":"nope-none"}],"type":"index_not_found_exception","reason":"no such index [nope-none]","index":"nope-none"},"status":404}"#;

const NO_TIME_FIELD: &str = r#"{"error":{"root_cause":[{"type":"query_shard_exception","reason":"No mapping found for [nofield] in order to sort on","index_uuid":"dT-ChXlDTliTGHEGozNVCA","index":"hs-logs"}],"type":"search_phase_execution_exception","reason":"all shards failed","phase":"query","grouped":true},"status":400}"#;

/// A pattern that matches no index: 200, no shards, no hits.
const NO_SHARDS: &str = r#"{"took":0,"timed_out":false,"_shards":{"total":0,"successful":0,"skipped":0,"failed":0},"hits":{"total":{"value":0,"relation":"eq"},"max_score":0.0,"hits":[]}}"#;

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("runtime")
}

fn wake() -> Arc<dyn Fn() + Send + Sync> {
    Arc::new(|| {})
}

/// The bound a search body puts on its time field: the operator and the
/// time.
fn bound(body: &Value) -> (String, i64) {
    let range = body
        .pointer("/query/bool/filter/1/range/@timestamp")
        .and_then(Value::as_object)
        .expect("a range on the time field");
    assert_eq!(range.get("format"), Some(&json!("epoch_millis")));
    let (op, at) = range.iter().find(|(k, _)| *k != "format").expect("a bound");
    (op.clone(), at.as_i64().expect("epoch milliseconds"))
}

fn ids(records: &[Record]) -> Vec<&str> {
    records
        .iter()
        .map(|r| r.field("_id").unwrap_or(""))
        .collect()
}

/// The first read: the last 24 hours, newest first, History Lines of
/// them; the page is fed oldest first, numbered, with each hit's level
/// and time.
#[test]
fn the_first_read_is_the_last_day_newest_first_fed_oldest_first() {
    let mock = serve(Arc::new(|r: &Seen| match r.path.as_str() {
        "/hs-logs/_search" => (
            200,
            page(vec![
                hit(
                    "log-3",
                    T + 30_000,
                    "ERROR",
                    "card declined for payment 1004",
                ),
                hit("log-2", T + 20_000, "INFO", "payment 1030 captured"),
                hit("log-1", T + 10_000, "DEBUG", "refund 1041 issued"),
            ]),
        ),
        _ => (404, NO_INDEX.to_string()),
    }));
    let es = client(&mock.base);
    let s = search("app:payments", 2000);
    let shared = Window::new(Shared::default());
    let stop = AtomicBool::new(false);
    let before = chrono::Utc::now().timestamp_millis();
    runtime()
        .block_on(engine::follow_elastic(&es, &s, 0, &shared, &stop, &wake()))
        .expect("the read");
    let after = chrono::Utc::now().timestamp_millis();

    let bodies = mock.searches();
    assert_eq!(mock.asked(), ["POST /hs-logs/_search"]);
    let body = &bodies[0];
    assert_eq!(body["size"], json!(2000));
    assert_eq!(body["track_total_hits"], json!(false));
    assert_eq!(body["sort"], json!([{ "@timestamp": { "order": "desc" } }]));
    assert_eq!(
        body.pointer("/query/bool/filter/0"),
        Some(&json!({ "query_string": { "query": "app:payments" } }))
    );
    let (op, from) = bound(body);
    assert_eq!(op, "gte");
    assert!(
        (before - FIRST_WINDOW_MS..=after - FIRST_WINDOW_MS).contains(&from),
        "the last 24 hours"
    );

    let sh = shared.lock();
    // Follow off reads once.
    assert_eq!(sh.status, Status::Done);
    assert_eq!(ids(&sh.records), ["log-1", "log-2", "log-3"]);
    assert_eq!(
        sh.records.iter().map(|r| r.line).collect::<Vec<_>>(),
        [1, 2, 3]
    );
    assert_eq!(
        sh.records.iter().map(|r| r.level).collect::<Vec<_>>(),
        [Some(Level::Debug), Some(Level::Info), Some(Level::Error)]
    );
    let newest = &sh.records[2];
    assert_eq!(newest.raw, "card declined for payment 1004");
    assert_eq!(newest.ts.map(|t| t.timestamp_millis()), Some(T + 30_000));
    assert_eq!(newest.field("host"), Some("payments-3"));
    assert_eq!(newest.field("_index"), Some("hs-logs"));
    // Load Older starts where this window did, should it hold nothing.
    assert_eq!(sh.elastic.map(|e| e.first_from), Some(from));
}

/// Follow asks for what came since the newest document held, from a
/// millisecond before it, oldest first, and drops what it already holds.
#[test]
fn a_poll_overlaps_by_a_millisecond_and_drops_what_it_holds() {
    let mock = serve(Arc::new(|r: &Seen| {
        if r.path != "/hs-logs/_search" {
            return (404, NO_INDEX.to_string());
        }
        if r.body.pointer("/sort/0/@timestamp/order") == Some(&json!("desc")) {
            return (
                200,
                page(vec![
                    hit("b", T + 5_000, "INFO", "second"),
                    hit("a", T + 1_000, "INFO", "first"),
                ]),
            );
        }
        match bound(&r.body).1 - T {
            // The overlap brings `b` again, and its neighbour in the
            // same millisecond that the first read did not have.
            4_999 => (
                200,
                page(vec![
                    hit("b", T + 5_000, "INFO", "second"),
                    hit("c", T + 5_000, "WARN", "third"),
                    hit("d", T + 6_000, "INFO", "fourth"),
                ]),
            ),
            _ => (200, page(vec![hit("d", T + 6_000, "INFO", "fourth")])),
        }
    }));
    let es = client(&mock.base);
    let s = search("", 2000);
    runtime().block_on(async {
        let (mut tail, first) = Tail::first(&es, &s, T + 60_000).await.expect("first");
        assert_eq!(ids(&first), ["a", "b"]);
        assert_eq!(tail.newest, T + 5_000);
        assert_eq!(tail.first_from, T + 60_000 - FIRST_WINDOW_MS);
        let (new, more) = tail.poll(&es, &s).await.expect("poll");
        assert_eq!(ids(&new), ["c", "d"]);
        assert!(!more, "a page that was not full is the end of it");
        assert_eq!(tail.newest, T + 6_000);
        let (nothing, more) = tail.poll(&es, &s).await.expect("poll");
        assert!(nothing.is_empty() && !more);
    });
    let bodies = mock.searches();
    assert_eq!(bodies.len(), 3);
    assert_eq!(
        bound(&bodies[0]),
        ("gte".into(), T + 60_000 - FIRST_WINDOW_MS)
    );
    assert_eq!(bound(&bodies[1]), ("gte".into(), T + 4_999));
    assert_eq!(
        bodies[1]["sort"],
        json!([{ "@timestamp": { "order": "asc" } }])
    );
    assert_eq!(bodies[1]["size"], json!(2000));
    assert_eq!(bodies[1].get("search_after"), None);
    assert_eq!(bound(&bodies[2]), ("gte".into(), T + 5_999));
}

/// More documents in one millisecond than a page holds: the overlap would
/// read the same page for ever, so the next one starts after it.
#[test]
fn a_millisecond_fuller_than_a_page_is_stepped_past() {
    let mock = serve(Arc::new(|r: &Seen| {
        let same = vec![
            hit("x1", T + 5_000, "INFO", "one"),
            hit("x2", T + 5_000, "INFO", "two"),
        ];
        if r.body.get("search_after").is_some() {
            (200, page(vec![hit("y", T + 7_000, "INFO", "later")]))
        } else {
            (200, page(same))
        }
    }));
    let es = client(&mock.base);
    let s = search("", 2);
    runtime().block_on(async {
        let (mut tail, first) = Tail::first(&es, &s, T + 60_000).await.expect("first");
        assert_eq!(first.len(), 2);
        let (held, more) = tail.poll(&es, &s).await.expect("poll");
        assert!(
            held.is_empty() && more,
            "a full page of documents already held"
        );
        let (new, more) = tail.poll(&es, &s).await.expect("poll");
        assert_eq!(ids(&new), ["y"]);
        assert!(!more);
    });
    let bodies = mock.searches();
    assert_eq!(bodies[1].get("search_after"), None);
    assert_eq!(bodies[2]["search_after"], json!([T + 5_000]));
}

/// Load Older: the page before the oldest document held, inside a point
/// in time, continued with `search_after` when the first search brought
/// a document already held; put in front, the whole window renumbered.
#[test]
fn load_older_pages_inside_a_point_in_time_and_renumbers_the_window() {
    let mock = serve(Arc::new(|r: &Seen| {
        match (r.method.as_str(), r.path.as_str()) {
            ("GET", "/") => (200, info("8.15.3")),
            ("POST", "/hs-logs/_search") => (
                200,
                page(vec![
                    hit("k2", T + 20_000, "INFO", "kept two"),
                    hit("k1", T + 10_000, "INFO", "kept one"),
                ]),
            ),
            ("POST", "/hs-logs/_pit?keep_alive=1m") => (200, r#"{"id":"pit-1"}"#.to_string()),
            ("POST", "/_search") if r.body.get("search_after").is_none() => (
                200,
                // The oldest millisecond again, with the document held.
                pit_page(vec![
                    pit_hit("k1", T + 10_000, 9),
                    pit_hit("o3", T + 9_000, 8),
                    pit_hit("o2", T + 8_000, 7),
                ]),
            ),
            ("POST", "/_search") => (200, pit_page(vec![pit_hit("o1", T + 7_000, 6)])),
            ("DELETE", "/_pit") => (200, r#"{"succeeded":true,"num_freed":1}"#.to_string()),
            _ => (404, NO_INDEX.to_string()),
        }
    }));
    let es = client(&mock.base);
    // History Lines of three: a page is three documents.
    let s = search("", 3);
    let shared = Window::new(Shared::default());
    let stop = AtomicBool::new(false);
    let added = runtime().block_on(async {
        engine::follow_elastic(&es, &s, 0, &shared, &stop, &wake())
            .await
            .expect("the first read");
        engine::older_elastic(&es, &s, &shared, &stop).await
    });
    assert_eq!(added, Ok(3));
    assert_eq!(
        mock.asked(),
        [
            "POST /hs-logs/_search",
            "GET /",
            "POST /hs-logs/_pit?keep_alive=1m",
            "POST /_search",
            "POST /_search",
            "DELETE /_pit",
        ]
    );
    let bodies = mock.searches();
    let (first, second) = (&bodies[1], &bodies[2]);
    // Before the oldest document held, its own millisecond included.
    assert_eq!(bound(first), ("lt".into(), T + 10_001));
    assert_eq!(first["size"], json!(3));
    assert_eq!(
        first["sort"],
        json!([{ "@timestamp": { "order": "desc" } }])
    );
    assert_eq!(first["pit"], json!({ "id": "pit-1", "keep_alive": "1m" }));
    // One document short: the rest is asked for after the last hit.
    assert_eq!(second["size"], json!(1));
    assert_eq!(second["search_after"], json!([T + 8_000, 7]));
    assert_eq!(second["pit"]["id"], json!("pit-1"));
    let closed = mock.seen.lock().unwrap().last().map(|r| r.body.clone());
    assert_eq!(closed, Some(json!({ "id": "pit-1" })));

    let mut sh = shared.lock();
    assert_eq!(ids(&sh.records), ["o1", "o2", "o3", "k1", "k2"]);
    assert_eq!(
        sh.records.iter().map(|r| r.line).collect::<Vec<_>>(),
        [1, 2, 3, 4, 5],
        "the line column still reads in order"
    );
    // The bookmarks follow their lines to the new numbers.
    assert_eq!(std::mem::take(&mut sh.renumber), [(1, 4), (2, 5)]);
}

/// Elasticsearch before 7.10 has no point in time: one page, by time,
/// its duplicates dropped by id.
#[test]
fn a_server_without_a_point_in_time_is_paged_by_time_alone() {
    let mock = serve(Arc::new(|r: &Seen| {
        match (r.method.as_str(), r.path.as_str()) {
            ("GET", "/") => (200, info("7.9.3")),
            ("POST", "/hs-logs/_search") if bound(&r.body).0 == "gte" => {
                (200, page(vec![hit("k1", T + 10_000, "INFO", "kept")]))
            }
            ("POST", "/hs-logs/_search") => (
                200,
                page(vec![
                    hit("k1", T + 10_000, "INFO", "kept"),
                    hit("o2", T + 9_000, "INFO", "older two"),
                    hit("o1", T + 8_000, "INFO", "older one"),
                ]),
            ),
            _ => (
                405,
                r#"{"error":"Incorrect HTTP method","status":405}"#.to_string(),
            ),
        }
    }));
    let es = client(&mock.base);
    let s = search("", 3);
    let shared = Window::new(Shared::default());
    let stop = AtomicBool::new(false);
    let added = runtime().block_on(async {
        engine::follow_elastic(&es, &s, 0, &shared, &stop, &wake())
            .await
            .expect("the first read");
        engine::older_elastic(&es, &s, &shared, &stop).await
    });
    assert_eq!(added, Ok(2));
    assert_eq!(
        mock.asked(),
        ["POST /hs-logs/_search", "GET /", "POST /hs-logs/_search"],
        "no point in time is asked for"
    );
    let older = &mock.searches()[1];
    assert_eq!(bound(older), ("lt".into(), T + 10_001));
    assert_eq!(older.get("pit"), None);
    assert_eq!(ids(&shared.lock().records), ["o1", "o2", "k1"]);
}

/// A 7.10 that has no point in time after all - the OSS build, which is
/// not asked, and a server that refuses the request, which is asked once:
/// Load Older does not fail on either, it pages by time (§5).
#[test]
fn a_point_in_time_the_server_does_not_have_falls_back_to_paging_by_time() {
    for (flavor, asked) in [
        (
            "oss",
            vec!["POST /hs-logs/_search", "GET /", "POST /hs-logs/_search"],
        ),
        (
            "default",
            vec![
                "POST /hs-logs/_search",
                "GET /",
                "POST /hs-logs/_pit?keep_alive=1m",
                "POST /hs-logs/_search",
            ],
        ),
    ] {
        let root = json!({
            "cluster_name": "search",
            "version": { "number": "7.10.2", "build_flavor": flavor }
        })
        .to_string();
        let mock = serve(Arc::new(move |r: &Seen| {
            match (r.method.as_str(), r.path.as_str()) {
                ("GET", "/") => (200, root.clone()),
                ("POST", "/hs-logs/_search") if bound(&r.body).0 == "gte" => {
                    (200, page(vec![hit("k1", T + 10_000, "INFO", "kept")]))
                }
                ("POST", "/hs-logs/_search") => (
                    200,
                    page(vec![hit("o1", T + 8_000, "INFO", "older one")]),
                ),
                // As Elasticsearch refuses a path it has no handler for.
                _ => (
                    405,
                    r#"{"error":"Incorrect HTTP method for uri [/hs-logs/_pit?keep_alive=1m] and method [POST], allowed: [GET, PUT, HEAD, DELETE]","status":405}"#.to_string(),
                ),
            }
        }));
        let es = client(&mock.base);
        let s = search("", 3);
        let shared = Window::new(Shared::default());
        let stop = AtomicBool::new(false);
        let added = runtime().block_on(async {
            engine::follow_elastic(&es, &s, 0, &shared, &stop, &wake())
                .await
                .expect("the first read");
            engine::older_elastic(&es, &s, &shared, &stop).await
        });
        assert_eq!(added, Ok(1), "{flavor}");
        assert_eq!(mock.asked(), asked, "{flavor}");
        assert_eq!(ids(&shared.lock().records), ["o1", "k1"], "{flavor}");
    }
}

/// A first read that finds nothing in its 24 hours leaves the window
/// empty, and Load Older reads the documents before that window.
#[test]
fn an_empty_first_read_leaves_load_older_the_documents_before_it() {
    let mock = serve(Arc::new(|r: &Seen| {
        match (r.method.as_str(), r.path.as_str()) {
            ("GET", "/") => (200, info("7.9.3")),
            ("POST", "/hs-logs/_search") if bound(&r.body).0 == "gte" => (200, page(Vec::new())),
            ("POST", "/hs-logs/_search") => (
                200,
                page(vec![
                    hit("o2", T + 9_000, "INFO", "older two"),
                    hit("o1", T + 8_000, "INFO", "older one"),
                ]),
            ),
            _ => (404, NO_INDEX.to_string()),
        }
    }));
    let es = client(&mock.base);
    let s = search("", 2000);
    let shared = Window::new(Shared::default());
    let stop = AtomicBool::new(false);
    let rt = runtime();
    rt.block_on(engine::follow_elastic(&es, &s, 0, &shared, &stop, &wake()))
        .expect("an empty read is not a failure");
    let from = {
        let sh = shared.lock();
        assert!(sh.records.is_empty());
        assert_eq!(sh.status, Status::Done);
        sh.elastic.expect("the window's start is kept").first_from
    };
    assert_eq!(
        rt.block_on(engine::older_elastic(&es, &s, &shared, &stop)),
        Ok(2)
    );
    assert_eq!(bound(&mock.searches()[1]), ("lt".into(), from));
    assert_eq!(ids(&shared.lock().records), ["o1", "o2"]);
}

/// The errors of §5: a bad query and a missing index in the server's own
/// words, a time field the pattern does not have, and a pattern that
/// matches no index - which the server answers without an error.
#[test]
fn a_refusal_is_the_servers_sentence_and_an_unmatched_pattern_is_named() {
    let mock = serve(Arc::new(|r: &Seen| match r.path.as_str() {
        "/hs-logs/_search" => (400, BAD_QUERY.to_string()),
        "/nope-none/_search" => (404, NO_INDEX.to_string()),
        "/hs-orders/_search" => (400, NO_TIME_FIELD.to_string()),
        "/nope-*/_search" => (200, NO_SHARDS.to_string()),
        _ => (404, "{}".to_string()),
    }));
    let es = client(&mock.base);
    let rt = runtime();
    let read = |index: &str, query: &str, time_field: &str| {
        let s = Search::new(index, query, time_field, 100).expect("search");
        let shared = Window::new(Shared::default());
        let stop = AtomicBool::new(false);
        let out = rt.block_on(engine::follow_elastic(&es, &s, 5, &shared, &stop, &wake()));
        assert!(shared.lock().records.is_empty());
        out.unwrap_err()
    };
    assert_eq!(
        read("hs-logs", "level:(", "@timestamp"),
        Failure::Said("Failed to parse query [level:(] (query_shard_exception)".into())
    );
    assert_eq!(
        read("nope-none", "", "@timestamp"),
        Failure::Said("no such index [nope-none] (index_not_found_exception)".into())
    );
    assert_eq!(
        read("hs-orders", "", "nofield"),
        Failure::Said(
            "No mapping found for [nofield] in order to sort on (query_shard_exception)".into()
        )
    );
    assert_eq!(read("nope-*", "", "@timestamp"), Failure::NoIndex);
}

/// A query that starts with `{` is sent as Query DSL, as it is; one that
/// is not an object is refused before anything is asked.
#[test]
fn a_query_that_starts_with_a_brace_is_sent_as_query_dsl() {
    let mock = serve(Arc::new(|_: &Seen| (200, page(Vec::new()))));
    let es = client(&mock.base);
    let dsl = r#"{ "bool": { "must_not": [{ "term": { "level": "DEBUG" } }] } }"#;
    let s = Search::new("hs-logs", dsl, "@timestamp", 100).expect("search");
    runtime()
        .block_on(Tail::first(&es, &s, T))
        .expect("the read");
    assert_eq!(
        mock.searches()[0].pointer("/query/bool/filter/0"),
        Some(&json!({ "bool": { "must_not": [{ "term": { "level": "DEBUG" } }] } }))
    );
    assert!(matches!(
        Search::new("hs-logs", r#"{ "bool": "#, "@timestamp", 100),
        Err(Failure::QueryNotJson(_))
    ));
    assert_eq!(mock.searches().len(), 1);
}

/// A read that is still on its way when the tab stops is dropped with its
/// request: nothing is fed, and nobody waits for the answer.
#[test]
fn a_read_that_answers_after_the_stop_is_dropped() {
    let mock = serve(Arc::new(|_: &Seen| {
        std::thread::sleep(Duration::from_secs(3));
        (200, page(vec![hit("late", T + 1_000, "INFO", "too late")]))
    }));
    let es = client(&mock.base);
    let s = search("", 2000);
    let shared = Window::new(Shared::default());
    let stop = AtomicBool::new(false);
    let started = Instant::now();
    let wake = wake();
    let out = runtime().block_on(async {
        let read = engine::follow_elastic(&es, &s, 5, &shared, &stop, &wake);
        let halt = async {
            // Once the request is with the server.
            while mock.asked().is_empty() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            stop.store(true, Ordering::Relaxed);
        };
        tokio::join!(read, halt).0
    });
    assert_eq!(out, Ok(()));
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "the request was dropped, not waited for"
    );
    let sh = shared.lock();
    assert!(sh.records.is_empty());
    assert!(!matches!(sh.status, Status::Failed(_)));
}

/// Load Older stops with its tab too, and the point in time it opened is
/// closed behind it rather than left to expire.
#[test]
fn a_stopped_load_older_closes_its_point_in_time() {
    let mock = serve(Arc::new(|r: &Seen| {
        match (r.method.as_str(), r.path.as_str()) {
            ("GET", "/") => (200, info("8.15.3")),
            ("POST", "/hs-logs/_search") => {
                (200, page(vec![hit("k1", T + 10_000, "INFO", "kept")]))
            }
            ("POST", "/hs-logs/_pit?keep_alive=1m") => (200, r#"{"id":"pit-1"}"#.to_string()),
            ("POST", "/_search") => {
                std::thread::sleep(Duration::from_secs(3));
                (200, pit_page(vec![pit_hit("late", T + 9_000, 8)]))
            }
            ("DELETE", "/_pit") => (200, r#"{"succeeded":true,"num_freed":1}"#.to_string()),
            _ => (404, NO_INDEX.to_string()),
        }
    }));
    let es = client(&mock.base);
    let s = search("", 100);
    let shared = Window::new(Shared::default());
    let stop = AtomicBool::new(false);
    let seen = |what: &str| mock.asked().iter().any(|a| a == what);
    runtime().block_on(async {
        engine::follow_elastic(&es, &s, 0, &shared, &stop, &wake())
            .await
            .expect("the first read");
        let read = engine::older_elastic(&es, &s, &shared, &stop);
        let halt = async {
            while !seen("POST /_search") {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            stop.store(true, Ordering::Relaxed);
        };
        assert_eq!(tokio::join!(read, halt).0, Ok(0));
        let deadline = Instant::now() + Duration::from_secs(5);
        while !seen("DELETE /_pit") {
            assert!(Instant::now() < deadline, "the point in time was left open");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    });
    assert_eq!(
        ids(&shared.lock().records),
        ["k1"],
        "nothing was put in front"
    );
}

/// Test Connection runs the query once, reading nothing: how many
/// documents match, and how many of them the first read would bring.
#[test]
fn the_forms_test_counts_the_matches_and_the_first_reads_share() {
    let mock = serve(Arc::new(|r: &Seen| {
        match r.path.as_str() {
        "/hs-logs/_search" => (
            200,
            json!({
                "took": 2, "timed_out": false,
                "_shards": { "total": 1, "successful": 1, "skipped": 0, "failed": 0 },
                "hits": { "total": { "value": 360, "relation": "eq" }, "max_score": null, "hits": [] },
                "aggregations": { "recent": { "doc_count": 12 } }
            })
            .to_string(),
        ),
        _ => (200, NO_SHARDS.to_string()),
    }
    }));
    let es = client(&mock.base);
    let rt = runtime();
    let s = search("level:ERROR", 2000);
    assert_eq!(
        rt.block_on(elastic::count(&es, &s, T)),
        Ok(Count {
            total: 360,
            at_least: false,
            recent: 12
        })
    );
    let body = &mock.searches()[0];
    assert_eq!(body["size"], json!(0));
    assert_eq!(body["track_total_hits"], json!(true));
    assert_eq!(
        body["query"],
        json!({ "query_string": { "query": "level:ERROR" } })
    );
    assert_eq!(
        body.pointer("/aggs/recent/filter/range/@timestamp"),
        Some(&json!({ "gte": T - FIRST_WINDOW_MS, "format": "epoch_millis" }))
    );
    let nowhere = Search::new("nope-*", "", "@timestamp", 2000).expect("search");
    assert_eq!(
        rt.block_on(elastic::count(&es, &nowhere, T)),
        Err(Failure::NoIndex)
    );
}
