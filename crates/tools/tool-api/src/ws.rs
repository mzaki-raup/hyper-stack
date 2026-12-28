//! WebSocket sessions (docs/tools/api-client.md, the WebSocket addendum):
//! the handshake through the request's own HTTP client, so its proxy,
//! certificate, cookies and authentication apply, then the socket on the
//! runtime, writing a capped log.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use parking_lot::Mutex;
use tokio::sync::mpsc;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::handshake::{client::generate_key, derive_accept_key};
use tokio_tungstenite::tungstenite::protocol::{Role, WebSocketConfig};
use tokio_tungstenite::tungstenite::{Error as WsError, Message};

use crate::model::{MessageKind, SavedMessage};
use crate::send::{self, Prepared};

/// The most messages a conversation keeps, and the most bytes; the oldest
/// go first. One message over the second closes the socket.
pub const MAX_ENTRIES: usize = 1_000;
pub const MAX_BYTES: usize = 16 * 1024 * 1024;

/// How long Disconnect waits for the server to answer the close.
const CLOSE_WAIT: Duration = Duration::from_secs(2);

/// Whether a resolved URL is a WebSocket's.
pub fn is_ws(url: &str) -> bool {
    let scheme = url.trim_start().split("://").next().unwrap_or_default();
    url.contains("://") && (scheme.eq_ignore_ascii_case("ws") || scheme.eq_ignore_ascii_case("wss"))
}

/// The `http(s)` address the handshake is sent to.
fn http_url(url: &str) -> String {
    match url.split_once("://") {
        Some((s, rest)) if s.eq_ignore_ascii_case("ws") => format!("http://{rest}"),
        Some((s, rest)) if s.eq_ignore_ascii_case("wss") => format!("https://{rest}"),
        _ => url.to_string(),
    }
}

/// `url` as a WebSocket's, or as HTTP's: the scheme changes, encrypted
/// stays encrypted, and an empty one starts as `wss://`.
pub fn with_scheme(url: &str, ws: bool) -> String {
    match (url.split_once("://"), ws) {
        (None, true) if url.trim().is_empty() => "wss://".into(),
        (Some((s, rest)), true) if s.eq_ignore_ascii_case("http") => format!("ws://{rest}"),
        (Some((s, rest)), true) if s.eq_ignore_ascii_case("https") => format!("wss://{rest}"),
        (Some(_), false) => http_url(url),
        _ => url.to_string(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    Sent,
    Received,
}

/// What a row of the conversation is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum What {
    Text,
    Binary,
    Ping,
    Pong,
    Close,
    /// Of an event stream.
    Event,
    /// Of a gRPC call: a message, the metadata before the first one, and
    /// the outcome with the trailers.
    Message,
    Metadata,
    Status,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub way: Way,
    pub what: What,
    /// `HH:MM:SS.mmm`, local time.
    pub at: String,
    /// On the wire, before Base64.
    pub size: usize,
    /// An event's type and id; empty for a socket's messages.
    pub name: String,
    pub id: String,
    /// The text; Base64 for binary, a ping and a pong; `code reason` for a
    /// close.
    pub text: String,
}

fn entry(way: Way, m: &Message) -> Option<Entry> {
    use base64::Engine;
    let b64 = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
    let (what, text) = match m {
        Message::Text(t) => (What::Text, t.as_str().to_string()),
        Message::Binary(b) => (What::Binary, b64(b)),
        Message::Ping(b) => (What::Ping, b64(b)),
        Message::Pong(b) => (What::Pong, b64(b)),
        Message::Close(c) => (
            What::Close,
            c.as_ref()
                .map(|c| format!("{} {}", u16::from(c.code), c.reason))
                .unwrap_or_default()
                .trim_end()
                .to_string(),
        ),
        Message::Frame(_) => return None,
    };
    Some(Entry {
        way,
        what,
        at: now(),
        size: m.len(),
        name: String::new(),
        id: String::new(),
        text,
    })
}

/// The time of an entry.
pub(crate) fn now() -> String {
    chrono::Local::now().format("%H:%M:%S%.3f").to_string()
}

impl Entry {
    fn bytes(&self) -> usize {
        self.name.len() + self.id.len() + self.text.len()
    }
}

/// The conversation, capped.
#[derive(Debug, Default)]
pub struct Log {
    entries: VecDeque<Entry>,
    bytes: usize,
    dropped: usize,
    version: u64,
}

impl Log {
    pub fn push(&mut self, e: Entry) {
        self.bytes += e.bytes();
        self.entries.push_back(e);
        while self.entries.len() > MAX_ENTRIES || (self.bytes > MAX_BYTES && self.entries.len() > 1)
        {
            if let Some(old) = self.entries.pop_front() {
                self.bytes -= old.bytes();
                self.dropped += 1;
            }
        }
        self.version += 1;
    }

    pub fn clear(&mut self) {
        *self = Self {
            version: self.version + 1,
            ..Self::default()
        };
    }

    pub fn entries(&self) -> &VecDeque<Entry> {
        &self.entries
    }

    /// How many of the oldest are gone.
    pub fn dropped(&self) -> usize {
        self.dropped
    }

    /// Moves with every change, for what is drawn from the log.
    pub fn version(&self) -> u64 {
        self.version
    }
}

/// A saved or composed message as it goes on the wire. `Err` is what is
/// wrong with its Base64.
pub fn message(kind: MessageKind, text: &str) -> Result<Message, String> {
    use base64::Engine;
    match kind {
        MessageKind::Text | MessageKind::Json => Ok(Message::text(text)),
        MessageKind::Binary => {
            let compact: String = text.split_whitespace().collect();
            base64::engine::general_purpose::STANDARD
                .decode(compact)
                .map(Message::binary)
                .map_err(|e| e.to_string())
        }
    }
}

impl SavedMessage {
    /// The name shown for it: its own, else the start of its text.
    pub fn title(&self) -> String {
        let name = self.name.trim();
        if name.is_empty() {
            preview(&self.text, 40)
        } else {
            name.to_string()
        }
    }
}

/// One line of at most `max` characters.
pub fn preview(text: &str, max: usize) -> String {
    let mut out = String::with_capacity(max.min(text.len()));
    for (n, c) in text.chars().enumerate() {
        if n == max {
            out.push('…');
            break;
        }
        out.push(if c.is_control() { ' ' } else { c });
    }
    out
}

/// Where a connection stands.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum State {
    #[default]
    Closed,
    Connecting,
    /// The subprotocol the server chose, or empty.
    Open(String),
    /// An event stream that ended, asked for again after this long.
    Waiting(Duration),
    /// Ended by an error.
    Failed(String),
}

/// A conversation: the socket's task writes it, the tab reads it. Shared
/// rather than sent over a channel, because a tab in the background is
/// not drawn and drains nothing: its channel would fill, the task would
/// wait on it, and the server's pings would go unanswered. The log's cap
/// is what bounds it.
#[derive(Debug, Default)]
pub struct Talk {
    pub state: State,
    /// An event stream's, not a socket's.
    pub events: bool,
    /// A gRPC call's.
    pub call: bool,
    pub log: Log,
}

#[derive(Debug)]
enum Order {
    Send(Message),
    Close,
}

/// A connecting or open socket. Dropping it ends the socket.
pub struct Session {
    orders: mpsc::Sender<Order>,
    talk: Arc<Mutex<Talk>>,
    task: tokio::task::AbortHandle,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Session {
    pub fn open(s: &hs_core::Services, p: Prepared) -> Self {
        let (orders, inbox) = mpsc::channel(64);
        let talk = Arc::new(Mutex::new(Talk {
            state: State::Connecting,
            ..Talk::default()
        }));
        let tell = Tell::new(s, talk.clone());
        let i18n = s.i18n.clone();
        let task = s.runtime.spawn(async move {
            let ended = match connect(&p, &i18n).await {
                Ok((socket, protocol)) => {
                    // Cookies the handshake set, kept for the next start.
                    if let Some(jar) = &p.client.cookies
                        && let Err(e) = jar.0.flush()
                    {
                        tracing::warn!("the cookie jar could not be stored: {e}");
                    }
                    tell.state(State::Open(protocol));
                    converse(socket, inbox, &tell).await
                }
                Err(e) => Some(e),
            };
            tell.state(ended.map_or(State::Closed, State::Failed));
        });
        Self {
            orders,
            talk,
            task: task.abort_handle(),
        }
    }

    pub fn talk(&self) -> Arc<Mutex<Talk>> {
        self.talk.clone()
    }

    /// `false` when the socket is gone or 64 messages already wait.
    pub fn send(&self, m: Message) -> bool {
        self.orders.try_send(Order::Send(m)).is_ok()
    }

    /// Say goodbye. `false` when it cannot be said, with too much waiting.
    pub fn close(&self) -> bool {
        self.orders.try_send(Order::Close).is_ok()
    }
}

/// Writes a conversation and wakes the window.
pub(crate) struct Tell {
    talk: Arc<Mutex<Talk>>,
    wake: Box<dyn Fn() + Send + Sync>,
}

impl Tell {
    pub fn new(s: &hs_core::Services, talk: Arc<Mutex<Talk>>) -> Self {
        let waker = s.runtime.waker();
        Self {
            talk,
            wake: Box::new(move || waker.request_repaint()),
        }
    }

    /// One that wakes no window.
    #[cfg(test)]
    pub fn silent(talk: Arc<Mutex<Talk>>) -> Self {
        Self {
            talk,
            wake: Box::new(|| {}),
        }
    }

    /// The conversation is an event stream's from here on.
    pub fn events(&self) {
        self.talk.lock().events = true;
        self.state(State::Open(String::new()));
    }

    pub fn push(&self, e: Entry) {
        self.talk.lock().log.push(e);
        (self.wake)();
    }

    pub fn state(&self, state: State) {
        self.talk.lock().state = state;
        (self.wake)();
    }

    fn entry(&self, way: Way, m: &Message) {
        if let Some(e) = entry(way, m) {
            self.push(e);
        }
    }
}

type Socket = WebSocketStream<reqwest::Upgraded>;

/// The handshake, and the subprotocol the server chose.
async fn connect(p: &Prepared, i18n: &hs_core::i18n::I18n) -> Result<(Socket, String), String> {
    let client = send::client_for(p, i18n)?;
    let mut p = p.clone();
    p.url = http_url(&p.url);
    p.method = "GET".into();
    let key = generate_key();
    let mut req = client
        .get(&p.url)
        .version(reqwest::Version::HTTP_11)
        .header("Connection", "Upgrade")
        .header("Upgrade", "websocket")
        .header("Sec-WebSocket-Version", "13")
        .header("Sec-WebSocket-Key", &key);
    for (k, v) in &p.headers {
        req = req.header(k.as_str(), v.as_str());
    }
    for (k, v) in send::dynamic_headers(&client, &p).await? {
        req = req.header(k.as_str(), v.as_str());
    }
    let wait = Duration::from_secs(p.timeout_secs.max(1));
    let shake = async {
        let resp = send::go(req)
            .await
            .map_err(|e| send::send_error(&e, i18n))?;
        if resp.status() != reqwest::StatusCode::SWITCHING_PROTOCOLS {
            return Err(refused(resp, i18n).await);
        }
        let header = |name: &str| {
            resp.headers()
                .get(name)
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default()
                .to_string()
        };
        if header("sec-websocket-accept") != derive_accept_key(key.as_bytes()) {
            return Err(i18n.t("api-ws-bad-accept"));
        }
        let protocol = header("sec-websocket-protocol");
        let upgraded = resp.upgrade().await.map_err(|e| e.to_string())?;
        Ok((upgraded, protocol))
    };
    let (upgraded, protocol) = tokio::time::timeout(wait, shake).await.map_err(|_| {
        i18n.t_args(
            "api-ws-timeout",
            &[("seconds", &wait.as_secs().to_string())],
        )
    })??;
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_BYTES))
        .max_frame_size(Some(MAX_BYTES));
    let socket = WebSocketStream::from_raw_socket(upgraded, Role::Client, Some(config)).await;
    Ok((socket, protocol))
}

/// The answer that was not an upgrade, as a sentence.
async fn refused(mut resp: reqwest::Response, i18n: &hs_core::i18n::I18n) -> String {
    let status = resp.status().to_string();
    let mut body = Vec::new();
    while body.len() < 4096
        && let Ok(Some(chunk)) = resp.chunk().await
    {
        body.extend_from_slice(&chunk);
    }
    let said = preview(String::from_utf8_lossy(&body).trim(), 300);
    if said.is_empty() {
        i18n.t_args("api-ws-refused", &[("status", &status)])
    } else {
        i18n.t_args(
            "api-ws-refused-body",
            &[("status", &status), ("body", &said)],
        )
    }
}

/// Both ways until the socket ends. `None` for a close, else what broke.
async fn converse(
    mut socket: Socket,
    mut inbox: mpsc::Receiver<Order>,
    tell: &Tell,
) -> Option<String> {
    loop {
        tokio::select! {
            order = inbox.recv() => match order {
                Some(Order::Send(m)) => {
                    if let Err(e) = socket.send(m.clone()).await {
                        return why(e);
                    }
                    tell.entry(Way::Sent, &m);
                }
                Some(Order::Close) | None => return say_goodbye(socket, tell).await,
            },
            got = socket.next() => match got {
                Some(Ok(m)) => tell.entry(Way::Received, &m),
                Some(Err(e)) => return why(e),
                None => return None,
            },
        }
    }
}

/// Send a close and take what still arrives until the server answers it.
async fn say_goodbye(mut socket: Socket, tell: &Tell) -> Option<String> {
    use tokio_tungstenite::tungstenite::protocol::{CloseFrame, frame::coding::CloseCode};
    let frame = CloseFrame {
        code: CloseCode::Normal,
        reason: "".into(),
    };
    if let Err(e) = socket.close(Some(frame.clone())).await {
        return why(e);
    }
    tell.entry(Way::Sent, &Message::Close(Some(frame)));
    let rest = async {
        while let Some(Ok(m)) = socket.next().await {
            tell.entry(Way::Received, &m);
        }
    };
    let _ = tokio::time::timeout(CLOSE_WAIT, rest).await;
    None
}

fn why(e: WsError) -> Option<String> {
    match e {
        WsError::ConnectionClosed | WsError::AlreadyClosed => None,
        e => Some(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio_tungstenite::tungstenite::handshake::server::{
        ErrorResponse, Request as Asked, Response as Answer,
    };
    use tokio_tungstenite::tungstenite::protocol::{CloseFrame, frame::coding::CloseCode};

    fn row(text: &str) -> Entry {
        Entry {
            name: String::new(),
            id: String::new(),
            way: Way::Received,
            what: What::Text,
            at: String::new(),
            size: text.len(),
            text: text.into(),
        }
    }

    #[test]
    fn a_scheme_says_what_a_url_is() {
        assert!(is_ws("ws://h/x") && is_ws("WSS://h"));
        assert!(!is_ws("https://h/?next=ws://x") && !is_ws("ws.example.com") && !is_ws(""));
        assert_eq!(with_scheme("https://h/a", true), "wss://h/a");
        assert_eq!(with_scheme("http://h/a", true), "ws://h/a");
        assert_eq!(with_scheme("wss://h/a", false), "https://h/a");
        assert_eq!(with_scheme("{{base}}/a", true), "{{base}}/a");
        assert_eq!(with_scheme("", true), "wss://");
    }

    #[test]
    fn the_log_drops_the_oldest_past_its_cap() {
        let mut log = Log::default();
        for i in 0..MAX_ENTRIES + 5 {
            log.push(row(&i.to_string()));
        }
        assert_eq!((log.entries().len(), log.dropped()), (MAX_ENTRIES, 5));
        assert_eq!(log.entries()[0].text, "5");

        // By size too, and the newest stays whatever its size.
        let mut log = Log::default();
        let half = "x".repeat(MAX_BYTES / 2 + 1);
        log.push(row(&half));
        log.push(row(&half));
        assert_eq!((log.entries().len(), log.dropped()), (1, 1));
        log.clear();
        assert_eq!((log.entries().len(), log.dropped()), (0, 0));
    }

    #[test]
    fn binary_is_typed_as_base64() {
        assert_eq!(
            message(MessageKind::Binary, "AAEC\n/w=="),
            Ok(Message::binary(vec![0u8, 1, 2, 255]))
        );
        assert!(message(MessageKind::Binary, "not base64!").is_err());
        assert_eq!(preview("a\nbcd", 3), "a b…");
    }

    fn prepared(url: String, token: &str) -> Prepared {
        Prepared {
            method: crate::model::WS.into(),
            url,
            headers: vec![
                ("X-Token".into(), token.into()),
                ("Sec-WebSocket-Protocol".into(), "chat".into()),
            ],
            body: send::BodyData::None,
            timeout_secs: 10,
            auth: send::DynamicAuth::None,
            client: crate::client::ClientSpec {
                proxy: crate::client::ProxySpec::None,
                http1: true,
                ..Default::default()
            },
        }
    }

    /// An echo that wants a header, answers `bye` with a close of its own
    /// and refuses anyone without the token.
    // The callback's error is tungstenite's own large type.
    #[allow(clippy::result_large_err)]
    async fn echo(listener: tokio::net::TcpListener) {
        while let Ok((tcp, _)) = listener.accept().await {
            tokio::spawn(async move {
                let check = |asked: &Asked, mut answer: Answer| {
                    if asked.headers().get("x-token").is_none_or(|t| t != "good") {
                        let mut no = ErrorResponse::new(Some("no such token".into()));
                        *no.status_mut() = 403u16.try_into().expect("a status");
                        return Err(no);
                    }
                    let headers = answer.headers_mut();
                    headers.insert("Sec-WebSocket-Protocol", "chat".parse().expect("a value"));
                    Ok(answer)
                };
                let Ok(mut ws) = tokio_tungstenite::accept_hdr_async(tcp, check).await else {
                    return;
                };
                while let Some(Ok(m)) = ws.next().await {
                    if m == Message::text("bye") {
                        let _ = ws
                            .close(Some(CloseFrame {
                                code: CloseCode::Library(4001),
                                reason: "told to go".into(),
                            }))
                            .await;
                    } else if !m.is_close() && ws.send(m).await.is_err() {
                        return;
                    }
                }
            });
        }
    }

    /// FEAT-0204: over a real socket - a header and a subprotocol, text
    /// and binary both ways, the server's close with its code, ours, and a
    /// refusal that says what the server said.
    #[tokio::test]
    async fn a_conversation_over_a_socket() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a port");
        let url = format!("ws://{}/feed", listener.local_addr().expect("its address"));
        tokio::spawn(echo(listener));
        let i18n = hs_core::i18n::I18n::load("en");

        let talk = async |orders: Vec<Order>| {
            let (socket, protocol) = connect(&prepared(url.clone(), "good"), &i18n)
                .await
                .expect("the handshake");
            assert_eq!(protocol, "chat");
            let talk = Arc::new(Mutex::new(Talk::default()));
            let tell = Tell {
                talk: talk.clone(),
                wake: Box::new(|| {}),
            };
            let (tx, inbox) = mpsc::channel(8);
            for order in orders {
                tx.send(order).await.expect("room");
            }
            let ended = converse(socket, inbox, &tell).await;
            let rows: Vec<_> = talk
                .lock()
                .log
                .entries()
                .iter()
                .map(|e| (e.way, e.what, e.text.clone()))
                .collect();
            (ended, rows)
        };

        // Ours: what was sent, its echo, and a close from both sides.
        let (ended, rows) = talk(vec![
            Order::Send(Message::text("hello")),
            Order::Send(Message::binary(vec![0u8, 255])),
            Order::Close,
        ])
        .await;
        assert_eq!(ended, None);
        for wanted in [
            (Way::Sent, What::Text, "hello"),
            (Way::Received, What::Text, "hello"),
            (Way::Sent, What::Binary, "AP8="),
            (Way::Received, What::Binary, "AP8="),
            (Way::Sent, What::Close, "1000"),
        ] {
            assert!(
                rows.iter().any(|(a, b, c)| (*a, *b, c.as_str()) == wanted),
                "{wanted:?} is missing from {rows:?}"
            );
        }

        // The server's: its code and reason, and no error.
        let (ended, rows) = talk(vec![Order::Send(Message::text("bye"))]).await;
        assert_eq!(ended, None);
        assert_eq!(
            rows.last().map(|r| (r.0, r.1, r.2.as_str())),
            Some((Way::Received, What::Close, "4001 told to go"))
        );

        let refusal = connect(&prepared(url.clone(), "bad"), &i18n)
            .await
            .expect_err("no token, no socket");
        assert!(
            refusal.contains("403") && refusal.contains("no such token"),
            "{refusal}"
        );
    }
}
