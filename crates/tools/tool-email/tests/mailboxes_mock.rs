//! smtp4dev and Inbucket, the servers with mailboxes, against recorded
//! answers on a local mock server (FEAT-0152). The answers were captured
//! from the bench's rnwood/smtp4dev 3.16.1 and inbucket/inbucket 3.2.0
//! holding the seed's samples on 2026-12-04, trimmed; the tests prove the
//! providers call those endpoints - mailbox, page, search, read flag,
//! delete - and map those answers into the shared types.

use std::time::Duration;

use hs_core::service_auth::Auth;
use hs_core::service_http::Tls;
use tool_email::profile::ConnectConfig;
use tool_email::provider::{self, ListQuery, Mailboxes, ReadFlag};

mod common;

use common::serve;

fn config(kind: &str, url: &str, mailboxes: &[&str]) -> ConnectConfig {
    ConnectConfig {
        kind: kind.into(),
        url: url.into(),
        auth: Auth::None,
        tls: Tls::default(),
        timeout: Duration::from_secs(5),
        mailboxes: mailboxes.iter().map(|m| m.to_string()).collect(),
    }
}

fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("runtime")
}

fn q(start: u64, limit: u64, search: &str, mailbox: &str) -> ListQuery {
    ListQuery {
        start,
        limit,
        search: search.into(),
        mailbox: mailbox.into(),
    }
}

const SMTP4DEV_PAGE: &str = r#"{"results":[{"isRelayed":false,"deliveredTo":"ada@bench.test","id":"b6a61bcf-1f99-429e-8334-141058bd3e91","from":"noreply@bench.test","to":["ada@bench.test"],"receivedDate":"2026-12-04T14:18:26.574332Z","subject":"Reset your password","attachmentCount":0,"isUnread":true,"hasWarnings":false}],"currentPage":2,"pageCount":3,"pageSize":2,"rowCount":6,"firstRowOnPage":3,"lastRowOnPage":4}"#;

#[test]
fn smtp4dev_pages_a_mailbox_by_number_and_sets_its_read_flag() {
    rt().block_on(async {
        let (url, seen) = serve(vec![
            ("/api/Version", 200, r#"{"version":"3.16.1.0","infoVersion":"3.16.1+9fac83c"}"#.into()),
            ("/api/Mailboxes", 200, r#"[{"id":"f527","name":"Default","mailboxFolders":[]},{"id":"a1","name":"Ops","mailboxFolders":[]}]"#.into()),
            ("/api/Messages", 200, SMTP4DEV_PAGE.into()),
        ])
        .await;
        let p = provider::open(&config("smtp4dev", &url, &[])).expect("opens");
        let caps = p.caps();
        assert_eq!(caps.mailboxes, Mailboxes::Listed);
        assert_eq!(caps.read_flag, ReadFlag::ReadOnly);
        assert!(!caps.rendered_html, "its HTML comes as text/plain");
        assert_eq!(p.info().await.expect("info").version, "3.16.1");
        assert_eq!(p.mailboxes().await.expect("listed"), ["Default", "Ops"]);
        let page = p.list(&q(2, 2, "", "")).await.expect("list");
        assert_eq!(page.mailbox, "Default", "the server's first mailbox");
        assert_eq!((page.matched, page.total), (6, 6));
        let m = &page.messages[0];
        assert_eq!((m.read, m.attachments), (Some(false), 0));
        p.list(&q(0, 50, "Reset", "Ops")).await.expect("search");
        let id = "b6a61bcf-1f99-429e-8334-141058bd3e91".to_string();
        p.mark(std::slice::from_ref(&id), true).await.expect("mark read");
        assert!(p.mark(std::slice::from_ref(&id), false).await.is_err(), "set only");
        p.delete(std::slice::from_ref(&id)).await.expect("delete");
        p.delete_all("Ops").await.expect("delete all");
        assert_eq!(p.rendered_url(&id), None);
        let seen: Vec<(String, String)> = seen
            .lock()
            .iter()
            .map(|s| (s.method.clone(), s.path.clone()))
            .collect();
        for want in [
            ("GET", "/api/Messages?mailboxName=Default&page=2&pageSize=2"),
            ("GET", "/api/Messages?mailboxName=Ops&page=1&pageSize=50&searchTerms=Reset"),
            ("POST", "/api/Messages/b6a61bcf-1f99-429e-8334-141058bd3e91/markRead"),
            ("DELETE", "/api/Messages/b6a61bcf-1f99-429e-8334-141058bd3e91"),
            ("DELETE", "/api/Messages/*?mailboxName=Ops"),
        ] {
            assert!(
                seen.iter().any(|(m, p)| m == want.0 && p == want.1),
                "{want:?} in {seen:?}"
            );
        }
    });
}

const INBUCKET_ADA: &str = r#"[
 {"mailbox":"ada","id":"20261204T141827-0000","from":"HyperStack Bench <noreply@bench.test>","to":["<ada@bench.test>"],"subject":"Welcome to the bench","date":"2026-12-04T14:18:27.645255586Z","posix-millis":1796393907645,"size":527,"seen":false},
 {"mailbox":"ada","id":"20261204T141827-0005","from":"HyperStack Bench <noreply@bench.test>","to":["<ada@bench.test>"],"subject":"Reset your password","date":"2026-12-04T14:18:27.700000000Z","posix-millis":1796393907700,"size":800,"seen":true}
]"#;

#[test]
fn inbucket_lists_a_named_mailbox_here_and_marks_it_seen() {
    rt().block_on(async {
        let (url, seen) = serve(vec![
            (
                "/serve/status",
                200,
                r#"{"version":"v3.2.0","build-date":"2026-10-10T20:37:51+00:00"}"#.into(),
            ),
            ("/api/v1/mailbox/ada", 200, INBUCKET_ADA.into()),
            ("/api/v1/mailbox/barbara", 200, "[]".into()),
        ])
        .await;
        let p = provider::open(&config("inbucket", &url, &["ada", "barbara"])).expect("opens");
        assert_eq!(p.caps().mailboxes, Mailboxes::Named);
        assert_eq!(p.info().await.expect("info").version, "3.2.0");
        assert_eq!(p.mailboxes().await.expect("named"), ["ada", "barbara"]);
        let page = p.list(&q(0, 50, "", "")).await.expect("list");
        assert_eq!(page.mailbox, "ada", "the first named");
        assert_eq!(
            page.messages
                .iter()
                .map(|m| m.id.as_str())
                .collect::<Vec<_>>(),
            ["ada/20261204T141827-0005", "ada/20261204T141827-0000"],
            "newest first, the mailbox in the id"
        );
        assert_eq!(page.messages[0].read, Some(true));
        let found = p
            .list(&q(0, 50, "welcome", "ada"))
            .await
            .expect("search here");
        assert_eq!(found.matched, 1);
        let other = p.list(&q(0, 50, "", "barbara")).await.expect("barbara");
        assert_eq!((other.mailbox.as_str(), other.matched), ("barbara", 0));
        let id = "ada/20261204T141827-0000".to_string();
        assert_eq!(
            p.rendered_url(&id).as_deref(),
            Some(format!("{url}/serve/mailbox/ada/20261204T141827-0000/html").as_str())
        );
        p.mark(std::slice::from_ref(&id), true)
            .await
            .expect("mark seen");
        p.delete(std::slice::from_ref(&id)).await.expect("delete");
        p.delete_all("barbara").await.expect("purge");
        let seen = seen.lock().clone();
        let patch = seen.iter().find(|s| s.method == "PATCH").expect("a PATCH");
        assert_eq!(patch.path, "/api/v1/mailbox/ada/20261204T141827-0000");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&patch.body).expect("JSON"),
            serde_json::json!({"seen": true})
        );
        assert!(
            seen.iter()
                .any(|s| s.method == "DELETE"
                    && s.path == "/api/v1/mailbox/ada/20261204T141827-0000")
        );
        assert!(
            seen.iter()
                .any(|s| s.method == "DELETE" && s.path == "/api/v1/mailbox/barbara")
        );
    });
}

#[test]
fn an_inbucket_with_no_mailbox_named_says_so() {
    rt().block_on(async {
        let p = provider::open(&config("inbucket", "http://127.0.0.1:9", &[])).expect("opens");
        let e = p
            .list(&q(0, 50, "", ""))
            .await
            .expect_err("nothing to list");
        assert!(matches!(e, provider::MailError::Other(ref t) if t.contains("name the mailboxes")));
    });
}
