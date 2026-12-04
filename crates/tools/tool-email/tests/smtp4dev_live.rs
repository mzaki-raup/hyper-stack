//! smtp4dev against the bench (`docs/tools/email.md` §8.4): its version,
//! its mailboxes, the six seeded samples read through the shared types,
//! and a message the test sends itself marked read and deleted - the six
//! are left as they were.
//!
//! Skips itself unless `HS_SMTP4DEV` names the server's HTTP address; SMTP
//! is `HS_SMTP4DEV_SMTP` (default 2525) on the same host:
//!
//! ```text
//! HS_SMTP4DEV=http://127.0.0.1:5080 cargo test -p tool-email --test smtp4dev_live
//! ```

mod common;

use common::live;
use tool_email::provider;

#[test]
fn smtp4dev_live_reads_the_seed_and_marks_and_deletes_only_its_own() {
    let Some(cfg) = live::server("HS_SMTP4DEV", "smtp4dev") else {
        eprintln!("skipped: set HS_SMTP4DEV to an smtp4dev's HTTP address");
        return;
    };
    let port: u16 = std::env::var("HS_SMTP4DEV_SMTP")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(2525);
    live::runtime().block_on(async {
        live::tests_as(&cfg, "smtp4dev ").await;
        let p = provider::open(&cfg).expect("opens");
        let info = p.info().await.expect("info");
        assert!(!info.version.is_empty(), "smtp4dev says its version");
        let boxes = p.mailboxes().await.expect("mailboxes");
        assert!(boxes.iter().any(|b| b == "Default"), "{boxes:?}");
        live::reads_the_seed(p.as_ref(), "Reset").await;
        // The status line's unread count (P2 of the screen check).
        let listed = p.list(&live::in_mailbox("", "")).await.expect("list");
        assert!(listed.unread.is_some() && listed.total_unread.is_some());
        let before = live::snapshot(p.as_ref(), "").await;
        let subject = format!("{} mark and delete me", live::token());
        let own = live::send_own(
            p.as_ref(),
            &live::host(&cfg),
            port,
            live::RECIPIENT,
            &subject,
            &subject,
            "",
        )
        .await;
        assert_eq!(own.read, Some(false), "new mail is unread");
        p.mark(std::slice::from_ref(&own.id), true)
            .await
            .expect("mark read");
        let now = p.list(&live::query(&subject)).await.expect("search");
        assert_eq!(now.messages[0].read, Some(true));
        assert!(
            p.mark(std::slice::from_ref(&own.id), false).await.is_err(),
            "smtp4dev never clears its flag"
        );
        p.delete(std::slice::from_ref(&own.id))
            .await
            .expect("delete");
        assert_eq!(
            live::snapshot(p.as_ref(), "").await,
            before,
            "the seed is as it was"
        );
    });
}
