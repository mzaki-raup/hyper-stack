//! What the live tests of every product share: a plain SMTP exchange for
//! mail of the test's own, and the checks over the bench's six seeded
//! samples that every product must pass the same way (§8.4). A write test
//! sends to a test-only recipient, deletes only that, and checks that the
//! six are as they were.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

use hs_core::service_auth::Auth;
use hs_core::service_http::Tls;
use tool_email::profile::ConnectConfig;
use tool_email::provider::{self, ListQuery, MailProvider, Summary};

pub const RECIPIENT: &str = "live-test@bench.test";

/// The server named by the variable, or `None` (the test skips).
pub fn server(var: &str, kind: &str) -> Option<ConnectConfig> {
    let url = std::env::var(var).ok()?;
    Some(ConnectConfig {
        kind: kind.into(),
        url: url.trim().trim_end_matches('/').to_string(),
        auth: Auth::None,
        tls: Tls::default(),
        timeout: Duration::from_secs(15),
        mailboxes: Vec::new(),
    })
}

/// The host of a server's HTTP address, for its SMTP port.
pub fn host(cfg: &ConnectConfig) -> String {
    cfg.url
        .split_once("://")
        .map(|(_, r)| r)
        .unwrap_or(&cfg.url)
        .split([':', '/'])
        .next()
        .unwrap_or("127.0.0.1")
        .to_string()
}

/// One message over plain SMTP to `to`: just the exchange a catcher needs.
pub fn send(host: &str, port: u16, to: &str, subject: &str) {
    let stream = TcpStream::connect((host, port)).expect("the SMTP port answers");
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .expect("timeout");
    let mut reader = BufReader::new(stream.try_clone().expect("clone"));
    let mut writer = stream;
    // A reply's last line has a space after its code ("250 OK").
    let mut expect = |code: &str| loop {
        let mut line = String::new();
        reader.read_line(&mut line).expect("a reply");
        assert!(line.starts_with(code), "expected {code}, got {line}");
        if line.as_bytes().get(3) == Some(&b' ') {
            break;
        }
    };
    expect("220");
    for (say, code) in [
        ("EHLO hyperstack-test\r\n".to_string(), "250"),
        ("MAIL FROM:<live@bench.test>\r\n".to_string(), "250"),
        (format!("RCPT TO:<{to}>\r\n"), "250"),
        ("DATA\r\n".to_string(), "354"),
    ] {
        writer.write_all(say.as_bytes()).expect("write");
        expect(code);
    }
    let body = format!(
        "From: live@bench.test\r\nTo: {to}\r\nSubject: {subject}\r\n\r\nA message of the live test.\r\n.\r\n"
    );
    writer.write_all(body.as_bytes()).expect("write");
    expect("250");
    writer.write_all(b"QUIT\r\n").expect("write");
}

pub fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("runtime")
}

pub fn query(search: &str) -> ListQuery {
    in_mailbox(search, "")
}

pub fn in_mailbox(search: &str, mailbox: &str) -> ListQuery {
    ListQuery {
        start: 0,
        limit: 200,
        search: search.into(),
        mailbox: mailbox.into(),
    }
}

/// The six samples of the seed, read the same way on every product:
/// listed, searched, and each one opened, its text, HTML, image, CSV,
/// non-ASCII subject and Cc read through the shared types.
pub async fn reads_the_seed(p: &dyn MailProvider, search: &str) {
    let all = p.list(&query("")).await.expect("list");
    assert!(all.matched >= 6, "the seed's six: {}", all.matched);
    let find = |part: &str| -> String {
        all.messages
            .iter()
            .find(|m| m.subject.contains(part))
            .map(|m| m.id.clone())
            .unwrap_or_else(|| panic!("the seed has \"{part}\""))
    };
    let found = p.list(&query(search)).await.expect("search");
    assert!(
        found.messages.iter().any(|m| m.subject.contains("Reset")),
        "the search {search} finds the reset"
    );
    let plain = p.message(&find("Welcome")).await.expect("plain");
    assert!(!plain.text.trim().is_empty(), "the plain message's text");
    let report = p.message(&find("weekly report")).await.expect("html");
    assert!(!report.html.is_empty(), "the report's HTML");
    assert!(!hs_core::html::links(&report.html).is_empty(), "its link");
    let png = report
        .attachments
        .iter()
        .find(|a| a.is_image())
        .expect("the chart");
    assert!(png.inline, "the chart is inline");
    let bytes = p.part(&report.id, &png.part_id).await.expect("the image");
    assert!(bytes.starts_with(b"\x89PNG"), "a PNG");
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
    assert!(unicode.subject.contains("日本語"), "{}", unicode.subject);
    let meeting = p.message(&find("meeting")).await.expect("meeting");
    assert_eq!(meeting.cc.len(), 2, "the meeting's Cc");
    let reset = p.message(&find("Reset")).await.expect("reset");
    let raw = p.raw(&reset.id).await.expect("raw");
    assert!(String::from_utf8_lossy(&raw).contains("Subject:"));
    let headers = p.headers(&reset.id).await.expect("headers");
    assert!(
        headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("subject"))
    );
}

/// What the list holds, by id, with each read flag: compared before and
/// after a write test, so the bench is left as it was.
pub async fn snapshot(p: &dyn MailProvider, mailbox: &str) -> Vec<(String, Option<bool>)> {
    let mut v: Vec<(String, Option<bool>)> = p
        .list(&in_mailbox("", mailbox))
        .await
        .expect("list")
        .messages
        .iter()
        .map(|m| (m.id.clone(), m.read))
        .collect();
    v.sort();
    v
}

/// Send one message of the test's own, find it by `search` (which must
/// match its subject), and give it back.
pub async fn send_own(
    p: &dyn MailProvider,
    host: &str,
    port: u16,
    to: &str,
    subject: &str,
    search: &str,
    mailbox: &str,
) -> Summary {
    send(host, port, to, subject);
    let start = Instant::now();
    loop {
        assert!(start.elapsed() < Duration::from_secs(10), "it arrived");
        tokio::time::sleep(Duration::from_millis(200)).await;
        if let Some(m) = p
            .list(&in_mailbox(search, mailbox))
            .await
            .expect("search")
            .messages
            .into_iter()
            .find(|m| m.subject == subject)
        {
            return m;
        }
    }
}

/// A product's Test Connection says its name.
pub async fn tests_as(cfg: &ConnectConfig, name: &str) {
    let detail = provider::test(cfg).await.expect("Test Connection");
    assert!(detail.starts_with(name), "{detail}");
}

/// A token for this run's own subjects.
pub fn token() -> String {
    format!(
        "hslive{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0)
    )
}
