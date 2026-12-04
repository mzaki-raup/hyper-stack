//! Delete and the read flag against a running Mailpit (FEAT-0150), on mail
//! of the test's own: it sends three messages over SMTP to a test-only
//! recipient, marks and deletes only those, and leaves the bench's seeded
//! messages as it found them. It never calls Delete All.
//!
//! Skips itself unless `HS_MAILPIT` names the server's HTTP address; the
//! SMTP port is `HS_MAILPIT_SMTP` (default 1025) on the same host:
//!
//! ```text
//! HS_MAILPIT=http://127.0.0.1:8025 cargo test -p tool-email --test mailpit_live_writes
//! ```

use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

use hs_core::service_auth::Auth;
use hs_core::service_http::Tls;
use tool_email::profile::ConnectConfig;
use tool_email::provider::{self, ListQuery, MailProvider, Summary};

const RECIPIENT: &str = "live-test@bench.test";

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

/// One message over plain SMTP: just the exchange a catcher needs.
fn send(host: &str, port: u16, subject: &str) {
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
        (format!("RCPT TO:<{RECIPIENT}>\r\n"), "250"),
        ("DATA\r\n".to_string(), "354"),
    ] {
        writer.write_all(say.as_bytes()).expect("write");
        expect(code);
    }
    let body = format!(
        "From: live@bench.test\r\nTo: {RECIPIENT}\r\nSubject: {subject}\r\n\r\nA message of the live test.\r\n.\r\n"
    );
    writer.write_all(body.as_bytes()).expect("write");
    expect("250");
    writer.write_all(b"QUIT\r\n").expect("write");
}

async fn mine(p: &dyn MailProvider, token: &str) -> Vec<Summary> {
    p.list(&ListQuery {
        start: 0,
        limit: 50,
        search: format!("to:{RECIPIENT} subject:{token}"),
        mailbox: String::new(),
    })
    .await
    .expect("search")
    .messages
}

#[test]
fn mailpit_live_marks_and_deletes_its_own_messages_only() {
    let Some(cfg) = server() else {
        eprintln!("skipped: set HS_MAILPIT to a Mailpit's HTTP address");
        return;
    };
    let host = cfg
        .url
        .split_once("://")
        .map(|(_, r)| r)
        .unwrap_or(&cfg.url)
        .split([':', '/'])
        .next()
        .unwrap_or("127.0.0.1")
        .to_string();
    let port: u16 = std::env::var("HS_MAILPIT_SMTP")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(1025);
    let token = format!(
        "hslive{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0)
    );
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("runtime");
    rt.block_on(async {
        let p = provider::open(&cfg).expect("opens");
        let everything = ListQuery {
            start: 0,
            limit: 200,
            search: String::new(),
            mailbox: String::new(),
        };
        let before = p.list(&everything).await.expect("list");
        let others: Vec<(String, Option<bool>)> = before
            .messages
            .iter()
            .map(|m| (m.id.clone(), m.read))
            .collect();
        for n in 1..=3 {
            send(&host, port, &format!("{token} message {n}"));
        }
        let start = Instant::now();
        let mut found = Vec::new();
        while found.len() < 3 {
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "the three arrived"
            );
            tokio::time::sleep(Duration::from_millis(200)).await;
            found = mine(p.as_ref(), &token).await;
        }
        let ids: Vec<String> = found.iter().map(|m| m.id.clone()).collect();
        assert!(
            found.iter().all(|m| m.read == Some(false)),
            "new mail is unread"
        );
        // Mark Read, then Mark Unread, on the test's own messages.
        p.mark(&ids[..2], true).await.expect("mark read");
        let now = mine(p.as_ref(), &token).await;
        let read = now.iter().filter(|m| m.read == Some(true)).count();
        assert_eq!(read, 2);
        p.mark(&ids[..2], false).await.expect("mark unread");
        assert!(
            mine(p.as_ref(), &token)
                .await
                .iter()
                .all(|m| m.read == Some(false))
        );
        // Delete one, then the other two.
        p.delete(&ids[..1]).await.expect("delete one");
        assert_eq!(mine(p.as_ref(), &token).await.len(), 2);
        p.delete(&ids[1..]).await.expect("delete two");
        assert!(mine(p.as_ref(), &token).await.is_empty());
        // An empty selection deletes nothing.
        p.delete(&[]).await.expect("nothing");
        // The bench's own mail is as it was, read flags and all.
        let after = p.list(&everything).await.expect("list");
        let now: Vec<(String, Option<bool>)> = after
            .messages
            .iter()
            .map(|m| (m.id.clone(), m.read))
            .collect();
        assert_eq!(now, others, "the bench's messages are untouched");
    });
}
