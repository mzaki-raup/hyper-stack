//! Inbucket against the bench (`docs/tools/email.md` §8.4): its version,
//! the mailboxes named on the connection, the six seeded samples in `ada`
//! read through the shared types, the meeting in `barbara` too, and a
//! message the test sends itself to its own mailbox marked seen and
//! deleted - `ada`'s six are left as they were.
//!
//! Skips itself unless `HS_INBUCKET` names the server's HTTP address; SMTP
//! is `HS_INBUCKET_SMTP` (default 2500) on the same host:
//!
//! ```text
//! HS_INBUCKET=http://127.0.0.1:9002 cargo test -p tool-email --test inbucket_live
//! ```

mod common;

use common::live;
use tool_email::provider;

#[test]
fn inbucket_live_reads_the_seed_and_marks_and_deletes_only_its_own() {
    let Some(mut cfg) = live::server("HS_INBUCKET", "inbucket") else {
        eprintln!("skipped: set HS_INBUCKET to an Inbucket's HTTP address");
        return;
    };
    cfg.mailboxes = vec!["ada".into(), "barbara".into(), "live-test".into()];
    let port: u16 = std::env::var("HS_INBUCKET_SMTP")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(2500);
    live::runtime().block_on(async {
        live::tests_as(&cfg, "Inbucket ").await;
        let p = provider::open(&cfg).expect("opens");
        assert_eq!(p.mailboxes().await.expect("named"), cfg.mailboxes);
        // `ada` is the first named: an empty mailbox reads it.
        live::reads_the_seed(p.as_ref(), "reset").await;
        let barbara = p
            .list(&live::in_mailbox("", "barbara"))
            .await
            .expect("barbara");
        assert_eq!(barbara.mailbox, "barbara");
        assert!(
            barbara
                .messages
                .iter()
                .any(|m| m.subject.contains("meeting"))
        );
        let url = p
            .rendered_url(&barbara.messages[0].id)
            .expect("Inbucket renders a message");
        assert!(url.contains("/serve/mailbox/barbara/"), "{url}");
        // The status line's unread count (P2 of the screen check).
        let listed = p.list(&live::in_mailbox("", "ada")).await.expect("list");
        assert!(listed.unread.is_some() && listed.total_unread.is_some());
        let before = live::snapshot(p.as_ref(), "ada").await;
        let subject = format!("{} mark and delete me", live::token());
        let own = live::send_own(
            p.as_ref(),
            &live::host(&cfg),
            port,
            live::RECIPIENT,
            &subject,
            &subject,
            "live-test",
        )
        .await;
        assert!(own.id.starts_with("live-test/"), "{}", own.id);
        assert_eq!(own.read, Some(false), "new mail is not seen");
        p.mark(std::slice::from_ref(&own.id), true)
            .await
            .expect("mark seen");
        let now = p
            .list(&live::in_mailbox(&subject, "live-test"))
            .await
            .expect("search");
        assert_eq!(now.messages[0].read, Some(true));
        p.delete(std::slice::from_ref(&own.id))
            .await
            .expect("delete");
        assert!(
            p.list(&live::in_mailbox(&subject, "live-test"))
                .await
                .expect("search")
                .messages
                .is_empty()
        );
        assert_eq!(
            live::snapshot(p.as_ref(), "ada").await,
            before,
            "ada's six are as they were"
        );
    });
}
