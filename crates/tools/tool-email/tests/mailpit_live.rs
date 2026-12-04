//! The Mailpit provider against a running Mailpit holding the bench's
//! seeded sample set (`docs/tools/email.md` §8.4): a plain message, an
//! HTML one with an inline image, one with an attachment, a subject
//! outside ASCII, one with Cc and Bcc, and a password reset with a link.
//!
//! Skips itself unless `HS_MAILPIT` names the server's HTTP address:
//!
//! ```text
//! HS_MAILPIT=http://127.0.0.1:8025 cargo test -p tool-email --test mailpit_live
//! ```

use std::time::Duration;

use hs_core::service_auth::Auth;
use hs_core::service_http::Tls;
use tool_email::profile::ConnectConfig;
use tool_email::provider::{self, ListQuery};

fn server() -> Option<ConnectConfig> {
    let url = std::env::var("HS_MAILPIT").ok()?;
    Some(ConnectConfig {
        kind: "mailpit".into(),
        url: url.trim().trim_end_matches('/').to_string(),
        auth: Auth::None,
        tls: Tls::default(),
        timeout: Duration::from_secs(15),
        mailboxes: Vec::new(),
    })
}

#[test]
fn mailpit_live_lists_pages_and_searches_the_seed() {
    let Some(cfg) = server() else {
        eprintln!("skipped: set HS_MAILPIT to a Mailpit's HTTP address");
        return;
    };
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("runtime");
    rt.block_on(async {
        let detail = provider::test(&cfg).await.expect("Test Connection");
        assert!(detail.starts_with("Mailpit "), "{detail}");
        let p = provider::open(&cfg).expect("opens");
        let info = p.info().await.expect("info");
        assert!(!info.version.is_empty(), "Mailpit says its version");
        let q = |start, limit, search: &str| ListQuery {
            start,
            limit,
            search: search.into(),
            mailbox: String::new(),
        };
        let all = p.list(&q(0, 50, "")).await.expect("list");
        assert!(all.matched >= 6, "the seed's six messages: {}", all.matched);
        assert!(all.unread.is_some(), "Mailpit keeps a read flag");
        // Newest first.
        let times: Vec<_> = all.messages.iter().filter_map(|m| m.received).collect();
        assert!(times.windows(2).all(|w| w[0] >= w[1]), "newest first");
        // A page further on starts where it says.
        let second = p.list(&q(2, 2, "")).await.expect("page two");
        assert_eq!(second.start, 2);
        assert!(second.messages.len() <= 2);
        assert_eq!(
            second.messages.first().map(|m| m.id.clone()),
            all.messages.get(2).map(|m| m.id.clone())
        );
        // The search syntax goes through as typed.
        let found = p.list(&q(0, 50, "subject:reset")).await.expect("search");
        assert!(found.matched >= 1, "the password reset is found");
        assert!(
            found
                .messages
                .iter()
                .all(|m| m.subject.to_lowercase().contains("reset"))
        );
        let attached = p.list(&q(0, 50, "has:attachment")).await.expect("search");
        assert!(attached.messages.iter().all(|m| m.attachments > 0));
        assert!(
            all.messages
                .iter()
                .any(|m| !m.cc.is_empty() && !m.bcc.is_empty()),
            "the Cc and Bcc message is parsed"
        );
    });
}

/// Each sample of the seed, read (FEAT-0149): its text or HTML, its links,
/// its headers, its source and its parts. Reading marks a message read on
/// Mailpit, so the test puts the read flags back as it found them.
#[test]
fn mailpit_live_reads_each_sample_of_the_seed() {
    let Some(cfg) = server() else {
        eprintln!("skipped: set HS_MAILPIT to a Mailpit's HTTP address");
        return;
    };
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("runtime");
    rt.block_on(async {
        let p = provider::open(&cfg).expect("opens");
        let all = p
            .list(&ListQuery {
                start: 0,
                limit: 50,
                search: String::new(),
                mailbox: String::new(),
            })
            .await
            .expect("list");
        let unread: Vec<String> = all
            .messages
            .iter()
            .filter(|m| m.read == Some(false))
            .map(|m| m.id.clone())
            .collect();
        let find = |part: &str| {
            all.messages
                .iter()
                .find(|m| m.subject.contains(part))
                .map(|m| m.id.clone())
                .unwrap_or_else(|| panic!("the seed has \"{part}\""))
        };
        let result = async {
            let plain = p.message(&find("Welcome")).await.expect("plain");
            assert!(!plain.text.trim().is_empty() && plain.attachments.is_empty());
            let report = p.message(&find("weekly report")).await.expect("html");
            assert!(!report.html.is_empty());
            assert!(report.attachments.iter().any(|a| a.inline && a.is_image()));
            assert!(
                !hs_core::html::links(&report.html).is_empty(),
                "the report's link"
            );
            let png = report
                .attachments
                .iter()
                .find(|a| a.is_image())
                .expect("png");
            let bytes = p.part(&report.id, &png.part_id).await.expect("the image");
            assert!(bytes.starts_with(b"\x89PNG"), "a PNG");
            assert!(
                p.rendered_url(&report.id)
                    .is_some_and(|u| u.ends_with(".html"))
            );
            let invoice = p.message(&find("Invoice")).await.expect("invoice");
            let csv = invoice
                .attachments
                .iter()
                .find(|a| !a.inline)
                .expect("the CSV");
            assert!(csv.file_name.ends_with(".csv"), "{}", csv.file_name);
            assert!(
                !p.part(&invoice.id, &csv.part_id)
                    .await
                    .expect("csv")
                    .is_empty()
            );
            let unicode = p.message(&find("café")).await.expect("unicode");
            assert!(unicode.subject.contains("日本語"));
            let meeting = p.message(&find("meeting")).await.expect("meeting");
            assert_eq!(meeting.cc.len(), 2);
            assert_eq!(meeting.bcc.len(), 1);
            let reset = p.message(&find("Reset")).await.expect("reset");
            let raw = p.raw(&reset.id).await.expect("raw");
            assert!(String::from_utf8_lossy(&raw).contains("Subject:"));
            let headers = p.headers(&reset.id).await.expect("headers");
            assert!(headers.iter().any(|(k, _)| k == "Subject"));
            let links = hs_core::html::links(&reset.html);
            assert!(
                !links.is_empty() || reset.text.contains("http"),
                "the reset link"
            );
        }
        .await;
        // The read flags as they were: Mailpit's documented
        // `PUT /api/v1/messages`, sent by the test only.
        if !unread.is_empty() {
            reqwest::Client::new()
                .put(format!("{}/api/v1/messages", cfg.url))
                .header("content-type", "application/json")
                .body(serde_json::json!({"IDs": unread, "Read": false}).to_string())
                .send()
                .await
                .expect("the flags put back");
        }
        result
    });
}
