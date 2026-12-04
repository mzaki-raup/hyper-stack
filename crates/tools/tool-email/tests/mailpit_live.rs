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
