//! MailHog against the bench (`docs/tools/email.md` §8.4): the six seeded
//! samples read through the shared types, and a delete of a message the
//! test sends itself - the six are left as they were.
//!
//! Skips itself unless `HS_MAILHOG` names the server's HTTP address; SMTP is
//! `HS_MAILHOG_SMTP` (default 1027) on the same host:
//!
//! ```text
//! HS_MAILHOG=http://127.0.0.1:8026 cargo test -p tool-email --test mailhog_live
//! ```

mod common;

use common::live;
use tool_email::provider;

/// MailHog's v2 search: anything that is not from: or to: is content.
const SEARCH: &str = "Reset";

#[test]
fn mailhog_live_reads_the_seed_and_deletes_only_its_own() {
    let Some(cfg) = live::server("HS_MAILHOG", "mailhog") else {
        eprintln!("skipped: set HS_MAILHOG to a MailHog's HTTP address");
        return;
    };
    let port: u16 = std::env::var("HS_MAILHOG_SMTP")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(1027);
    live::runtime().block_on(async {
        live::tests_as(&cfg, "MailHog").await;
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
