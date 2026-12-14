//! The Elasticsearch source against a mock server over a real socket
//! (docs/tools/elk.md §5; FEAT-0168): what each read sends, and what the
//! window holds afterwards. Nothing here leaves 127.0.0.1.
//!
//! The hits have the shape the bench's Elasticsearch 8.15.3 answers with
//! for `hs-logs` (`bench/README.md`, profile `elk`); the refusals, the
//! partial answer, the empty answer for a time field no index has and the
//! "no handler" for a point-in-time spelling it does not know are its
//! own, recorded on 2026-12-03. OpenSearch's point in time is written
//! from its API reference: none runs on the bench.
//!
//! Most tests read from [`Index`], a small index that answers a search
//! by what it asks for - the time range, the order, `from`, `size` and
//! `search_after` - so a read is checked by what it ends up holding, not
//! by a script of answers. Its cluster refuses `GET /`, as it does a key
//! without the `monitor` privilege: no read of the source may need it.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use hs_core::elastic::{Elastic, ElasticConfig, PitApi};
use hs_core::service_auth::Auth;
use hs_core::service_http::Tls;
use serde_json::{Value, json};
use tool_logs::elastic::{
    self, Count, FIRST_WINDOW_MS, Failure, LAG_MS, POLL_PAGE, Partial, Search, Tail,
};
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

/// The `_shards` of a partial answer, as the bench gave it for `hs-*`
/// sorted by a field two of its three indices do not map.
const PARTIAL_SHARDS: &str = r#"{"total":3,"successful":1,"skipped":0,"failed":2,"failures":[{"shard":0,"index":"hs-orders","node":"fEv-uyKzQemsnz_dYrO43Q","reason":{"type":"query_shard_exception","reason":"No mapping found for [@timestamp] in order to sort on","index_uuid":"6ldEGGcxS467zQQ7HNOpQw","index":"hs-orders"}},{"shard":0,"index":"hs-products","node":"fEv-uyKzQemsnz_dYrO43Q","reason":{"type":"query_shard_exception","reason":"No mapping found for [@timestamp] in order to sort on","index_uuid":"AK1L5JA0SJu04OqTXfJ3kQ","index":"hs-products"}}]}"#;

/// The reason that partial answer gives.
const PARTIAL_REASON: &str = "No mapping found for [@timestamp] in order to sort on";

/// A page two of whose three shards failed.
fn partial_page(hits: Vec<Value>) -> String {
    let mut v: Value = serde_json::from_str(&page(hits)).unwrap();
    v["_shards"] = serde_json::from_str(PARTIAL_SHARDS).unwrap();
    v.to_string()
}

/// `GET /hs-logs/_mapping`, as the bench answers it.
const MAPPING: &str = r#"{"hs-logs":{"mappings":{"properties":{"@timestamp":{"type":"date"},"app":{"type":"keyword"},"host":{"type":"keyword"},"level":{"type":"keyword"},"message":{"type":"text"},"trace_id":{"type":"keyword"}}}}}"#;

/// What Elasticsearch says to a path it has no handler for: the other
/// product's point-in-time spelling, here.
const NO_HANDLER: &str = r#"{"error":"no handler found for uri [/hs-logs/_search/point_in_time?keep_alive=1m] and method [POST]"}"#;

/// The root refused, as to an API key without the cluster's `monitor`
/// privilege.
const NO_ROOT: &str = r#"{"error":{"root_cause":[{"type":"security_exception","reason":"action [cluster:monitor/main] is unauthorized for API key id [k] of user [elastic]"}],"type":"security_exception","reason":"action [cluster:monitor/main] is unauthorized for API key id [k] of user [elastic]"},"status":403}"#;

const BAD_QUERY: &str = r#"{"error":{"root_cause":[{"type":"query_shard_exception","reason":"Failed to parse query [level:(]","index_uuid":"dT-ChXlDTliTGHEGozNVCA","index":"hs-logs"}],"type":"search_phase_execution_exception","reason":"all shards failed","phase":"query","grouped":true},"status":400}"#;

const NO_INDEX: &str = r#"{"error":{"root_cause":[{"type":"index_not_found_exception","reason":"no such index [nope-none]","resource.type":"index_or_alias","resource.id":"nope-none","index_uuid":"_na_","index":"nope-none"}],"type":"index_not_found_exception","reason":"no such index [nope-none]","index":"nope-none"},"status":404}"#;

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

/// The whole range a search body puts on its time field.
fn range(body: &Value) -> Value {
    body.pointer("/query/bool/filter/1/range/@timestamp")
        .cloned()
        .unwrap_or(Value::Null)
}

fn ids(records: &[Record]) -> Vec<&str> {
    records
        .iter()
        .map(|r| r.field("_id").unwrap_or(""))
        .collect()
}

/// A small index the mock answers searches from as Elasticsearch does: the
/// range on the time field, the order, `from`, `size` and `search_after`.
/// Documents of one millisecond come in the order they were added, whichever
/// way the search sorts, as a shard gives them.
#[derive(Clone, Default)]
struct Index {
    docs: Arc<Mutex<Vec<(String, i64)>>>,
}

impl Index {
    fn add(&self, id: &str, at: i64) {
        self.docs.lock().unwrap().push((id.to_string(), at));
    }

    /// `count` documents at one time, named `<prefix>000` on.
    fn add_many(&self, prefix: &str, count: usize, at: i64) {
        let mut docs = self.docs.lock().unwrap();
        for i in 0..count {
            docs.push((format!("{prefix}{i:03}"), at));
        }
    }

    /// The hits a search body asks for. With `tiebreak`, every hit's sort
    /// carries the tiebreaker Elasticsearch adds inside a point in time.
    fn search(&self, body: &Value, tiebreak: bool) -> Vec<Value> {
        let range = range(body);
        let edge = |op: &str| range.get(op).and_then(Value::as_i64);
        let (gte, lt) = (
            edge("gte").unwrap_or(i64::MIN),
            edge("lt").unwrap_or(i64::MAX),
        );
        let newest_first = body.pointer("/sort/0/@timestamp/order") == Some(&json!("desc"));
        let after: Vec<i64> = body
            .get("search_after")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_i64).collect())
            .unwrap_or_default();
        let from = body.get("from").and_then(Value::as_u64).unwrap_or(0) as usize;
        let size = body.get("size").and_then(Value::as_u64).unwrap_or(10) as usize;
        let docs = self.docs.lock().unwrap();
        let mut found: Vec<(usize, &(String, i64))> = docs
            .iter()
            .enumerate()
            .filter(|(_, (_, at))| gte <= *at && *at < lt)
            .collect();
        found.sort_by_key(|(seq, (_, at))| (if newest_first { -*at } else { *at }, *seq));
        found
            .into_iter()
            .filter(|(seq, (_, at))| match after.as_slice() {
                [t] if newest_first => at < t,
                [t] => at > t,
                [t, tie] if newest_first => at < t || (at == t && *seq as i64 > *tie),
                [t, tie] => at > t || (at == t && *seq as i64 > *tie),
                _ => true,
            })
            .skip(from)
            .take(size)
            .map(|(seq, (id, at))| {
                if tiebreak {
                    pit_hit(id, *at, seq as i64)
                } else {
                    hit(id, *at, "INFO", &format!("line {id}"))
                }
            })
            .collect()
    }
}

/// A cluster over one index, `hs-logs`: searches are answered from it, a
/// point in time is opened in the one spelling given (or in none), and
/// the root is refused.
fn cluster(index: &Index, pit: Option<PitApi>) -> Mock {
    let index = index.clone();
    serve(Arc::new(move |r: &Seen| {
        let (open, close) = match pit {
            Some(PitApi::Elasticsearch) => ("/hs-logs/_pit?keep_alive=1m", "/_pit"),
            Some(PitApi::OpenSearch) => (
                "/hs-logs/_search/point_in_time?keep_alive=1m",
                "/_search/point_in_time",
            ),
            None => ("", ""),
        };
        match (r.method.as_str(), r.path.as_str()) {
            (_, "/") => (403, NO_ROOT.to_string()),
            ("POST", "/hs-logs/_search") => (200, page(index.search(&r.body, false))),
            ("GET", "/hs-logs/_mapping") => (200, MAPPING.to_string()),
            ("POST", path) if path == open => (
                200,
                match pit {
                    Some(PitApi::OpenSearch) => r#"{"pit_id":"pit-1"}"#.to_string(),
                    _ => r#"{"id":"pit-1"}"#.to_string(),
                },
            ),
            // Elasticsearch adds a tiebreaker to the sort inside a point
            // in time; OpenSearch does not.
            ("POST", "/_search") if pit.is_some() => (
                200,
                pit_page(index.search(&r.body, pit == Some(PitApi::Elasticsearch))),
            ),
            ("DELETE", path) if path == close => (200, r#"{"succeeded":true}"#.to_string()),
            _ => (400, NO_HANDLER.to_string()),
        }
    }))
}

/// A whole second a few minutes ago, in epoch milliseconds: the engine
/// reads the last 24 hours of the real clock, and the index answers by
/// the time it is asked for, so its documents are dated near now.
fn recent() -> i64 {
    (chrono::Utc::now().timestamp_millis() / 1_000 - 600) * 1_000
}

/// A second that holds 300 documents, with 50 newer ones and 20 older.
fn crowded_second() -> Index {
    let (index, at) = (Index::default(), recent());
    index.add_many("old", 20, at - 1_000);
    index.add_many("mid", 300, at);
    index.add_many("new", 50, at + 1_000);
    index
}

/// Every id the window holds, sorted, and whether any is there twice.
fn held_ids(shared: &Window) -> (Vec<String>, bool) {
    let mut ids: Vec<String> = shared
        .lock()
        .records
        .iter()
        .map(|r| r.field("_id").unwrap_or("").to_string())
        .collect();
    ids.sort();
    let before = ids.len();
    ids.dedup();
    let twice = ids.len() != before;
    (ids, twice)
}

/// Wait until `done` says so, looking fifty times a second.
fn wait_until(what: &str, limit: Duration, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + limit;
    while !done() {
        assert!(Instant::now() < deadline, "waited too long for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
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
    // An index of the pattern without the time field does not fail.
    assert_eq!(
        body["sort"],
        json!([{ "@timestamp": { "order": "desc", "unmapped_type": "date" } }])
    );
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
    let info = sh.elastic.as_ref().expect("what the first read left");
    assert_eq!(info.first_from, from);
    assert_eq!(info.partial, None);
}

/// Follow reads a lag window again each interval: a document that becomes
/// searchable between two polls with a time three seconds older than the
/// newest line held is shown, exactly once. A poll asks from LAG before
/// the newest line, oldest first, in pages of its own size.
#[test]
fn a_document_that_turns_up_late_is_shown_exactly_once() {
    let index = Index::default();
    let now = T + 120_000;
    index.add("a", T + 60_000);
    index.add("b", T + 100_000);
    let mock = cluster(&index, None);
    let es = client(&mock.base);
    let s = search("", 2000);
    runtime().block_on(async {
        let (mut tail, first) = Tail::first(&es, &s, now).await.expect("first");
        assert_eq!(ids(&first.records), ["a", "b"]);
        assert_eq!(tail.newest, T + 100_000);
        assert_eq!(tail.first_from, now - FIRST_WINDOW_MS);
        let quiet = tail.poll(&es, &s, now + 5_000).await.expect("poll");
        assert!(quiet.records.is_empty() && !quiet.more);
        // Between two polls: one three seconds behind the newest line
        // held, and one after it.
        index.add("late", T + 97_000);
        index.add("c", T + 101_000);
        let read = tail.poll(&es, &s, now + 10_000).await.expect("poll");
        assert_eq!(ids(&read.records), ["late", "c"]);
        assert!(!read.more);
        let again = tail.poll(&es, &s, now + 15_000).await.expect("poll");
        assert!(again.records.is_empty(), "exactly once");
        // One that turns up later than the lag is not Follow's any more.
        index.add("too-late", T + 101_000 - LAG_MS - 1);
        let after = tail.poll(&es, &s, now + 20_000).await.expect("poll");
        assert!(after.records.is_empty());
    });
    let bodies = mock.searches();
    assert_eq!(bodies.len(), 5);
    assert_eq!(bound(&bodies[1]), ("gte".into(), T + 100_000 - LAG_MS));
    assert_eq!(
        bodies[1].pointer("/sort/0/@timestamp/order"),
        Some(&json!("asc"))
    );
    assert_eq!(
        bodies[1]["size"],
        json!(POLL_PAGE),
        "a poll's page is its own size, not History Lines"
    );
    assert_eq!(bound(&bodies[3]), ("gte".into(), T + 101_000 - LAG_MS));
    assert!(!mock.asked().iter().any(|a| a.ends_with(" /")));
}

/// A document dated in the future - a shipper's fast clock - is shown
/// once and does not carry Follow ahead of the wall clock: documents with
/// present times still arrive.
#[test]
fn a_future_dated_document_is_shown_once_and_the_present_still_arrives() {
    let index = Index::default();
    let now = T + 120_000;
    index.add("p1", now - 5_000);
    let mock = cluster(&index, None);
    let es = client(&mock.base);
    let s = search("", 2000);
    runtime().block_on(async {
        let (mut tail, first) = Tail::first(&es, &s, now).await.expect("first");
        assert_eq!(ids(&first.records), ["p1"]);
        index.add("ahead", now + 3_600_000);
        let read = tail.poll(&es, &s, now + 5_000).await.expect("poll");
        assert_eq!(ids(&read.records), ["ahead"]);
        index.add("p2", now + 8_000);
        let read = tail.poll(&es, &s, now + 10_000).await.expect("poll");
        assert_eq!(ids(&read.records), ["p2"], "the present still arrives");
        let read = tail.poll(&es, &s, now + 15_000).await.expect("poll");
        assert!(read.records.is_empty(), "the future one is not shown again");
    });
    let bodies = mock.searches();
    // From LAG before now, not before the hour ahead.
    assert_eq!(bound(&bodies[2]), ("gte".into(), now + 10_000 - LAG_MS));
    assert_eq!(bound(&bodies[3]), ("gte".into(), now + 15_000 - LAG_MS));
}

/// What Follow remembers to drop repeats stays as small as the lag
/// window, however long it follows.
#[test]
fn what_follow_remembers_stays_bounded_over_many_polls() {
    let index = Index::default();
    index.add("first", T);
    let mock = cluster(&index, None);
    let es = client(&mock.base);
    let s = search("", 2000);
    runtime().block_on(async {
        let (mut tail, _) = Tail::first(&es, &s, T + 1_000).await.expect("first");
        for round in 0..60i64 {
            let at = T + 5_000 * (round + 1);
            index.add(&format!("r{round}"), at);
            let read = tail.poll(&es, &s, at + 1_000).await.expect("poll");
            assert_eq!(read.records.len(), 1, "round {round}");
            assert!(!read.shortened);
            assert!(tail.remembered() <= 7, "{}", tail.remembered());
        }
    });
}

/// More documents on one millisecond than a page holds: every one of
/// them arrives, once. The page that ends inside the millisecond is
/// continued inside it, by count, and only then past it.
#[test]
fn every_document_of_a_crowded_millisecond_arrives_once() {
    let index = Index::default();
    let now = T + 60_000;
    index.add("x", T + 1_000);
    let mock = cluster(&index, None);
    let es = client(&mock.base);
    let s = search("", 2);
    let all = runtime().block_on(async {
        let (mut tail, first) = Tail::first(&es, &s, now).await.expect("first");
        assert_eq!(ids(&first.records), ["x"]);
        index.add_many("m", 1_200, T + 5_000);
        index.add_many("n", 3, T + 6_000);
        let mut all: Vec<String> = Vec::new();
        for _ in 0..10 {
            let read = tail.poll(&es, &s, now).await.expect("poll");
            assert!(!read.passed_over);
            all.extend(
                read.records
                    .iter()
                    .filter_map(|r| r.field("_id").map(String::from)),
            );
            if !read.more {
                break;
            }
        }
        // And the lag window read again brings none of them twice.
        let again = tail.poll(&es, &s, now).await.expect("poll");
        assert!(again.records.is_empty());
        all
    });
    assert_eq!(all.len(), 1_203);
    let mut unique = all.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), 1_203, "none twice");
    assert_eq!(
        &all[1_200..],
        ["n000", "n001", "n002"],
        "then what is after it"
    );
    // Inside the millisecond the pages go on by count.
    let bodies = mock.searches();
    let inside: Vec<(Value, Value)> = bodies
        .iter()
        .filter(|b| b.get("from").is_some())
        .map(|b| (range(b), b["from"].clone()))
        .collect();
    let at = json!({ "gte": T + 5_000, "lt": T + 5_001, "format": "epoch_millis" });
    assert_eq!(
        &inside[..2],
        [(at.clone(), json!(499)), (at, json!(999))],
        "after the 499 the first page took of it, then 500 more"
    );
}

/// Follow's own page size and bound: what arrives is read 500 documents
/// a page and 20 pages an interval, whatever History Lines is. 12,000
/// documents arriving at once are more than one interval reads: the tab
/// says it is behind, the next interval goes on from where that one
/// stopped, and every document arrives once.
fn follow_drains_what_arrived_over_two_intervals(lines: u32) {
    let index = Index::default();
    let at = recent();
    index.add("seed", at);
    let mock = cluster(&index, None);
    let es = client(&mock.base);
    let s = search("", lines);
    let shared = Arc::new(Window::new(Shared::default()));
    let stop = Arc::new(AtomicBool::new(false));
    let rt = runtime();
    let task = {
        let (es, s, shared, stop) = (es.clone(), s.clone(), shared.clone(), stop.clone());
        rt.spawn(async move {
            let wake = wake();
            engine::follow_elastic(&es, &s, 1, &shared, &stop, &wake).await
        })
    };
    wait_until("the first read", Duration::from_secs(20), || {
        shared.lock().elastic.is_some()
    });
    assert_eq!(shared.lock().records.len(), 1);
    for i in 0..12_000 {
        index.add(&format!("d{i:05}"), at + 1_000 + i / 100);
    }
    let mut was_behind = false;
    wait_until("every document", Duration::from_secs(60), || {
        let sh = shared.lock();
        was_behind |= sh.elastic.as_ref().is_some_and(|e| e.behind);
        sh.records.len() >= 12_001
    });
    stop.store(true, Ordering::Relaxed);
    assert_eq!(rt.block_on(task).expect("the task"), Ok(()));
    let (ids, twice) = held_ids(&shared);
    assert_eq!(ids.len(), 12_001, "History Lines {lines}");
    assert!(!twice, "none twice");
    assert!(was_behind, "an interval that could not read it all said so");
    let bodies = mock.searches();
    assert_eq!(bodies[0]["size"], json!(lines), "the first read");
    assert!(
        bodies[1..].iter().all(|b| b["size"] == json!(POLL_PAGE)),
        "every page of a poll"
    );
}

#[test]
fn follow_drains_across_intervals_with_one_history_line() {
    follow_drains_what_arrived_over_two_intervals(1);
}

#[test]
fn follow_drains_across_intervals_with_ten_thousand_history_lines() {
    follow_drains_what_arrived_over_two_intervals(10_000);
}

/// A partial answer - shards that failed while others answered, as the
/// bench gave one - is said and does not move Follow on: the next poll
/// reads from the same place, what did arrive is not shown twice, and a
/// whole answer takes the note away.
#[test]
fn a_partial_poll_is_said_and_is_read_again_from_the_same_place() {
    let whole = Arc::new(AtomicBool::new(true));
    let flag = whole.clone();
    let mock = serve(Arc::new(move |r: &Seen| {
        let newest_first = r.body.pointer("/sort/0/@timestamp/order") == Some(&json!("desc"));
        let hits = if newest_first {
            vec![hit("a", T + 10_000, "INFO", "first")]
        } else {
            vec![
                hit("a", T + 10_000, "INFO", "first"),
                hit("b", T + 70_000, "INFO", "from the shard that answered"),
            ]
        };
        if flag.load(Ordering::Relaxed) {
            (200, page(hits))
        } else {
            (200, partial_page(hits))
        }
    }));
    let es = client(&mock.base);
    let s = search("", 2000);
    let now = T + 80_000;
    runtime().block_on(async {
        let (mut tail, first) = Tail::first(&es, &s, now).await.expect("first");
        assert_eq!((ids(&first.records), first.partial), (vec!["a"], None));
        assert_eq!(tail.newest, T + 10_000);
        whole.store(false, Ordering::Relaxed);
        let read = tail.poll(&es, &s, now).await.expect("poll");
        assert_eq!(ids(&read.records), ["b"], "what came is shown");
        assert_eq!(read.partial, Some(Partial::Shards(PARTIAL_REASON.into())));
        assert_eq!(tail.newest, T + 10_000, "the cursor did not move");
        let read = tail.poll(&es, &s, now).await.expect("poll");
        assert!(read.records.is_empty(), "and it is not shown twice");
        assert!(read.partial.is_some());
        whole.store(true, Ordering::Relaxed);
        let read = tail.poll(&es, &s, now).await.expect("poll");
        assert_eq!((read.records.len(), read.partial), (0, None));
        assert_eq!(tail.newest, T + 70_000, "a whole answer moves it");
        tail.poll(&es, &s, now).await.expect("poll");
    });
    let from: Vec<i64> = mock.searches()[1..].iter().map(|b| bound(b).1).collect();
    let same = T + 10_000 - LAG_MS;
    assert_eq!(from, [same, same, same, T + 70_000 - LAG_MS]);
}

/// The first read and Load Older show what a partial answer brought and
/// say that it was partial; a search that ran out of time is said too.
#[test]
fn a_partial_first_read_and_load_older_show_what_came_and_say_so() {
    let timed_out = |hits: Vec<Value>| {
        let mut v: Value = serde_json::from_str(&page(hits)).unwrap();
        v["timed_out"] = json!(true);
        v.to_string()
    };
    let mock = serve(Arc::new(move |r: &Seen| {
        let range = range(&r.body);
        match (r.path.as_str(), range.get("lt").is_some()) {
            ("/hs-logs/_search", false) => (
                200,
                partial_page(vec![hit("k1", T + 10_000, "INFO", "kept")]),
            ),
            // Inside the oldest millisecond: nothing more of it.
            ("/hs-logs/_search", true) if range.get("gte").is_some() => (200, page(Vec::new())),
            ("/hs-logs/_search", true) => {
                (200, timed_out(vec![hit("o1", T + 9_000, "INFO", "older")]))
            }
            _ => (400, NO_HANDLER.to_string()),
        }
    }));
    let es = client(&mock.base);
    let s = search("", 100);
    let shared = Window::new(Shared::default());
    let stop = AtomicBool::new(false);
    let rt = runtime();
    rt.block_on(engine::follow_elastic(&es, &s, 0, &shared, &stop, &wake()))
        .expect("a partial read is not a failure");
    {
        let sh = shared.lock();
        assert_eq!(ids(&sh.records), ["k1"], "the lines that came are shown");
        assert_eq!(
            sh.elastic.as_ref().and_then(|e| e.partial.clone()),
            Some(Partial::Shards(PARTIAL_REASON.into()))
        );
    }
    assert_eq!(
        rt.block_on(engine::older_elastic(&es, &s, &shared, &stop)),
        Ok(1)
    );
    let sh = shared.lock();
    assert_eq!(ids(&sh.records), ["o1", "k1"]);
    assert_eq!(
        sh.elastic.as_ref().and_then(|e| e.partial.clone()),
        Some(Partial::TimedOut)
    );
}

/// Load Older: the page before the oldest document held, inside a point
/// in time, put in front with the whole window renumbered. The point in
/// time is opened in Elasticsearch's spelling without the cluster's root
/// being asked, and what the server has is kept for the next click.
#[test]
fn load_older_pages_inside_a_point_in_time_and_renumbers_the_window() {
    let (index, at) = (Index::default(), recent());
    for (id, offset) in [
        ("o1", -3_000),
        ("o2", -2_000),
        ("o3", -1_000),
        ("k1", 0),
        ("k2", 10_000),
    ] {
        index.add(id, at + offset);
    }
    let mock = cluster(&index, Some(PitApi::Elasticsearch));
    let es = client(&mock.base);
    // History Lines of two: a page is two documents.
    let s = search("", 2);
    let shared = Window::new(Shared::default());
    let stop = AtomicBool::new(false);
    let rt = runtime();
    rt.block_on(engine::follow_elastic(&es, &s, 0, &shared, &stop, &wake()))
        .expect("the first read");
    assert_eq!(ids(&shared.lock().records), ["k1", "k2"]);
    assert_eq!(
        rt.block_on(engine::older_elastic(&es, &s, &shared, &stop)),
        Ok(2)
    );
    assert_eq!(
        mock.asked(),
        [
            "POST /hs-logs/_search",
            "POST /hs-logs/_pit?keep_alive=1m",
            "POST /_search",
            "POST /_search",
            "DELETE /_pit",
        ]
    );
    let bodies = mock.searches();
    let (inside, below) = (&bodies[1], &bodies[2]);
    // The rest of the oldest millisecond first, past the one held of it.
    assert_eq!(
        range(inside),
        json!({ "gte": at, "lt": at + 1, "format": "epoch_millis" })
    );
    assert_eq!(inside["from"], json!(1));
    assert_eq!(inside["pit"], json!({ "id": "pit-1", "keep_alive": "1m" }));
    // Then what is before it.
    assert_eq!(bound(below), ("lt".into(), at));
    assert_eq!(below["size"], json!(2));
    assert_eq!(
        below.pointer("/sort/0/@timestamp/order"),
        Some(&json!("desc"))
    );
    let closed = mock.seen.lock().unwrap().last().map(|r| r.body.clone());
    assert_eq!(closed, Some(json!({ "id": "pit-1" })));
    {
        let mut sh = shared.lock();
        assert_eq!(ids(&sh.records), ["o2", "o3", "k1", "k2"]);
        assert_eq!(
            sh.records.iter().map(|r| r.line).collect::<Vec<_>>(),
            [1, 2, 3, 4],
            "the line column still reads in order"
        );
        // The bookmarks follow their lines to the new numbers.
        assert_eq!(std::mem::take(&mut sh.renumber), [(1, 3), (2, 4)]);
        assert_eq!(
            sh.elastic.as_ref().map(|e| e.pit),
            Some(Some(Some(PitApi::Elasticsearch)))
        );
    }
    // The next click goes on to the start, and the one after finds none.
    assert_eq!(
        rt.block_on(engine::older_elastic(&es, &s, &shared, &stop)),
        Ok(1)
    );
    assert_eq!(
        rt.block_on(engine::older_elastic(&es, &s, &shared, &stop)),
        Ok(0)
    );
    assert_eq!(ids(&shared.lock().records), ["o1", "o2", "o3", "k1", "k2"]);
    assert!(!mock.asked().iter().any(|a| a.ends_with(" /")));
}

/// A server without a point in time refuses both spellings, once: Load
/// Older pages by time, and the next click does not ask again.
#[test]
fn a_server_without_a_point_in_time_is_paged_by_time_and_asked_once() {
    let (index, at) = (Index::default(), recent());
    for (id, offset) in [("o1", -2_000), ("o2", -1_000), ("k1", 0)] {
        index.add(id, at + offset);
    }
    let mock = cluster(&index, None);
    let es = client(&mock.base);
    let s = search("", 1);
    let shared = Window::new(Shared::default());
    let stop = AtomicBool::new(false);
    let rt = runtime();
    rt.block_on(engine::follow_elastic(&es, &s, 0, &shared, &stop, &wake()))
        .expect("the first read");
    assert_eq!(
        rt.block_on(engine::older_elastic(&es, &s, &shared, &stop)),
        Ok(1)
    );
    assert_eq!(
        mock.asked(),
        [
            "POST /hs-logs/_search",
            "POST /hs-logs/_pit?keep_alive=1m",
            "POST /hs-logs/_search/point_in_time?keep_alive=1m",
            "POST /hs-logs/_search",
            "POST /hs-logs/_search",
        ]
    );
    assert_eq!(
        shared.lock().elastic.as_ref().map(|e| e.pit),
        Some(Some(None))
    );
    let asked = mock.asked().len();
    assert_eq!(
        rt.block_on(engine::older_elastic(&es, &s, &shared, &stop)),
        Ok(1)
    );
    assert!(
        mock.asked()[asked..]
            .iter()
            .all(|a| a == "POST /hs-logs/_search"),
        "no point in time is asked for again: {:?}",
        &mock.asked()[asked..]
    );
    assert_eq!(ids(&shared.lock().records), ["o1", "o2", "k1"]);
}

/// OpenSearch's spelling is found by trying it when Elasticsearch's is
/// refused, used for the close too, and kept.
#[test]
fn opensearchs_point_in_time_is_found_and_kept() {
    let (index, at) = (Index::default(), recent());
    for (id, offset) in [("o1", -2_000), ("o2", -1_000), ("k1", 0)] {
        index.add(id, at + offset);
    }
    let mock = cluster(&index, Some(PitApi::OpenSearch));
    let es = client(&mock.base);
    let s = search("", 1);
    let shared = Window::new(Shared::default());
    let stop = AtomicBool::new(false);
    let rt = runtime();
    rt.block_on(engine::follow_elastic(&es, &s, 0, &shared, &stop, &wake()))
        .expect("the first read");
    for _ in 0..2 {
        assert_eq!(
            rt.block_on(engine::older_elastic(&es, &s, &shared, &stop)),
            Ok(1)
        );
    }
    let open = "POST /hs-logs/_search/point_in_time?keep_alive=1m";
    assert_eq!(
        mock.asked(),
        [
            "POST /hs-logs/_search",
            "POST /hs-logs/_pit?keep_alive=1m",
            open,
            "POST /_search",
            "POST /_search",
            "DELETE /_search/point_in_time",
            // The second click knows which.
            open,
            "POST /_search",
            "POST /_search",
            "DELETE /_search/point_in_time",
        ]
    );
    let closed = mock.seen.lock().unwrap().last().map(|r| r.body.clone());
    assert_eq!(closed, Some(json!({ "pit_id": ["pit-1"] })));
    assert_eq!(ids(&shared.lock().records), ["o1", "o2", "k1"]);
}

/// Load Older cannot get stuck on a crowded second. With second-precision
/// times a whole second's documents share one millisecond: 300 of them,
/// History Lines of 100, and a server without a point in time. Each click
/// brings the next hundred from inside that second, and the third goes on
/// below it; no document is lost and none comes twice.
#[test]
fn a_crowded_second_is_read_back_whole_without_a_point_in_time() {
    crowded_second_is_read_back_whole(None);
}

/// The same second inside a point in time, in each product's spelling.
#[test]
fn a_crowded_second_is_read_back_whole_inside_a_point_in_time() {
    crowded_second_is_read_back_whole(Some(PitApi::Elasticsearch));
    crowded_second_is_read_back_whole(Some(PitApi::OpenSearch));
}

fn crowded_second_is_read_back_whole(pit: Option<PitApi>) {
    let index = crowded_second();
    let mock = cluster(&index, pit);
    let es = client(&mock.base);
    let s = search("", 100);
    let shared = Window::new(Shared::default());
    let stop = AtomicBool::new(false);
    let rt = runtime();
    rt.block_on(engine::follow_elastic(&es, &s, 0, &shared, &stop, &wake()))
        .expect("the first read");
    assert_eq!(shared.lock().records.len(), 100, "{pit:?}");
    let mut added = Vec::new();
    for _ in 0..4 {
        added.push(rt.block_on(engine::older_elastic(&es, &s, &shared, &stop)));
    }
    assert_eq!(added, [Ok(100), Ok(100), Ok(70), Ok(0)], "{pit:?}");
    let (ids, twice) = held_ids(&shared);
    assert_eq!(ids.len(), 370, "every document is reached ({pit:?})");
    assert!(!twice, "none comes twice ({pit:?})");
    let sh = shared.lock();
    assert!(
        sh.records.windows(2).all(|w| w[0].ts <= w[1].ts),
        "in time order ({pit:?})"
    );
    assert_eq!(
        sh.elastic.as_ref().map(|e| e.passed_over),
        Some(false),
        "nothing had to be passed over ({pit:?})"
    );
    assert!(!mock.asked().iter().any(|a| a.ends_with(" /")));
}

/// A first read that finds nothing in its 24 hours leaves the window
/// empty - after asking the query alone, which the server parses only
/// where a shard is searched (BUG-0135), and whether the pattern has the
/// time field at all - and Load Older reads the documents before that
/// window.
#[test]
fn an_empty_first_read_leaves_load_older_the_documents_before_it() {
    let (index, at) = (Index::default(), recent() - 2 * FIRST_WINDOW_MS);
    index.add("o1", at);
    index.add("o2", at + 1_000);
    let mock = cluster(&index, None);
    let es = client(&mock.base);
    let s = search("", 2000);
    let shared = Window::new(Shared::default());
    let stop = AtomicBool::new(false);
    let rt = runtime();
    rt.block_on(engine::follow_elastic(&es, &s, 0, &shared, &stop, &wake()))
        .expect("an empty read is not a failure");
    assert_eq!(
        mock.asked(),
        [
            "POST /hs-logs/_search",
            "POST /hs-logs/_search",
            "GET /hs-logs/_mapping"
        ]
    );
    let probe = &mock.searches()[1];
    assert_eq!(probe["size"], 0);
    assert!(probe.pointer("/query/bool/filter").is_none(), "no range");
    let from = {
        let sh = shared.lock();
        assert!(sh.records.is_empty());
        assert_eq!(sh.status, Status::Done);
        sh.elastic
            .as_ref()
            .expect("the window's start is kept")
            .first_from
    };
    assert_eq!(
        rt.block_on(engine::older_elastic(&es, &s, &shared, &stop)),
        Ok(2)
    );
    assert_eq!(bound(mock.searches().last().unwrap()), ("lt".into(), from));
    assert_eq!(ids(&shared.lock().records), ["o1", "o2"]);
}

/// The errors of §5: a bad query and a missing index in the server's own
/// words; a pattern that matches no index and a time field no index of
/// the pattern has, which the server answers without an error.
#[test]
fn a_refusal_is_the_servers_sentence_and_what_it_does_not_refuse_is_named() {
    let empty = r#"{"took":1,"timed_out":false,"_shards":{"total":1,"successful":1,"skipped":0,"failed":0},"hits":{"max_score":null,"hits":[]}}"#;
    let mock = serve(Arc::new(move |r: &Seen| {
        match r.path.as_str() {
        "/hs-logs/_search" => (400, BAD_QUERY.to_string()),
        "/nope-none/_search" => (404, NO_INDEX.to_string()),
        "/nope-*/_search" => (200, NO_SHARDS.to_string()),
        // As the bench answers a sort and a range on a field it has not.
        "/hs-orders/_search" | "/hs-products/_search" => (200, empty.to_string()),
        "/hs-orders/_mapping" => (
            200,
            r#"{"hs-orders":{"mappings":{"properties":{"created":{"type":"date","format":"yyyy-MM-dd"},"customer":{"type":"keyword"}}}}}"#.to_string(),
        ),
        // A key that may not read the mapping.
        "/hs-products/_mapping" => (403, NO_ROOT.to_string()),
        _ => (404, "{}".to_string()),
    }
    }));
    let es = client(&mock.base);
    let rt = runtime();
    let read = |index: &str, query: &str, time_field: &str| {
        let s = Search::new(index, query, time_field, 100).expect("search");
        let shared = Window::new(Shared::default());
        let stop = AtomicBool::new(false);
        let out = rt.block_on(engine::follow_elastic(&es, &s, 0, &shared, &stop, &wake()));
        assert!(shared.lock().records.is_empty());
        out
    };
    assert_eq!(
        read("hs-logs", "level:(", "@timestamp"),
        Err(Failure::Said(
            "Failed to parse query [level:(] (query_shard_exception)".into()
        ))
    );
    assert_eq!(
        read("nope-none", "", "@timestamp"),
        Err(Failure::Said(
            "no such index [nope-none] (index_not_found_exception)".into()
        ))
    );
    assert_eq!(read("nope-*", "", "@timestamp"), Err(Failure::NoIndex));
    assert_eq!(
        read("hs-orders", "", "nofield"),
        Err(Failure::NoTimeField("nofield".into()))
    );
    // The field is there: an empty window is only an empty window.
    assert_eq!(read("hs-orders", "", "created"), Ok(()));
    // And where the mapping cannot be read, nothing is claimed.
    assert_eq!(read("hs-products", "", "nofield"), Ok(()));
}

/// BUG-0135: a shard with nothing in the first read's 24 hours is skipped
/// before the query is parsed, so a bad query answered "no document
/// matches" - as the bench answers `level:(error AND` on `hs-logs`, whose
/// documents are all older. An empty first read asks the query alone, and
/// the server's parse error is the tab's error.
#[test]
fn an_empty_first_read_with_a_bad_query_is_the_servers_refusal() {
    let empty = r#"{"took":1,"timed_out":false,"_shards":{"total":1,"successful":1,"skipped":0,"failed":0},"hits":{"max_score":null,"hits":[]}}"#;
    let mock = serve(Arc::new(move |r: &Seen| match r.path.as_str() {
        "/hs-logs/_search" if r.body.pointer("/query/bool/filter").is_some() => {
            (200, empty.to_string())
        }
        "/hs-logs/_search"
            if r.body.pointer("/query/query_string/query") == Some(&Value::from("level:(")) =>
        {
            (400, BAD_QUERY.to_string())
        }
        "/hs-logs/_search" => (200, empty.to_string()),
        "/hs-logs/_mapping" => (
            200,
            r#"{"hs-logs":{"mappings":{"properties":{"@timestamp":{"type":"date"}}}}}"#.to_string(),
        ),
        _ => (404, "{}".to_string()),
    }));
    let es = client(&mock.base);
    let rt = runtime();
    let read = |query: &str| {
        let s = Search::new("hs-logs", query, "@timestamp", 100).expect("search");
        let shared = Window::new(Shared::default());
        let stop = AtomicBool::new(false);
        rt.block_on(engine::follow_elastic(&es, &s, 0, &shared, &stop, &wake()))
    };
    assert_eq!(
        read("level:("),
        Err(Failure::Said(
            "Failed to parse query [level:(] (query_shard_exception)".into()
        ))
    );
    // A query the server takes is an empty window, as before.
    assert_eq!(read("level:error"), Ok(()));
}

/// A query that starts with `{` is sent as Query DSL, as it is; one that
/// is not an object is refused before anything is asked.
#[test]
fn a_query_that_starts_with_a_brace_is_sent_as_query_dsl() {
    let index = Index::default();
    index.add("a", T - 1_000);
    let mock = cluster(&index, None);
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
fn a_read_in_flight_when_the_tab_stops_is_dropped() {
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

/// An answer that arrives after the stop is dropped too: the tab stops
/// while the server is answering, the answer comes back whole, and none
/// of it is fed - the window may already be another read's.
#[test]
fn an_answer_that_arrives_after_the_stop_is_not_fed() {
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    let mock = serve(Arc::new(move |_: &Seen| {
        // The tab stops just before the server answers.
        flag.store(true, Ordering::Relaxed);
        (200, page(vec![hit("late", T + 1_000, "INFO", "too late")]))
    }));
    let es = client(&mock.base);
    let s = search("", 2000);
    let shared = Window::new(Shared::default());
    let out = runtime().block_on(engine::follow_elastic(&es, &s, 5, &shared, &stop, &wake()));
    assert_eq!(out, Ok(()));
    assert_eq!(mock.asked(), ["POST /hs-logs/_search"], "it was answered");
    let sh = shared.lock();
    assert!(sh.records.is_empty(), "and nothing of the answer was fed");
    assert_eq!(sh.elastic, None);
    assert!(!matches!(sh.status, Status::Failed(_) | Status::Done));
}

/// Load Older stops with its tab too, and the point in time it opened is
/// closed behind it rather than left to expire.
#[test]
fn a_stopped_load_older_closes_its_point_in_time() {
    let mock = serve(Arc::new(|r: &Seen| {
        match (r.method.as_str(), r.path.as_str()) {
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

/// A search inside the point in time that the server refuses: the point
/// in time is closed before the refusal is handed on.
#[test]
fn a_point_in_time_is_closed_when_a_page_inside_it_is_refused() {
    let mock = serve(Arc::new(|r: &Seen| {
        match (r.method.as_str(), r.path.as_str()) {
            ("POST", "/hs-logs/_search") => {
                (200, page(vec![hit("k1", T + 10_000, "INFO", "kept")]))
            }
            ("POST", "/hs-logs/_pit?keep_alive=1m") => (200, r#"{"id":"pit-1"}"#.to_string()),
            ("POST", "/_search") => (400, BAD_QUERY.to_string()),
            ("DELETE", "/_pit") => (200, r#"{"succeeded":true,"num_freed":1}"#.to_string()),
            _ => (404, NO_INDEX.to_string()),
        }
    }));
    let es = client(&mock.base);
    let s = search("", 100);
    let shared = Window::new(Shared::default());
    let stop = AtomicBool::new(false);
    let rt = runtime();
    rt.block_on(engine::follow_elastic(&es, &s, 0, &shared, &stop, &wake()))
        .expect("the first read");
    assert_eq!(
        rt.block_on(engine::older_elastic(&es, &s, &shared, &stop)),
        Err(Failure::Said(
            "Failed to parse query [level:(] (query_shard_exception)".into()
        ))
    );
    assert_eq!(
        mock.asked(),
        [
            "POST /hs-logs/_search",
            "POST /hs-logs/_pit?keep_alive=1m",
            "POST /_search",
            "DELETE /_pit",
        ]
    );
    assert_eq!(ids(&shared.lock().records), ["k1"]);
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
