//! MailCatcher against the bench (`docs/tools/email.md` §8.4): the six seeded
//! samples read through the shared types, and a delete of a message the
//! test sends itself - the six are left as they were.
//!
//! Skips itself unless `HS_MAILCATCHER` names the server's HTTP address; SMTP is
//! `HS_MAILCATCHER_SMTP` (default 1026) on the same host:
//!
//! ```text
//! HS_MAILCATCHER=http://127.0.0.1:1080 cargo test -p tool-email --test mailcatcher_live
//! ```

mod common;

use common::live;
use tool_email::provider;

/// MailCatcher cannot search: the list is searched here.
const SEARCH: &str = "reset";

#[test]
fn mailcatcher_live_reads_the_seed_and_deletes_only_its_own() {
    let Some(cfg) = live::server("HS_MAILCATCHER", "mailcatcher") else {
        eprintln!("skipped: set HS_MAILCATCHER to a MailCatcher's HTTP address");
        return;
    };
    let port: u16 = std::env::var("HS_MAILCATCHER_SMTP")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(1026);
    live::runtime().block_on(async {
        live::tests_as(&cfg, "MailCatcher").await;
        let p = provider::open(&cfg).expect("opens");
        live::reads_the_seed(p.as_ref(), SEARCH).await;
        let before = live::snapshot(p.as_ref(), "").await;
        let subject = format!("{} delete me", live::token());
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
