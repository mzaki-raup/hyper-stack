//! The Mailpit provider against recorded answers on a local mock server.
//!
//! The answers are shaped from Mailpit's own OpenAPI document
//! (`server/ui/api/v1/openapi.json`, read 2026-12-04: `AppInformation`,
//! `MessagesSummary`, `MessageSummary`, `Address`), trimmed to what the
//! provider reads; they were not captured from a running server. What
//! these tests prove is that the provider calls the documented endpoints
//! with the documented parameters and maps the documented answers into
//! the shared types. `mailpit_live.rs` checks a real server.

use std::sync::Arc;
use std::time::Duration;

use hs_core::service_auth::Auth;
use hs_core::service_http::Tls;
use parking_lot::Mutex;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tool_email::profile::ConnectConfig;
use tool_email::provider::{self, ListQuery, MailError, Product, ReadFlag};

/// One canned answer: path prefix (query included where it matters),
/// status, body. Every route is a GET.
type Route = (&'static str, u16, String);

/// A request the server saw: its path and its Authorization header.
#[derive(Debug, Clone)]
struct Seen {
    path: String,
    auth: String,
}

async fn serve(routes: Vec<Route>) -> (String, Arc<Mutex<Vec<Seen>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                return;
            };
            let routes = routes.clone();
            let log = log.clone();
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    let n = sock.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                }
                let head = String::from_utf8_lossy(&buf).to_string();
                let path = head
                    .lines()
                    .next()
                    .and_then(|l| l.split(' ').nth(1))
                    .unwrap_or("")
                    .to_string();
                let auth = head
                    .lines()
                    .find_map(|l| {
                        let (k, v) = l.split_once(':')?;
                        k.eq_ignore_ascii_case("authorization")
                            .then(|| v.trim().to_string())
                    })
                    .unwrap_or_default();
                log.lock().push(Seen {
                    path: path.clone(),
                    auth,
                });
                let (status, reply) = routes
                    .iter()
                    .filter(|(p, _, _)| path.starts_with(p))
                    .max_by_key(|(p, _, _)| p.len())
                    .map(|(_, s, b)| (*s, b.clone()))
                    .unwrap_or((404, "404 page not found".into()));
                let resp = format!(
                    "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{reply}",
                    reply.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            });
        }
    });
    (format!("http://{addr}"), seen)
}

fn config(url: &str, auth: Auth) -> ConnectConfig {
    ConnectConfig {
        kind: "mailpit".into(),
        url: url.into(),
        auth,
        tls: Tls::default(),
        timeout: Duration::from_secs(5),
    }
}

const INFO: &str = r#"{
  "Version": "v1.34.1",
  "LatestVersion": "v1.34.1",
  "Database": "/data/mailpit.db",
  "DatabaseSize": 98304,
  "Messages": 3,
  "Unread": 1,
  "Tags": {"seed": 3},
  "RuntimeStats": {"Uptime": 60, "Memory": 1048576, "MessagesDeleted": 0,
    "SMTPAccepted": 3, "SMTPAcceptedSize": 4096, "SMTPRejected": 0, "SMTPIgnored": 0}
}"#;

/// `MessagesSummary` with the seed's password reset (unread, Cc and Bcc,
/// a tag) and its plain message with an attachment.
const PAGE: &str = r#"{
  "total": 3,
  "unread": 1,
  "messages_count": 3,
  "messages_unread": 1,
  "start": 0,
  "tags": ["seed"],
  "messages": [
    {
      "ID": "Xc8Qg4CZr5Z6Y9ZkGjmVcH",
      "MessageID": "reset-1@shop.test",
      "Read": false,
      "From": {"Name": "Shop", "Address": "app@shop.test"},
      "To": [{"Name": "Ana", "Address": "ana@example.test"}],
      "Cc": [{"Name": "", "Address": "support@shop.test"}],
      "Bcc": [{"Name": "", "Address": "audit@shop.test"}],
      "ReplyTo": [],
      "Subject": "Reset your password",
      "Created": "2026-12-04T10:42:07.123456789+08:00",
      "Username": "",
      "Tags": ["seed"],
      "Size": 2048,
      "Attachments": 0,
      "Snippet": "Hello Ana, use the link below"
    },
    {
      "ID": "Yd9Rh5DAs6A7Z0AlHknWdI",
      "MessageID": "report-1@shop.test",
      "Read": true,
      "From": {"Name": "", "Address": "cron@shop.test"},
      "To": [{"Name": "", "Address": "ops@example.test"}],
      "Cc": null,
      "Bcc": null,
      "ReplyTo": null,
      "Subject": "Nightly report",
      "Created": "2026-12-04T03:00:00Z",
      "Username": "",
      "Tags": [],
      "Size": 10240,
      "Attachments": 1,
      "Snippet": "The report is attached"
    }
  ]
}"#;

fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("runtime")
}

#[test]
fn info_gives_the_product_the_version_and_the_counts() {
    rt().block_on(async {
        let (url, _) = serve(vec![("/api/v1/info", 200, INFO.into())]).await;
        let p = provider::open(&config(&url, Auth::None)).expect("opens");
        assert_eq!(p.product(), Product::Mailpit);
        let info = p.info().await.expect("info");
        assert_eq!(info.product, "Mailpit");
        assert_eq!(info.version, "1.34.1");
        assert_eq!(info.messages, Some(3));
        assert_eq!(info.unread, Some(1));
        assert_eq!(info.label(), "Mailpit 1.34.1");
        assert_eq!(p.caps().read_flag, ReadFlag::ReadAndUnread);
    });
}

#[test]
fn a_page_maps_into_the_shared_types() {
    rt().block_on(async {
        let (url, seen) = serve(vec![("/api/v1/messages", 200, PAGE.into())]).await;
        let p = provider::open(&config(&url, Auth::None)).expect("opens");
        let l = p
            .list(&ListQuery {
                start: 50,
                limit: 25,
                search: String::new(),
            })
            .await
            .expect("list");
        assert_eq!(seen.lock()[0].path, "/api/v1/messages?start=50&limit=25");
        assert_eq!((l.matched, l.unread, l.total), (3, Some(1), 3));
        assert_eq!(l.messages.len(), 2);
        let m = &l.messages[0];
        assert_eq!(m.id, "Xc8Qg4CZr5Z6Y9ZkGjmVcH");
        assert_eq!(m.message_id, "reset-1@shop.test");
        assert_eq!(m.from.address, "app@shop.test");
        assert_eq!(m.from.name, "Shop");
        assert_eq!(m.to[0].address, "ana@example.test");
        assert_eq!(m.cc[0].address, "support@shop.test");
        assert_eq!(m.bcc[0].address, "audit@shop.test");
        assert_eq!(m.subject, "Reset your password");
        assert_eq!(
            m.received.map(|t| t.to_rfc3339()),
            Some("2026-12-04T02:42:07.123456789+00:00".into())
        );
        assert_eq!((m.size, m.attachments), (2048, 0));
        assert_eq!(m.read, Some(false));
        assert_eq!(m.tags, vec!["seed".to_string()]);
        let r = &l.messages[1];
        assert!(r.cc.is_empty() && r.bcc.is_empty());
        assert_eq!((r.attachments, r.read), (1, Some(true)));
    });
}

#[test]
fn a_search_is_passed_through_as_typed_under_the_web_root() {
    rt().block_on(async {
        // A search's own counts beside the mailbox's (GOTCHAS: `total` is
        // the mailbox).
        let found = PAGE
            .replacen(r#""messages_count": 3"#, r#""messages_count": 1"#, 1)
            .replacen(r#""messages_unread": 1"#, r#""messages_unread": 0"#, 1)
            .replacen(r#""total": 3"#, r#""total": 40"#, 1)
            .replacen(r#""unread": 1"#, r#""unread": 7"#, 1);
        let (url, seen) = serve(vec![("/mailpit/api/v1/search", 200, found)]).await;
        let p = provider::open(&config(&format!("{url}/mailpit"), Auth::None)).expect("opens");
        let l = p.list(&ListQuery {
            start: 0,
            limit: 50,
            search: r#"from:app@shop.test subject:"Reset pw" is:unread"#.into(),
        })
        .await
        .expect("search");
        assert_eq!((l.matched, l.unread), (1, Some(0)), "what the search matched");
        assert_eq!((l.total, l.total_unread), (40, Some(7)), "what the mailbox holds");
        assert_eq!(
            seen.lock()[0].path,
            "/mailpit/api/v1/search?query=from%3Aapp%40shop.test%20subject%3A%22Reset%20pw%22%20is%3Aunread&start=0&limit=50"
        );
    });
}

#[test]
fn basic_auth_rides_every_request_and_a_refusal_is_said() {
    rt().block_on(async {
        let (url, seen) = serve(vec![("/api/v1/info", 401, "Unauthorised".into())]).await;
        let p = provider::open(&config(
            &url,
            Auth::Password {
                user: "dev".into(),
                password: "pw".into(),
            },
        ))
        .expect("opens");
        let e = p.info().await.expect_err("refused");
        assert_eq!(e, MailError::Credentials);
        // dev:pw, base64.
        assert_eq!(seen.lock()[0].auth, "Basic ZGV2OnB3");
    });
}

#[test]
fn a_server_without_info_is_a_version_fact_and_still_lists() {
    rt().block_on(async {
        let (url, _) = serve(vec![("/api/v1/messages", 200, PAGE.into())]).await;
        let cfg = config(&url, Auth::None);
        let p = provider::open(&cfg).expect("opens");
        let info = p.info().await.expect("a 404 is not an error");
        assert_eq!(info.version, "");
        assert_eq!(
            provider::test(&cfg).await.expect("it lists"),
            "Mailpit",
            "Test Connection says the product without a version"
        );
    });
}

#[test]
fn test_connection_says_the_version_or_which_product_answered() {
    rt().block_on(async {
        let (url, _) = serve(vec![("/api/v1/info", 200, INFO.into())]).await;
        assert_eq!(
            provider::test(&config(&url, Auth::None)).await.expect("ok"),
            "Mailpit 1.34.1"
        );
        // MailHog answers its v2 list and has no Mailpit API.
        let (url, _) = serve(vec![(
            "/api/v2/messages",
            200,
            r#"{"total":0,"count":0,"start":0,"items":[]}"#.into(),
        )])
        .await;
        let e = provider::test(&config(&url, Auth::None))
            .await
            .expect_err("not Mailpit");
        assert_eq!(e, MailError::LooksLike(Product::MailHog));
    });
}

#[test]
fn nothing_listening_is_said_plainly() {
    rt().block_on(async {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        drop(listener);
        let p = provider::open(&config(&format!("http://127.0.0.1:{port}"), Auth::None))
            .expect("opens");
        let e = p.info().await.expect_err("nothing there");
        assert_eq!(e, MailError::Refused);
        // A search that fails says so without the request's URL, which
        // holds what was searched for (E2 of the FEAT-0148 screen check).
        let e = p
            .list(&ListQuery {
                start: 0,
                limit: 50,
                search: "subject:reset".into(),
            })
            .await
            .expect_err("nothing there");
        let said = e.sentence(
            &hs_core::i18n::I18n::load("en"),
            "Mailpit",
            &format!("127.0.0.1:{port}"),
        );
        assert_eq!(
            said,
            format!("Mailpit at 127.0.0.1:{port} did not answer: the connection was refused.")
        );
        assert!(!said.contains("reset") && !said.contains("/api/"));
    });
}

/// A server that takes the connection and closes it unanswered, and one
/// that never answers.
#[test]
fn a_dropped_or_silent_connection_is_said_as_such() {
    rt().block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = [0u8; 1024];
                let _ = sock.read(&mut buf).await;
                drop(sock);
            }
        });
        let p = provider::open(&config(&format!("http://{addr}"), Auth::None)).expect("opens");
        assert_eq!(p.info().await.expect_err("closed"), MailError::Closed);

        let silent = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = silent.local_addr().expect("addr");
        tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((sock, _)) = silent.accept().await {
                held.push(sock);
            }
        });
        let mut cfg = config(&format!("http://{addr}"), Auth::None);
        cfg.timeout = Duration::from_millis(400);
        let p = provider::open(&cfg).expect("opens");
        assert_eq!(p.info().await.expect_err("silent"), MailError::TimedOut);
    });
}
