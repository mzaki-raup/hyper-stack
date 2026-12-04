//! What the AI assistant is told (`docs/tools/email.md` §4.6, §6): the
//! server's product and counts, and the picked message's **header facts
//! only** - sender, recipients, subject, date, sizes. Its body (and the
//! links in it) only while that message's Share Body with AI is on, which
//! is off for every message when it is opened and never remembered.

use crate::provider::{Address, Message};

fn list(a: &[Address]) -> String {
    a.iter()
        .map(Address::shown)
        .filter(|x| !x.is_empty())
        .collect::<Vec<_>>()
        .join(", ")
}

/// The assistant's context. `server` is "Local Mail (Mailpit 1.34.1)",
/// `counts` the mailbox's messages and unread ones.
pub fn ai_context(
    server: &str,
    counts: Option<(u64, Option<u64>)>,
    message: Option<&Message>,
    share_body: bool,
) -> String {
    let mut text = format!("Mail catcher: {server}");
    if let Some((total, unread)) = counts {
        text.push_str(&format!(", {total} messages"));
        if let Some(u) = unread {
            text.push_str(&format!(", {u} unread"));
        }
    }
    text.push('.');
    let Some(m) = message else {
        return text;
    };
    text.push_str("\nPicked message (header facts):");
    text.push_str(&format!("\nFrom: {}", m.from.shown()));
    for (name, a) in [("To", &m.to), ("Cc", &m.cc), ("Bcc", &m.bcc)] {
        if !a.is_empty() {
            text.push_str(&format!("\n{name}: {}", list(a)));
        }
    }
    text.push_str(&format!("\nSubject: {}", m.subject));
    if let Some(d) = m.date {
        text.push_str(&format!("\nDate: {}", d.to_rfc3339()));
    }
    text.push_str(&format!(
        "\nSize: {} bytes; attachments: {}",
        m.size,
        m.attachments.iter().filter(|a| !a.inline).count()
    ));
    if share_body {
        let body = if m.text.trim().is_empty() {
            hs_core::html::strip_tags(&m.html)
        } else {
            m.text.clone()
        };
        text.push_str("\nBody (shared by the user for this message):\n");
        text.push_str(&body);
    } else {
        text.push_str("\nThe body is not shared.");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message() -> Message {
        Message {
            from: Address {
                name: "Shop".into(),
                address: "app@shop.test".into(),
            },
            to: vec![Address {
                name: String::new(),
                address: "ada@bench.test".into(),
            }],
            subject: "Reset your password".into(),
            text: "Use https://shop.test/reset?t=SECRET-123 within the hour.".into(),
            html: r#"<a href="https://shop.test/reset?t=SECRET-123">Reset</a>"#.into(),
            size: 1171,
            ..Default::default()
        }
    }

    /// §4.6: header facts only until the toggle is on; then the body.
    #[test]
    fn the_body_is_shared_only_while_the_toggle_is_on() {
        let m = message();
        let off = ai_context(
            "Local Mail (Mailpit 1.34.1)",
            Some((6, Some(5))),
            Some(&m),
            false,
        );
        assert!(off.contains("6 messages, 5 unread"));
        assert!(off.contains("From: app@shop.test"));
        assert!(off.contains("To: ada@bench.test"));
        assert!(off.contains("Subject: Reset your password"));
        assert!(!off.contains("SECRET-123"), "no body and no link: {off}");
        let on = ai_context("Local Mail (Mailpit 1.34.1)", None, Some(&m), true);
        assert!(on.contains("within the hour"));
        // A message with only HTML shares its stripped text.
        let html_only = Message {
            text: String::new(),
            ..m
        };
        let on = ai_context("x", None, Some(&html_only), true);
        assert!(on.contains("Reset") && !on.contains("<a"));
        assert!(!ai_context("x", None, Some(&html_only), false).contains("SECRET"));
    }
}
