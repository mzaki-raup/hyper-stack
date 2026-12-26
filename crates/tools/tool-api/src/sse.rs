//! Server-Sent Events (docs/tools/api-client.md, the event stream
//! addendum): the parser, by the HTML standard's rules, and the loop that
//! follows a stream and asks for it again when it drops.

use std::time::Duration;

use crate::send::{self, Prepared};
use crate::ws::{Entry, MAX_BYTES, State, Tell, Way, What};

/// How long to wait before asking again, until the server says otherwise.
const RETRY: Duration = Duration::from_secs(3);
/// The longest wait a server's `retry` is followed to.
const MAX_RETRY: Duration = Duration::from_secs(300);

/// Whether an answer is an event stream.
pub fn is_stream(content_type: &str) -> bool {
    content_type
        .split(';')
        .next()
        .is_some_and(|t| t.trim().eq_ignore_ascii_case("text/event-stream"))
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Message {
    /// The event's type; `message` when the server names none.
    pub event: String,
    /// The last id seen when it was sent, which may be an earlier one's.
    pub id: String,
    pub data: String,
}

/// Bytes in, events out. Split anywhere: a line, a character or a line
/// end may straddle two chunks.
#[derive(Debug, Default)]
pub struct Parser {
    line: Vec<u8>,
    /// The last byte was a CR: a LF after it is the same line end.
    after_cr: bool,
    /// A line has been read, so a byte order mark is no longer one.
    begun: bool,
    event: String,
    data: String,
    has_data: bool,
    last_id: String,
    retry: Option<Duration>,
    /// The event being read is over the cap and is let go.
    too_long: bool,
}

impl Parser {
    pub fn last_id(&self) -> &str {
        &self.last_id
    }

    /// The wait the server asked for.
    pub fn retry(&self) -> Option<Duration> {
        self.retry
    }

    /// A new connection: what was half read of the old one is dropped, the
    /// last id and the wait are kept.
    pub fn restart(&mut self) {
        *self = Self {
            last_id: std::mem::take(&mut self.last_id),
            retry: self.retry,
            ..Self::default()
        };
    }

    pub fn push(&mut self, bytes: &[u8]) -> Vec<Message> {
        let mut out = Vec::new();
        for &b in bytes {
            match b {
                b'\n' if self.after_cr => self.after_cr = false,
                b'\r' | b'\n' => {
                    self.after_cr = b == b'\r';
                    self.end_line(&mut out);
                }
                _ => {
                    self.after_cr = false;
                    if self.line.len() < MAX_BYTES {
                        self.line.push(b);
                    } else {
                        self.too_long = true;
                    }
                }
            }
        }
        out
    }

    fn end_line(&mut self, out: &mut Vec<Message>) {
        let raw = std::mem::take(&mut self.line);
        let text = String::from_utf8_lossy(&raw);
        let mut line = text.as_ref();
        if !std::mem::replace(&mut self.begun, true) {
            line = line.strip_prefix('\u{feff}').unwrap_or(line);
        }
        if line.is_empty() {
            self.dispatch(out);
            return;
        }
        let (field, value) = line.split_once(':').unwrap_or((line, ""));
        let value = value.strip_prefix(' ').unwrap_or(value);
        match field {
            "event" => self.event = value.to_string(),
            "data" => {
                if self.data.len() + value.len() > MAX_BYTES {
                    self.too_long = true;
                } else {
                    self.data.push_str(value);
                    self.data.push('\n');
                }
                self.has_data = true;
            }
            "id" if !value.contains('\0') => self.last_id = value.to_string(),
            "retry" if !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()) => {
                let ms = value.parse().unwrap_or(u64::MAX);
                self.retry = Some(Duration::from_millis(ms).min(MAX_RETRY));
            }
            // A comment (nothing before the colon) or a field the standard
            // does not name.
            _ => {}
        }
    }

    fn dispatch(&mut self, out: &mut Vec<Message>) {
        let event = std::mem::take(&mut self.event);
        let mut data = std::mem::take(&mut self.data);
        let whole = !std::mem::take(&mut self.too_long);
        if std::mem::take(&mut self.has_data) && whole {
            data.pop();
            out.push(Message {
                event: if event.is_empty() {
                    "message".into()
                } else {
                    event
                },
                id: self.last_id.clone(),
                data,
            });
        }
    }
}

fn entry(m: Message) -> Entry {
    Entry {
        way: Way::Received,
        what: What::Event,
        at: crate::ws::now(),
        size: m.data.len(),
        name: m.event,
        id: m.id,
        text: m.data,
    }
}

/// Read `resp` as events, and ask again whenever it ends, until the task
/// is stopped, the server says there is no more (204) or it answers with
/// something that is not a stream.
pub(crate) async fn follow(
    mut resp: reqwest::Response,
    client: &reqwest::Client,
    p: &Prepared,
    i18n: &hs_core::i18n::I18n,
    tell: &Tell,
) {
    let mut parser = Parser::default();
    loop {
        while let Ok(Some(chunk)) = resp.chunk().await {
            for m in parser.push(&chunk) {
                tell.push(entry(m));
            }
        }
        parser.restart();
        // Ask again until the server is back.
        resp = loop {
            let wait = parser.retry().unwrap_or(RETRY);
            tell.state(State::Waiting(wait));
            tokio::time::sleep(wait).await;
            let mut again = p.clone();
            if !parser.last_id().is_empty() {
                again
                    .headers
                    .retain(|(k, _)| !k.eq_ignore_ascii_case("last-event-id"));
                again
                    .headers
                    .push(("Last-Event-ID".into(), parser.last_id().to_string()));
            }
            let Ok(resp) = send::ask(client, &again, i18n).await else {
                continue;
            };
            if resp.status() == reqwest::StatusCode::NO_CONTENT {
                tell.state(State::Closed);
                return;
            }
            if resp.status().is_success() && is_stream(send::content_type(&resp)) {
                break resp;
            }
            // A server on its way back up answers 5xx for a while.
            if !resp.status().is_server_error() {
                let why = i18n.t_args(
                    "api-sse-not-a-stream",
                    &[("status", &resp.status().to_string())],
                );
                tell.state(State::Failed(why));
                return;
            }
        };
        tell.state(State::Open(String::new()));
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use parking_lot::Mutex;

    use super::*;

    fn all(chunks: &[&[u8]]) -> Vec<Message> {
        let mut p = Parser::default();
        chunks.iter().flat_map(|c| p.push(c)).collect()
    }

    fn message(event: &str, id: &str, data: &str) -> Message {
        Message {
            event: event.into(),
            id: id.into(),
            data: data.into(),
        }
    }

    /// One stream with every rule in it, cut at every place it can be.
    #[test]
    fn a_stream_reads_the_same_wherever_it_is_cut() {
        let stream = "\u{feff}: a comment\r\n\
            event: price\r\nid: 7\r\ndata: {\"é\":1}\r\ndata:  two\r\n\r\n\
            data\n\n\
            event: nothing to say\n\n\
            retry: 250\rdata:last\r\rid: 8\ndata: cut off"
            .as_bytes();
        let wanted = vec![
            message("price", "7", "{\"é\":1}\n two"),
            message("message", "7", ""),
            message("message", "7", "last"),
        ];
        assert_eq!(all(&[stream]), wanted);
        for cut in 1..stream.len() {
            let (a, b) = stream.split_at(cut);
            assert_eq!(all(&[a, b]), wanted, "cut at {cut}");
        }
        let bytes: Vec<&[u8]> = stream.chunks(1).collect();
        assert_eq!(all(&bytes), wanted);
    }

    #[test]
    fn the_id_and_the_wait_outlive_a_connection() {
        let mut p = Parser::default();
        p.push(b"id: 4\nretry: 250\ndata: x\n\nretry: soon\ndata: half");
        p.restart();
        assert_eq!(
            (p.last_id(), p.retry()),
            ("4", Some(Duration::from_millis(250)))
        );
        assert_eq!(p.push(b"data: y\n\n"), vec![message("message", "4", "y")]);
        p.push(b"id\nretry: 99999999999999999999999\n\n");
        assert_eq!((p.last_id(), p.retry()), ("", Some(MAX_RETRY)));
    }

    #[test]
    fn a_stream_is_told_by_its_type() {
        assert!(is_stream("text/event-stream; charset=utf-8") && is_stream("Text/Event-Stream"));
        assert!(!is_stream("application/json") && !is_stream(""));
    }

    /// A server that follows its script: one answer per connection.
    /// Gives back the request heads it saw.
    fn serve(answers: Vec<(&'static str, bool)>) -> (String, Arc<Mutex<Vec<String>>>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
        let url = format!(
            "http://{}/events",
            listener.local_addr().expect("its address")
        );
        let seen = Arc::new(Mutex::new(Vec::new()));
        let heads = seen.clone();
        std::thread::spawn(move || {
            for (answer, hold) in answers {
                let Ok((mut tcp, _)) = listener.accept() else {
                    return;
                };
                let mut head = [0u8; 4096];
                let n = tcp.read(&mut head).unwrap_or(0);
                heads
                    .lock()
                    .push(String::from_utf8_lossy(&head[..n]).to_lowercase());
                let _ = tcp.write_all(answer.as_bytes());
                if hold {
                    // Until the client goes away.
                    let _ = tcp.read(&mut head);
                    heads.lock().push("gone".into());
                }
            }
        });
        (url, seen)
    }

    fn prepared(url: String) -> Prepared {
        Prepared {
            method: "GET".into(),
            url,
            headers: Vec::new(),
            body: send::BodyData::None,
            timeout_secs: 1,
            auth: send::DynamicAuth::None,
            client: crate::client::ClientSpec {
                proxy: crate::client::ProxySpec::None,
                ..Default::default()
            },
        }
    }

    const STREAM: &str =
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n";

    /// The time limit is a whole answer's: a body that never ends is cut
    /// off by it, a stream is not. The stream is asked for again with the
    /// last id, and the server's 204 ends it.
    #[tokio::test]
    async fn a_stream_outlasts_the_limit_and_is_asked_for_again() {
        let i18n = hs_core::i18n::I18n::load("en");
        let (url, _) = serve(vec![(
            "HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\nhalf",
            true,
        )]);
        let e = send::send_prepared(&prepared(url), &i18n).await;
        assert_eq!(
            e.expect_err("cut off"),
            i18n.t_args("api-send-timeout", &[("seconds", "1")])
        );

        let first = format!("{STREAM}retry: 1200\nid: 41\ndata: one\n\n").leak();
        let second = format!("{STREAM}data: two\n\n").leak();
        let (url, seen) = serve(vec![
            (first, false),
            (second, false),
            ("HTTP/1.1 204 No Content\r\n\r\n", false),
        ]);
        let p = prepared(url);
        let Ok(send::Answer::Events { head, client, resp }) = send::open(&p, &i18n).await else {
            panic!("an event stream");
        };
        assert_eq!((head.status, head.body.len()), (200, 0));
        let talk = Arc::new(Mutex::new(crate::ws::Talk::default()));
        let tell = Tell::silent(talk.clone());
        tell.events();
        tokio::time::timeout(
            Duration::from_secs(20),
            follow(resp, &client, &p, &i18n, &tell),
        )
        .await
        .expect("the 204 ends it");
        let talk = talk.lock();
        let got: Vec<_> = talk
            .log
            .entries()
            .iter()
            .map(|e| (e.id.as_str(), e.text.as_str()))
            .collect();
        assert_eq!(got, [("41", "one"), ("41", "two")]);
        assert_eq!(talk.state, State::Closed);
        let seen = seen.lock();
        assert!(!seen[0].contains("last-event-id"));
        assert!(seen[1].contains("last-event-id: 41") && seen[2].contains("last-event-id: 41"));
    }
}
