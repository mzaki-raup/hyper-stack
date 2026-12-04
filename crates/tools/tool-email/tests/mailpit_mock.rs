//! The Mailpit provider against recorded answers on a local mock server.
//!
//! The answers are shaped from Mailpit's own OpenAPI document
//! (`server/ui/api/v1/openapi.json`, read 2026-12-04: `AppInformation`,
//! `MessagesSummary`, `MessageSummary`, `Address`, `Message`, `Attachment`
//! and the headers object), trimmed to what the
//! provider reads; they were not captured from a running server. What
//! these tests prove is that the provider calls the documented endpoints
//! with the documented parameters and maps the documented answers into
//! the shared types. `mailpit_live.rs` checks a real server.

use std::time::Duration;

use hs_core::service_auth::Auth;
use hs_core::service_http::Tls;
use tokio::io::AsyncReadExt;
use tokio::net::TcpListener;
use tool_email::profile::ConnectConfig;
use tool_email::provider::{self, ListQuery, MailError, Product, ReadFlag};

mod common;

use common::serve;

fn config(url: &str, auth: Auth) -> ConnectConfig {
    ConnectConfig {
        kind: "mailpit".into(),
        url: url.into(),
        auth,
        tls: Tls::default(),
        timeout: Duration::from_secs(5),
        mailboxes: Vec::new(),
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
                mailbox: String::new(),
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
            search: r#"from:app@shop.test subject:"Reset pw" is:unread"#.into(), mailbox: String::new(),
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
                mailbox: String::new(),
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

/// `Message`: the weekly report of the seed - HTML with an inline image
/// and a link, an attached CSV - as `/api/v1/message/{id}` answers it.
const MESSAGE: &str = r#"{
  "ID": "5G1MY4IR4DPYt0QagJx6gI",
  "MessageID": "report-1@bench.test",
  "From": {"Name": "Reports", "Address": "reports@bench.test"},
  "To": [{"Name": "Ada", "Address": "ada@bench.test"}],
  "Cc": [], "Bcc": null,
  "ReplyTo": [{"Name": "", "Address": "noreply@bench.test"}],
  "ReturnPath": "reports@bench.test",
  "Subject": "Your weekly report (HTML)",
  "ListUnsubscribe": {"Header": "", "Links": [], "Errors": "", "HeaderPost": ""},
  "Date": "2026-12-04T09:00:00+08:00",
  "Tags": [],
  "Username": "",
  "Text": "",
  "HTML": "<p>Hello Ada, <a href=\"https://bench.test/report?id=7&amp;w=49\">the report</a></p><img src=\"cid:chart\">",
  "Size": 1652,
  "Inline": [{"PartID": "2", "FileName": "chart.png", "ContentType": "image/png",
    "ContentID": "chart", "Size": 68, "Checksums": {"MD5": "", "SHA1": "", "SHA256": ""}}],
  "Attachments": [{"PartID": "3", "FileName": "figures.csv", "ContentType": "text/csv",
    "ContentID": "", "Size": 24, "Checksums": {"MD5": "", "SHA1": "", "SHA256": ""}}]
}"#;

#[test]
fn a_message_its_headers_its_source_and_a_part_map_into_the_shared_types() {
    rt().block_on(async {
        let id = "5G1MY4IR4DPYt0QagJx6gI";
        let (url, seen) = serve(vec![
            ("/api/v1/message/5G1MY4IR4DPYt0QagJx6gI", 200, MESSAGE.into()),
            (
                "/api/v1/message/5G1MY4IR4DPYt0QagJx6gI/headers",
                200,
                r#"{"Content-Type":["multipart/related; boundary=x"],"Received":["from a","from b"],"Subject":["Your weekly report (HTML)"]}"#.into(),
            ),
            (
                "/api/v1/message/5G1MY4IR4DPYt0QagJx6gI/raw",
                200,
                "Subject: Your weekly report (HTML)

body".into(),
            ),
            (
                "/api/v1/message/5G1MY4IR4DPYt0QagJx6gI/part/",
                404,
                "attachment not found".into(),
            ),
            (
                "/api/v1/message/5G1MY4IR4DPYt0QagJx6gI/part/3",
                200,
                "week,orders
49,1200
".into(),
            ),
        ])
        .await;
        let p = provider::open(&config(&url, Auth::None)).expect("opens");
        let m = p.message(id).await.expect("message");
        assert_eq!(m.id, id);
        assert_eq!(m.from.address, "reports@bench.test");
        assert_eq!(m.to[0].address, "ada@bench.test");
        assert!(m.cc.is_empty() && m.bcc.is_empty());
        assert_eq!(m.reply_to[0].address, "noreply@bench.test");
        assert_eq!(
            m.date.map(|d| d.to_rfc3339()),
            Some("2026-12-04T01:00:00+00:00".into())
        );
        assert!(m.text.is_empty() && m.html.contains("<a href"));
        assert_eq!(m.attachments.len(), 2);
        assert!(m.attachments[0].inline && m.attachments[0].is_image());
        assert_eq!(m.attachments[0].content_id, "chart");
        assert!(!m.attachments[1].inline);
        assert_eq!(
            (m.attachments[1].part_id.as_str(), m.attachments[1].size),
            ("3", 24)
        );
        let h = p.headers(id).await.expect("headers");
        assert_eq!(
            h,
            vec![
                ("Content-Type".to_string(), "multipart/related; boundary=x".to_string()),
                ("Received".to_string(), "from a".to_string()),
                ("Received".to_string(), "from b".to_string()),
                ("Subject".to_string(), "Your weekly report (HTML)".to_string()),
            ]
        );
        let raw = p.raw(id).await.expect("raw");
        assert!(String::from_utf8_lossy(&raw).starts_with("Subject: Your weekly"));
        let part = p.part(id, "3").await.expect("part");
        assert_eq!(part, b"week,orders
49,1200
");
        let paths: Vec<String> = seen.lock().iter().map(|s| s.path.clone()).collect();
        assert_eq!(
            paths,
            [
                "/api/v1/message/5G1MY4IR4DPYt0QagJx6gI",
                "/api/v1/message/5G1MY4IR4DPYt0QagJx6gI/headers",
                "/api/v1/message/5G1MY4IR4DPYt0QagJx6gI/raw",
                "/api/v1/message/5G1MY4IR4DPYt0QagJx6gI/part/3",
            ]
        );
        // A part the server does not have is said, not an empty file.
        assert!(matches!(
            p.part(id, "9").await,
            Err(MailError::Status { code: 404, .. })
        ));
    });
}

/// Open in Browser's address is the server's own `/view/{ID}.html` under
/// its web root, with no credential in it, whatever the profile signs in
/// with (§6).
#[test]
fn the_rendered_address_never_carries_a_credential() {
    let cfg = config(
        "http://127.0.0.1:8025/mailpit",
        Auth::Password {
            user: "dev".into(),
            password: "pw-not-in-urls".into(),
        },
    );
    let p = provider::open(&cfg).expect("opens");
    let url = p
        .rendered_url("5G1MY4IR4DPYt0QagJx6gI")
        .expect("Mailpit has one");
    assert_eq!(
        url,
        "http://127.0.0.1:8025/mailpit/view/5G1MY4IR4DPYt0QagJx6gI.html"
    );
    assert!(!url.contains("pw-not-in-urls") && !url.contains("dev@"));
}

/// FEAT-0150: Delete, Delete All and the read flag as Mailpit's documented
/// `DeleteMessagesRequest` and `SetReadStatusRequest`; an empty selection
/// sends nothing, since Mailpit reads no IDs as every message.
#[test]
fn the_writes_send_the_documented_bodies_and_never_an_empty_list() {
    rt().block_on(async {
        let (url, seen) = serve(vec![("/api/v1/messages", 200, "ok".into())]).await;
        let p = provider::open(&config(&url, Auth::None)).expect("opens");
        let ids = vec!["a1".to_string(), "b2".to_string()];
        p.delete(&ids).await.expect("delete");
        p.mark(&ids, true).await.expect("read");
        p.mark(&ids[..1], false).await.expect("unread");
        p.delete(&[]).await.expect("nothing to delete");
        p.mark(&[], true).await.expect("nothing to mark");
        assert_eq!(seen.lock().len(), 3, "the empty ones sent nothing");
        p.delete_all("").await.expect("delete all");
        let seen = seen.lock().clone();
        let json = |i: usize| -> serde_json::Value {
            serde_json::from_str(&seen[i].body).expect("a JSON body")
        };
        assert_eq!(seen[0].method, "DELETE");
        assert_eq!(json(0), serde_json::json!({"IDs": ["a1", "b2"]}));
        assert_eq!(seen[1].method, "PUT");
        assert_eq!(
            json(1),
            serde_json::json!({"IDs": ["a1", "b2"], "Read": true})
        );
        assert_eq!(json(2), serde_json::json!({"IDs": ["a1"], "Read": false}));
        assert_eq!(seen[3].method, "DELETE");
        assert_eq!(json(3), serde_json::json!({}), "Delete All: no IDs");
        assert!(seen.iter().all(|s| s.path == "/api/v1/messages"));
    });
}
