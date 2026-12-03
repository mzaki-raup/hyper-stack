//! The Elasticsearch source against a real cluster (docs/tools/elk.md §5;
//! FEAT-0168). It skips itself without `HS_ELASTIC`:
//!
//! ```text
//! HS_ELASTIC=http://<host>:9200|elastic|<password> cargo test -p tool-logs --test elastic_live
//! ```
//!
//! The server is the bench's (`bench/README.md`, profile `elk`), and the
//! index is its `hs-logs`: 360 lines from 2026-11-01 on, one every 24
//! minutes, with fixed ids. The seed's dates are fixed, so "now" is given
//! as the midnight after its last line; read at today's date the first
//! read's 24 hours hold none of them.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use hs_core::elastic::{Elastic, ElasticConfig, PitApi};
use hs_core::service_auth::Auth;
use hs_core::service_http::Tls;
use tool_logs::elastic::{self, Failure, OlderFrom, Search, Tail};
use tool_logs::engine::{self, Shared, Status};
use tool_logs::parse::{Level, Record};

/// 2026-11-07T00:00:00Z, the midnight after the seed's last line.
const SEED_END: i64 = 1_794_009_600_000;

fn bench() -> Option<Arc<Elastic>> {
    let spec = std::env::var("HS_ELASTIC").ok()?;
    let mut parts = spec.splitn(3, '|');
    let (url, user, password) = (parts.next()?, parts.next()?, parts.next()?);
    Some(Arc::new(
        Elastic::new(ElasticConfig {
            url: url.trim_end_matches('/').to_string(),
            auth: Auth::Password {
                user: user.to_string(),
                password: password.to_string(),
            },
            tls: Tls::default(),
            timeout: Duration::from_secs(30),
            index_pattern: String::new(),
        })
        .expect("client"),
    ))
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("runtime")
}

fn millis(r: &Record) -> i64 {
    r.ts.map(|t| t.timestamp_millis()).unwrap_or(0)
}

/// Everything a query matches, read as the tab reads it: the first read,
/// then Load Older page by page until a page comes back empty. Oldest
/// first. What the first Load Older finds of the server's point in time
/// is kept for the next, as the tab keeps it.
async fn read_all(es: &Arc<Elastic>, search: &Search) -> Vec<Record> {
    let (_, first) = Tail::first(es, search, SEED_END).await.expect("first read");
    assert_eq!(first.partial, None);
    let mut all = first.records;
    let mut pit = None;
    for _ in 0..50 {
        let (from, held): (OlderFrom, HashSet<(String, String)>) = match all.first() {
            Some(oldest) => (
                OlderFrom::Oldest(millis(oldest)),
                all.iter()
                    .filter(|r| millis(r) == millis(oldest))
                    .filter_map(elastic::key_of)
                    .collect(),
            ),
            None => (
                OlderFrom::Before(SEED_END - elastic::FIRST_WINDOW_MS),
                HashSet::new(),
            ),
        };
        let mut page = elastic::older(es, search, from, &held, pit)
            .await
            .expect("an older page");
        assert_eq!(page.partial, None);
        assert!(!page.passed_over);
        // The bench is Elasticsearch 8: it has a point in time.
        assert_eq!(page.pit, Some(PitApi::Elasticsearch));
        pit = Some(page.pit);
        if page.records.is_empty() {
            break;
        }
        page.records.append(&mut all);
        all = page.records;
    }
    all
}

#[test]
fn the_bench_log_is_read_whole_page_by_page() {
    let Some(es) = bench() else {
        return;
    };
    let rt = runtime();
    // A page of a hundred lines.
    let search = Search::new("hs-logs", "", "@timestamp", 100).expect("search");
    rt.block_on(async {
        // The first read: the seed's last day, a line every 24 minutes.
        let (tail, first) = Tail::first(&es, &search, SEED_END)
            .await
            .expect("first read");
        let first = first.records;
        assert_eq!(first.len(), 60);
        assert_eq!(tail.newest, millis(&first[59]));
        assert!(first.windows(2).all(|w| millis(&w[0]) <= millis(&w[1])));
        let newest = &first[59];
        assert_eq!(newest.field("_id"), Some("log-0359"));
        assert_eq!(newest.field("_index"), Some("hs-logs"));
        assert!(newest.level.is_some(), "every seeded line has a level");
        assert_eq!(newest.field("message"), Some(newest.raw.as_str()));
        assert!(newest.field("trace_id").is_some());

        // Then the pages before it, to the first line.
        let all = read_all(&es, &search).await;
        assert_eq!(all.len(), 360, "360 records read");
        let ids: HashSet<&str> = all.iter().filter_map(|r| r.field("_id")).collect();
        assert_eq!(ids.len(), 360, "no document twice");
        assert_eq!(all[0].field("_id"), Some("log-0000"));
        assert!(all.windows(2).all(|w| millis(&w[0]) <= millis(&w[1])));

        // A level filter: only its lines come, and as many as the server
        // counts.
        let errors = Search::new("hs-logs", "level:ERROR", "@timestamp", 100).expect("search");
        let read = read_all(&es, &errors).await;
        let counted = elastic::count(&es, &errors, SEED_END).await.expect("count");
        assert!(counted.total > 0 && counted.total < 360);
        assert_eq!(read.len() as u64, counted.total);
        assert!(read.iter().all(|r| r.level == Some(Level::Error)));
        // The same as Query DSL.
        let dsl = Search::new(
            "hs-logs",
            r#"{ "term": { "level": "ERROR" } }"#,
            "@timestamp",
            100,
        )
        .expect("search");
        assert_eq!(
            elastic::count(&es, &dsl, SEED_END)
                .await
                .expect("count")
                .total,
            counted.total
        );

        // The pattern's date fields, for the form's Time Field.
        let mapping = es.mapping("hs-logs").await.expect("mapping");
        assert_eq!(elastic::date_fields(&mapping), ["@timestamp"]);
    });
}

/// The engine against the real server, at today's date: whatever the
/// first read finds, Load Older puts a page of older lines in front of it.
#[test]
fn load_older_reads_the_bench_log_back_from_today() {
    let Some(es) = bench() else {
        return;
    };
    let search = Search::new("hs-*", "_index:hs-logs", "@timestamp", 100).expect("search");
    let shared = parking_lot::Mutex::new(Shared::default());
    let stop = AtomicBool::new(false);
    let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(|| {});
    runtime().block_on(async {
        engine::follow_elastic(&es, &search, 0, &shared, &stop, &wake)
            .await
            .expect("the first read");
        let held = shared.lock().records.len();
        assert_eq!(shared.lock().status, Status::Done);
        // The seed is fixed in November 2026: read later than its last
        // day, the first read holds none of it and two pages are whole.
        let room = (360 - held).min(100);
        assert_eq!(
            engine::older_elastic(&es, &search, &shared, &stop).await,
            Ok(room)
        );
        let sh = shared.lock();
        assert_eq!(sh.records.len(), held + room);
        assert!(
            sh.records
                .iter()
                .enumerate()
                .all(|(i, r)| r.line == (i + 1) as u64),
            "the window is renumbered"
        );
        assert!(
            sh.records
                .windows(2)
                .all(|w| millis(&w[0]) <= millis(&w[1]))
        );
    });
}

#[test]
fn the_bench_says_what_is_wrong_with_a_source() {
    let Some(es) = bench() else {
        return;
    };
    let rt = runtime();
    let read = |index: &str, query: &str, time_field: &str| {
        let s = Search::new(index, query, time_field, 10).expect("search");
        rt.block_on(Tail::first(&es, &s, SEED_END))
            .map(|(_, r)| r.records.len())
    };
    assert_eq!(read("hs-nope-*", "", "@timestamp"), Err(Failure::NoIndex));
    let missing = read("hs-nope-none", "", "@timestamp").unwrap_err();
    assert!(
        matches!(&missing, Failure::Said(e) if e.starts_with("no such index")),
        "{missing:?}"
    );
    let bad = read("hs-logs", "level:(", "@timestamp").unwrap_err();
    assert!(
        matches!(&bad, Failure::Said(e) if e.starts_with("Failed to parse query")),
        "{bad:?}"
    );
    // A time field no index of the pattern has: the server answers an
    // empty page for it, and the mapping says why.
    assert_eq!(
        read("hs-logs", "", "no_such_time"),
        Err(Failure::NoTimeField("no_such_time".into()))
    );
    // A pattern some of whose indices lack the time field is whole, not
    // partial: they have no document the range could match.
    let mixed = Search::new("hs-*", "", "@timestamp", 10).expect("search");
    let (_, first) = rt
        .block_on(Tail::first(&es, &mixed, SEED_END))
        .expect("first read");
    assert_eq!((first.records.len(), first.partial), (10, None));
}
