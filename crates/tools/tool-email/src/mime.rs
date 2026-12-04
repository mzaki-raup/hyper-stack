//! One MIME decoder for every product's raw source (`docs/tools/email.md`
//! §4.4, §8.2): MailHog gives a message as its undecoded source, and the
//! other products' source is MIME too. The `.eml` becomes the same
//! [`Message`] the screens draw - addresses, subject, date, text, HTML and
//! the parts with their content ids - through `mail-parser` (ADR-038).
//! A source that will not decode is shown by its headers and its raw text,
//! with the reason.

use chrono::{DateTime, TimeZone, Utc};
use mail_parser::{AddressList, MessageParser, MessageRef};

use crate::provider::{Address, Attachment, Message, Summary};

fn addresses(list: Option<AddressList<'_>>) -> Vec<Address> {
    list.map(|l| {
        l.mailboxes()
            .map(|m| Address {
                name: m.name().unwrap_or("").to_string(),
                address: m.address().unwrap_or("").to_string(),
            })
            .collect()
    })
    .unwrap_or_default()
}

fn date(m: &MessageRef<'_>) -> Option<DateTime<Utc>> {
    m.date()
        .and_then(|d| Utc.timestamp_opt(d.to_timestamp(), 0).single())
}

/// A header field's lines joined into one, as text.
fn unfold(raw: &[u8]) -> String {
    String::from_utf8_lossy(raw)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// The header block of a source, read plainly: what a source that will not
/// decode still shows. Name and value per field, continuation lines joined.
pub fn plain_headers(raw: &[u8]) -> Vec<(String, String)> {
    let text = String::from_utf8_lossy(raw);
    let mut rows: Vec<(String, String)> = Vec::new();
    for line in text.lines() {
        if line.trim().is_empty() {
            break;
        }
        if line.starts_with([' ', '\t']) {
            if let Some((_, v)) = rows.last_mut() {
                v.push(' ');
                v.push_str(line.trim());
            }
            continue;
        }
        match line.split_once(':') {
            Some((k, v)) if !k.trim().is_empty() && !k.contains(' ') => {
                rows.push((k.trim().to_string(), v.trim().to_string()));
            }
            _ => break,
        }
    }
    rows
}

/// The source, decoded: the message and its header rows. Never fails: a
/// source the parser cannot read comes back with
/// [`Message::undecoded`] saying so, its header rows read plainly.
pub fn decode(id: &str, raw: &[u8]) -> (Message, Vec<(String, String)>) {
    let parsed = MessageParser::default().parse(raw);
    let Some(parsed) = parsed.filter(|p| p.header_count() > 0) else {
        let headers = plain_headers(raw);
        let get = |k: &str| {
            headers
                .iter()
                .find(|(n, _)| n.eq_ignore_ascii_case(k))
                .map(|(_, v)| v.clone())
                .unwrap_or_default()
        };
        return (
            Message {
                id: id.to_string(),
                subject: get("Subject"),
                size: raw.len() as u64,
                undecoded: Some("the source has no MIME header the decoder can read".into()),
                ..Default::default()
            },
            headers,
        );
    };
    let m = parsed.root();
    // The parts the message has, not the parser's conversions: a text-only
    // message has no HTML here, and an HTML-only one no text (the screens
    // derive and say so themselves).
    let html = m
        .html_body()
        .find(|p| p.is_content_type("text", "html"))
        .and_then(|p| p.text().map(|t| t.into_owned()))
        .unwrap_or_default();
    let text = m
        .text_body()
        .find(|p| p.content_type().is_none() || p.is_content_type("text", "plain"))
        .and_then(|p| p.text().map(|t| t.into_owned()))
        .unwrap_or_default();
    // Only a part that is not the text or HTML body is an attachment; one
    // the HTML names by `cid:` is shown inline.
    let mut attachments: Vec<Attachment> = m
        .attachments()
        .map(|p| {
            let content_type = p
                .content_type()
                .map(|c| match c.subtype() {
                    Some(sub) => format!("{}/{sub}", c.ctype()),
                    None => c.ctype().to_string(),
                })
                .unwrap_or_else(|| "application/octet-stream".into());
            let content_id = p
                .content_id()
                .unwrap_or("")
                .trim_matches(['<', '>'])
                .to_string();
            let inline = p.is_inline()
                || (!content_id.is_empty() && html.contains(&format!("cid:{content_id}")));
            Attachment {
                part_id: p.id().to_string(),
                file_name: p.attachment_name().unwrap_or("").to_string(),
                content_type,
                content_id,
                size: p.decoded_len() as u64,
                inline,
            }
        })
        .collect();
    attachments.sort_by_key(|a| !a.inline);
    let headers = parsed
        .headers()
        .iter()
        .map(|h| {
            let value = match h.value().as_text() {
                Some(t) => t.to_string(),
                None => unfold(h.raw_value()),
            };
            (h.raw_name().to_string(), value)
        })
        .collect();
    (
        Message {
            id: id.to_string(),
            message_id: m.message_id().unwrap_or("").to_string(),
            from: addresses(m.from()).into_iter().next().unwrap_or_default(),
            to: addresses(m.to()),
            cc: addresses(m.cc()),
            bcc: addresses(m.bcc()),
            reply_to: addresses(m.reply_to()),
            subject: m.subject().unwrap_or("").to_string(),
            date: date(&m),
            size: raw.len() as u64,
            tags: Vec::new(),
            text,
            html,
            attachments,
            undecoded: None,
        },
        headers,
    )
}

/// A list row from a source: what MailHog's list gives (§4.4).
pub fn summary(id: &str, raw: &[u8], received: Option<DateTime<Utc>>) -> Summary {
    let (m, _) = decode(id, raw);
    Summary {
        id: id.to_string(),
        message_id: m.message_id,
        from: m.from,
        to: m.to,
        cc: m.cc,
        bcc: m.bcc,
        subject: m.subject,
        received: received.or(m.date),
        size: raw.len() as u64,
        attachments: u32::try_from(m.attachments.iter().filter(|a| !a.inline).count())
            .unwrap_or(u32::MAX),
        read: None,
        tags: Vec::new(),
    }
}

/// One part's decoded bytes, by the id [`decode`] gave it.
pub fn part(raw: &[u8], part_id: &str) -> Option<Vec<u8>> {
    let id: u32 = part_id.parse().ok()?;
    let parsed = MessageParser::default().parse(raw)?;
    parsed.part(id).map(|p| p.decoded().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAIN: &[u8] = b"From: Bench <noreply@bench.test>\r\nTo: ada@bench.test\r\nSubject: Welcome to the bench\r\nDate: Fri, 04 Dec 2026 14:18:23 +0000\r\nMessage-ID: <w1@bench.test>\r\n\r\nHello Ada.\r\n";

    const HTML_INLINE: &[u8] = b"From: noreply@bench.test\r\nTo: ada@bench.test\r\nSubject: Your weekly report (HTML)\r\nMIME-Version: 1.0\r\nContent-Type: multipart/related; boundary=\"r\"\r\n\r\n--r\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<h1>Weekly report</h1><img src=\"cid:chart@bench.test\"><a href=\"https://bench.test/reports/weekly\">Open</a>\r\n--r\r\nContent-Type: image/png\r\nContent-Transfer-Encoding: base64\r\nContent-ID: <chart@bench.test>\r\n\r\niVBORw0KGgo=\r\n--r--\r\n";

    const ATTACHED: &[u8] = b"From: noreply@bench.test\r\nTo: ada@bench.test\r\nCc: Barbara <barbara@bench.test>, dennis@bench.test\r\nSubject: Invoice 2026-0042 attached\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"m\"\r\n\r\n--m\r\nContent-Type: text/plain\r\n\r\nThe invoice is attached.\r\n--m\r\nContent-Type: text/csv; name=\"invoice.csv\"\r\nContent-Disposition: attachment; filename=\"invoice.csv\"\r\nContent-Transfer-Encoding: base64\r\n\r\naXRlbSxwcmljZQo=\r\n--m--\r\n";

    const ENCODED_SUBJECT: &[u8] = b"From: noreply@bench.test\r\nTo: ada@bench.test\r\nSubject: =?utf-8?b?w5xuw69jw7Zkw6kgc3ViamVjdCDigJMgY2Fmw6kg4piVIOaXpeacrOiqng==?=\r\n\r\nx\r\n";

    #[test]
    fn a_plain_message_decodes_into_the_shared_type() {
        let (m, headers) = decode("1", PLAIN);
        assert!(m.undecoded.is_none());
        assert_eq!(m.from.address, "noreply@bench.test");
        assert_eq!(m.from.name, "Bench");
        assert_eq!(m.to[0].address, "ada@bench.test");
        assert_eq!(m.subject, "Welcome to the bench");
        assert_eq!(m.message_id, "w1@bench.test");
        assert_eq!(
            m.date.map(|d| d.to_rfc3339()),
            Some("2026-12-04T14:18:23+00:00".into())
        );
        assert_eq!(m.text.trim(), "Hello Ada.");
        assert!(m.html.is_empty() && m.attachments.is_empty());
        assert!(
            headers
                .iter()
                .any(|(k, v)| k == "Subject" && v == "Welcome to the bench")
        );
    }

    #[test]
    fn an_html_message_keeps_its_inline_image_by_content_id() {
        let (m, _) = decode("2", HTML_INLINE);
        assert!(m.html.contains("<h1>Weekly report</h1>"));
        assert_eq!(m.attachments.len(), 1);
        let png = &m.attachments[0];
        assert!(png.inline && png.is_image());
        assert_eq!(png.content_id, "chart@bench.test");
        let bytes = part(HTML_INLINE, &png.part_id).expect("the image's bytes");
        assert!(bytes.starts_with(b"\x89PNG"));
        let s = summary("2", HTML_INLINE, None);
        assert_eq!(
            s.attachments, 0,
            "an inline image is not an attachment mark"
        );
    }

    #[test]
    fn an_attachment_its_name_and_the_cc_are_read() {
        let (m, _) = decode("3", ATTACHED);
        assert_eq!(m.text.trim(), "The invoice is attached.");
        assert_eq!(m.cc.len(), 2);
        assert_eq!(m.cc[0].name, "Barbara");
        let csv = &m.attachments[0];
        assert!(!csv.inline);
        assert_eq!(csv.file_name, "invoice.csv");
        assert_eq!(csv.content_type, "text/csv");
        assert_eq!(
            part(ATTACHED, &csv.part_id).as_deref(),
            Some(&b"item,price\n"[..])
        );
        assert_eq!(summary("3", ATTACHED, None).attachments, 1);
    }

    #[test]
    fn an_encoded_subject_is_decoded() {
        let (m, _) = decode("4", ENCODED_SUBJECT);
        assert_eq!(m.subject, "Ünïcödé subject – café ☕ 日本語");
    }

    #[test]
    fn a_source_that_will_not_decode_keeps_its_headers_and_says_why() {
        let (m, headers) = decode("5", b"\x00\x01 not a message at all");
        assert!(m.undecoded.is_some());
        assert!(headers.is_empty());
        let (m, _) = decode("6", b"");
        assert!(m.undecoded.is_some());
        assert_eq!(part(b"", "1"), None);
    }

    #[test]
    fn plain_headers_join_continuation_lines() {
        let rows = plain_headers(b"Subject: one\r\n two\r\nX-A: b\r\n\r\nbody: no\r\n");
        assert_eq!(
            rows,
            vec![
                ("Subject".to_string(), "one two".to_string()),
                ("X-A".to_string(), "b".to_string())
            ]
        );
    }
}
