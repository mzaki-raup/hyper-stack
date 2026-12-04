//! Mail is private and often holds a secret (`docs/tools/email.md` §6): a
//! message's subject, its recipients, its body and its links reach no log
//! line, whatever the tab reads - a list, a search, a message, its source,
//! a part - and whether the server answers or fails; and the AI context
//! holds no body until Share Body with AI is on.
//!
//! The process's tracing subscriber is this file's own (a file is its own
//! test binary), set once, at the most verbose level, so every line any
//! crate writes - reqwest's and hyper's included - is checked.

use std::sync::Arc;
use std::time::{Duration, Instant};

use hs_core::runtime::{AppRuntime, NoopWaker};
use hs_core::service_auth::Auth;
use hs_core::service_http::Tls;
use parking_lot::Mutex;
use tool_email::profile::ConnectConfig;
use tool_email::provider::ListQuery;
use tool_email::runner::{Cmd, Session, Status};

mod common;

const SUBJECT: &str = "Reset-Subject-7f3a";
const RECIPIENT: &str = "ada-7f3a@bench.test";
const BODY: &str = "Body-Words-7f3a";
const LINK: &str = "https://shop.test/reset?t=Link-Token-7f3a";

/// A `tracing` writer into a shared buffer.
struct Writer(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Writer {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn wait<T>(what: &str, mut f: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(v) = f() {
            return v;
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "waited for {what}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_message_reaches_no_log_line_and_no_ai_context_until_shared() {
    let buf = Arc::new(Mutex::new(Vec::<u8>::new()));
    let sink = buf.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_writer(move || Writer(sink.clone()))
        .finish();
    tracing::subscriber::set_global_default(subscriber).expect("the only subscriber");

    let id = "Msg7f3a";
    let summary = format!(
        r#"{{"ID":"{id}","MessageID":"m@bench.test","Read":false,
        "From":{{"Name":"","Address":"app@shop.test"}},
        "To":[{{"Name":"Ada","Address":"{RECIPIENT}"}}],"Cc":[],"Bcc":[],"ReplyTo":[],
        "Subject":"{SUBJECT}","Created":"2026-12-04T10:00:00Z","Tags":[],"Size":900,
        "Attachments":0,"Snippet":"{BODY}"}}"#
    );
    let page = format!(
        r#"{{"total":1,"unread":1,"messages_count":1,"messages_unread":1,"start":0,"tags":[],"messages":[{summary}]}}"#
    );
    let message = format!(
        r#"{{"ID":"{id}","MessageID":"m@bench.test","From":{{"Name":"","Address":"app@shop.test"}},
        "To":[{{"Name":"Ada","Address":"{RECIPIENT}"}}],"Cc":[],"Bcc":[],"ReplyTo":[],
        "Subject":"{SUBJECT}","Date":"2026-12-04T10:00:00Z","Tags":[],"Size":900,
        "Text":"{BODY} {LINK}","HTML":"<p>{BODY}</p><a href=\"{LINK}\">reset</a>",
        "Inline":[],"Attachments":[{{"PartID":"2","FileName":"{SUBJECT}.txt",
        "ContentType":"text/plain","ContentID":"","Size":5}}]}}"#
    );
    let raw = format!("To: {RECIPIENT}\r\nSubject: {SUBJECT}\r\n\r\n{BODY} {LINK}");
    let runtime = AppRuntime::new(Arc::new(NoopWaker)).expect("runtime");
    let (url, _) = runtime.handle().block_on(async {
        common::serve(vec![
            (
                "/api/v1/info",
                200,
                r#"{"Version":"v1.34.1","Messages":1,"Unread":1}"#.into(),
            ),
            ("/api/v1/messages", 200, page.clone()),
            ("/api/v1/search", 200, page.clone()),
            ("/api/v1/message/Msg7f3a", 200, message.clone()),
            (
                "/api/v1/message/Msg7f3a/headers",
                200,
                format!(r#"{{"Subject":["{SUBJECT}"],"To":["{RECIPIENT}"]}}"#),
            ),
            ("/api/v1/message/Msg7f3a/raw", 200, raw.clone()),
            ("/api/v1/message/Msg7f3a/part/2", 200, BODY.into()),
            // A message the server refuses, with its words echoing it.
            (
                "/api/v1/message/Gone",
                404,
                format!("no message {SUBJECT} {RECIPIENT}"),
            ),
        ])
        .await
    });
    let cfg = ConnectConfig {
        kind: "mailpit".into(),
        url,
        auth: Auth::None,
        tls: Tls::default(),
        timeout: Duration::from_secs(5),
        mailboxes: Vec::new(),
    };
    let session = Session::spawn(&runtime, cfg);
    wait("the session", || {
        (session.status() == Status::Ready).then_some(())
    });
    // A list, and a search for the recipient - what the user typed.
    for search in ["", &format!("to:{RECIPIENT} subject:{SUBJECT}")] {
        assert!(session.send(Cmd::List(ListQuery {
            start: 0,
            limit: 50,
            search: search.to_string(),
            mailbox: String::new(),
        })));
        let (_, r) = wait("a list", || session.take_listing());
        assert_eq!(r.expect("listed").messages[0].subject, SUBJECT);
    }
    assert!(session.send(Cmd::Message(id.into())));
    let (_, r) = wait("the message", || session.take_message());
    let (m, _) = r.expect("read");
    assert!(session.send(Cmd::Raw(id.into())));
    wait("the source", || session.take_raw()).1.expect("raw");
    assert!(session.send(Cmd::Part(id.into(), "2".into())));
    wait("the part", || session.take_part()).1.expect("part");
    assert!(session.send(Cmd::Message("Gone".into())));
    assert!(wait("a refusal", || session.take_message()).1.is_err());
    drop(session);

    // The AI context: header facts, and the body only once shared.
    let off = tool_email::context::ai_context("Mail (Mailpit 1.34.1)", None, Some(&m), false);
    assert!(
        off.contains(SUBJECT) && off.contains(RECIPIENT),
        "header facts"
    );
    assert!(!off.contains(BODY) && !off.contains(LINK), "no body: {off}");
    let on = tool_email::context::ai_context("Mail (Mailpit 1.34.1)", None, Some(&m), true);
    assert!(on.contains(BODY), "the body once shared");

    let log = String::from_utf8_lossy(&buf.lock()).to_string();
    assert!(
        log.contains("email: read message Msg7f3a"),
        "the reads were logged by id: {log}"
    );
    for needle in [SUBJECT, RECIPIENT, BODY, "Link-Token-7f3a", "7f3a%40"] {
        assert!(!log.contains(needle), "{needle} reached the log:\n{log}");
    }
}
