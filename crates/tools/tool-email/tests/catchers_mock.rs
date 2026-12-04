//! MailCatcher and MailHog against recorded answers on a local mock
//! server (FEAT-0151). The answers were captured from the bench's
//! sj26/mailcatcher 0.11.0 and mailhog/mailhog 1.0.1 holding the seed's
//! samples on 2026-12-04, trimmed to one or two messages; the tests prove
//! the providers call those endpoints and map those answers into the
//! shared types. `mailcatcher_live.rs` and `mailhog_live.rs` check the
//! running servers.

use std::time::Duration;

use hs_core::service_auth::Auth;
use hs_core::service_http::Tls;
use tool_email::profile::ConnectConfig;
use tool_email::provider::{self, ListQuery, Product, ReadFlag};

mod common;

use common::serve;

fn config(kind: &str, url: &str) -> ConnectConfig {
    ConnectConfig {
        kind: kind.into(),
        url: url.into(),
        auth: Auth::None,
        tls: Tls::default(),
        timeout: Duration::from_secs(5),
        mailboxes: Vec::new(),
    }
}

fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("runtime")
}

fn q(start: u64, limit: u64, search: &str) -> ListQuery {
    ListQuery {
        start,
        limit,
        search: search.into(),
        mailbox: String::new(),
    }
}

/// `GET /messages`, oldest first, as the bench's MailCatcher answered it.
const MC_LIST: &str = r#"[
 {"id":1,"sender":"<noreply@bench.test> size=384","recipients":["<ada@bench.test>"],"subject":"Welcome to the bench","size":"384","created_at":"2026-12-04 14:18:23"},
 {"id":3,"sender":"<noreply@bench.test> size=779","recipients":["<ada@bench.test>"],"subject":"Invoice 2026-0042 attached","size":"779","created_at":"2026-12-04 14:18:23"},
 {"id":6,"sender":"<noreply@bench.test> size=500","recipients":["<ada@bench.test>"],"subject":"Reset your password","size":"500","created_at":"2026-12-04 14:18:24"}
]"#;

/// `GET /messages/1.source`.
const MC_SOURCE: &str = "From: HyperStack Bench <noreply@bench.test>\r\nTo: ada@bench.test\r\nSubject: Welcome to the bench\r\nDate: Fri, 04 Dec 2026 14:18:23 -0000\r\nMessage-ID: <w1@bench.test>\r\nContent-Type: text/plain; charset=\"utf-8\"\r\nMIME-Version: 1.0\r\n\r\nHello Ada,\r\n\r\nThis is a plain text message from the HyperStack bench.\r\n";

#[test]
fn mailcatcher_lists_everything_and_pages_and_searches_it_here() {
    rt().block_on(async {
        let (url, seen) = serve(vec![
            ("/messages", 200, MC_LIST.into()),
            ("/messages/1.source", 200, MC_SOURCE.into()),
        ])
        .await;
        let p = provider::open(&config("mailcatcher", &url)).expect("opens");
        assert_eq!(p.product(), Product::MailCatcher);
        assert_eq!(p.caps().read_flag, ReadFlag::None);
        let info = p.info().await.expect("info");
        assert_eq!(
            (info.product.as_str(), info.version.as_str()),
            ("MailCatcher", "")
        );
        assert_eq!(info.messages, Some(3));
        let page = p.list(&q(0, 2, "")).await.expect("list");
        assert_eq!(
            page.messages
                .iter()
                .map(|m| m.id.as_str())
                .collect::<Vec<_>>(),
            ["6", "3"],
            "newest first, two to a page"
        );
        assert_eq!((page.matched, page.total, page.unread), (3, 3, None));
        assert_eq!(page.messages[0].from.address, "noreply@bench.test");
        let found = p.list(&q(0, 50, "invoice")).await.expect("search");
        assert_eq!(found.matched, 1);
        let m = p.message("1").await.expect("message");
        assert_eq!(m.subject, "Welcome to the bench");
        assert!(m.text.contains("plain text message"));
        assert_eq!(m.undecoded, None);
        // Headers and the raw source come from the same read.
        p.headers("1").await.expect("headers");
        p.raw("1").await.expect("raw");
        let sources = seen
            .lock()
            .iter()
            .filter(|s| s.path == "/messages/1.source")
            .count();
        assert_eq!(sources, 1, "the source is read once");
        assert_eq!(
            p.rendered_url("1").as_deref(),
            Some(format!("{url}/messages/1.html").as_str())
        );
        p.delete(&["3".to_string()]).await.expect("delete");
        p.delete_all("").await.expect("delete all");
        let writes: Vec<(String, String)> = seen
            .lock()
            .iter()
            .filter(|s| s.method == "DELETE")
            .map(|s| (s.method.clone(), s.path.clone()))
            .collect();
        assert_eq!(
            writes,
            [
                ("DELETE".to_string(), "/messages/3".to_string()),
                ("DELETE".to_string(), "/messages".to_string())
            ]
        );
    });
}

/// `GET /api/v2/messages` with one item, as the bench's MailHog answered.
fn mh_page(total: u64) -> String {
    format!(
        r#"{{"total":{total},"count":1,"start":0,"items":[{{"ID":"Jfik3f=@mailhog.example","From":{{"Relays":null,"Mailbox":"noreply","Domain":"bench.test","Params":""}},"Created":"2026-12-04T14:18:24.172206052Z","Content":{{"Size":383}},"Raw":{{"Data":"From: HyperStack Bench <noreply@bench.test>\r\nTo: ada@bench.test\r\nCc: barbara@bench.test\r\nSubject: Welcome to the bench\r\nDate: Fri, 04 Dec 2026 14:18:24 -0000\r\nContent-Type: text/plain; charset=\"utf-8\"\r\nMIME-Version: 1.0\r\n\r\nHello Ada,\r\n"}}}}]}}"#
    )
}

#[test]
fn mailhog_pages_and_searches_with_v2_and_reads_the_raw_source() {
    rt().block_on(async {
        let (url, seen) = serve(vec![
            ("/api/v2/messages", 200, mh_page(6)),
            ("/api/v2/search", 200, mh_page(1)),
            (
                "/api/v1/messages/Jfik3f%3D%40mailhog.example",
                200,
                r#"{"ID":"Jfik3f=@mailhog.example","Raw":{"Data":"Subject: Welcome to the bench\r\nTo: ada@bench.test\r\n\r\nHello Ada,\r\n"}}"#.into(),
            ),
        ])
        .await;
        let p = provider::open(&config("mailhog", &url)).expect("opens");
        assert!(!p.caps().rendered_html);
        let page = p.list(&q(10, 5, "")).await.expect("list");
        assert_eq!((page.matched, page.total), (6, 6));
        let m = &page.messages[0];
        assert_eq!(m.id, "Jfik3f=@mailhog.example");
        assert_eq!(m.subject, "Welcome to the bench");
        assert_eq!(m.cc[0].address, "barbara@bench.test", "Cc from the headers");
        assert_eq!((m.size, m.read), (383, None));
        let found = p.list(&q(0, 50, "to:barbara@bench.test")).await.expect("search");
        assert_eq!((found.matched, found.total), (1, 6), "the search's count, the mailbox's");
        let msg = p.message("Jfik3f=@mailhog.example").await.expect("message");
        assert!(msg.text.contains("Hello Ada"));
        assert_eq!(p.rendered_url("x"), None);
        let paths: Vec<String> = seen.lock().iter().map(|s| s.path.clone()).collect();
        assert!(paths.contains(&"/api/v2/messages?start=10&limit=5".to_string()), "{paths:?}");
        assert!(
            paths.contains(
                &"/api/v2/search?kind=to&query=barbara%40bench.test&start=0&limit=50".to_string()
            ),
            "{paths:?}"
        );
    });
}

#[test]
fn an_older_mailhog_without_v2_is_listed_by_v1_and_paged_here() {
    rt().block_on(async {
        let v1 = r#"[
          {"ID":"a","Created":"2026-12-04T14:18:24Z","Raw":{"Data":"Subject: older\r\n\r\nx"}},
          {"ID":"b","Created":"2026-12-04T14:19:24Z","Raw":{"Data":"Subject: newer\r\n\r\nx"}}
        ]"#;
        let (url, _) = serve(vec![
            ("/api/v2/", 404, "404 page not found".into()),
            ("/api/v1/messages", 200, v1.into()),
        ])
        .await;
        let p = provider::open(&config("mailhog", &url)).expect("opens");
        assert_eq!(p.info().await.expect("info").messages, Some(2));
        let page = p.list(&q(0, 50, "")).await.expect("list");
        assert_eq!(page.messages[0].subject, "newer", "newest first");
        let found = p.list(&q(0, 50, "older")).await.expect("search here");
        assert_eq!(found.matched, 1);
    });
}
