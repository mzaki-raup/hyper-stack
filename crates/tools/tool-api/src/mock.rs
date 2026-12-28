//! The mock server (docs/tools/api-client.md §13, ADR-044): a collection's
//! requests as routes, the rules that pick one, the templates in its saved
//! example, and the HTTP server that answers with it.

use std::collections::VecDeque;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use hs_core::environments::generated_value;
use hs_core::runtime::UiWaker;
use hs_core::secrets::looks_secret;
use http_body_util::{BodyExt, Full, LengthLimitError, Limited};
use hyper::body::{Bytes, Incoming};
use hyper::header::{ALLOW, CONTENT_TYPE, HeaderName, HeaderValue};
use hyper_util::rt::{TokioIo, TokioTimer};
use parking_lot::{Mutex, RwLock};
use regex::Regex;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

use crate::model::{Collection, Example, GRPC, Item, Kv, MASK, Request, WS};
use crate::openapi_export::{split_url, template_of};

/// The port a new Mock tab offers.
pub const DEFAULT_PORT: u16 = 4010;
/// Requests the log keeps.
const LOG_MAX: usize = 500;
/// The longest target the log writes out.
const TARGET_MAX: usize = 2000;
/// The largest request body read.
const BODY_MAX: usize = 10 * 1024 * 1024;
/// Connections served at once.
const CONNECTIONS_MAX: usize = 256;
/// How long a client may take to send its headers.
const HEADER_TIME: Duration = Duration::from_secs(30);

static PARAM: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\{([^{}]+)\}").expect("a valid pattern"));

/// One segment of a route's path.
#[derive(Debug, Clone)]
enum Segment {
    Written(String),
    /// Text with parameters in it: the pattern, its groups' names in order.
    Mixed(Regex, Vec<String>),
    Param(String),
}

impl Segment {
    fn of(text: &str) -> Self {
        let mut names = Vec::new();
        let mut pattern = String::from("^");
        let mut at = 0;
        for m in PARAM.captures_iter(text) {
            let (whole, name) = (m.get(0).expect("the match"), &m[1]);
            pattern.push_str(&regex::escape(&text[at..whole.start()]));
            pattern.push_str("(.+)");
            names.push(name.to_string());
            at = whole.end();
        }
        if names.is_empty() {
            return Self::Written(decode(text, false));
        }
        if names.len() == 1 && PARAM.replace(text, "").is_empty() {
            return Self::Param(names.remove(0));
        }
        pattern.push_str(&regex::escape(&text[at..]));
        pattern.push('$');
        match Regex::new(&pattern) {
            Ok(p) => Self::Mixed(p, names),
            Err(_) => Self::Written(text.to_string()),
        }
    }

    /// How exact it is; more is better.
    fn rank(&self) -> u8 {
        match self {
            Self::Written(_) => 2,
            Self::Mixed(..) => 1,
            Self::Param(_) => 0,
        }
    }

    /// Whether `text` fits, its parameters added to `into`.
    fn fits(&self, text: &str, into: &mut Vec<(String, String)>) -> bool {
        match self {
            Self::Written(w) => w == text,
            Self::Param(name) => {
                into.push((name.clone(), text.to_string()));
                !text.is_empty()
            }
            Self::Mixed(pattern, names) => {
                let Some(found) = pattern.captures(text) else {
                    return false;
                };
                for (i, name) in names.iter().enumerate() {
                    into.push((name.clone(), found[i + 1].to_string()));
                }
                true
            }
        }
    }
}

/// A request of the source, as the server answers it.
#[derive(Debug, Clone)]
pub struct Route {
    pub name: String,
    pub method: String,
    /// The path as the Routes table shows it, `/orders/{id}`.
    pub path: String,
    segments: Vec<Segment>,
    /// The enabled query parameters and headers: a value that holds a
    /// variable is `None`, which any value meets.
    query: Vec<(String, Option<String>)>,
    headers: Vec<(String, Option<String>)>,
    pub examples: Vec<Example>,
}

impl Route {
    fn of(r: &Request) -> Self {
        let (_, path, in_url) = split_url(&r.url);
        let (path, _) = template_of(&path);
        let rules = |list: &mut dyn Iterator<Item = &Kv>| -> Vec<(String, Option<String>)> {
            list.filter(|kv| kv.enabled && !kv.key.trim().is_empty())
                .map(|kv| {
                    let value = kv.value.trim();
                    let written = (!value.contains("{{")).then(|| value.to_string());
                    (kv.key.trim().to_string(), written)
                })
                .collect()
        };
        Self {
            name: r.name.clone(),
            method: r.method.to_ascii_uppercase(),
            segments: segments(&path).map(Segment::of).collect(),
            path,
            query: rules(&mut in_url.iter().chain(&r.params)),
            headers: rules(&mut r.headers.iter()),
            examples: r.examples.clone(),
        }
    }

    /// The example it answers with unless the caller names another.
    pub fn first_example(&self) -> Option<&Example> {
        let good = |e: &&Example| (200..300).contains(&e.status);
        self.examples
            .iter()
            .find(good)
            .or_else(|| self.examples.first())
    }
}

/// The path's segments; a slash at its end is not one more.
fn segments(path: &str) -> impl Iterator<Item = &str> {
    let path = path.strip_prefix('/').unwrap_or(path);
    let path = path.strip_suffix('/').unwrap_or(path);
    path.split('/').filter(move |_| !path.is_empty())
}

/// Every request of `c` as a route, in the sidebar's order.
pub fn routes(c: &Collection) -> Vec<Route> {
    fn walk(items: &[Item], out: &mut Vec<Route>) {
        for i in items {
            match i {
                Item::Folder(f) => walk(&f.items, out),
                Item::Request(r) if r.method == WS || r.method == GRPC => {}
                Item::Request(r) => out.push(Route::of(r)),
            }
        }
    }
    let mut out = Vec::new();
    walk(&c.items, &mut out);
    out
}

/// `%41` as the byte it stands for, and in a query `+` as a space. What is
/// no escape stays as it is.
pub(crate) fn decode(text: &str, query: bool) -> String {
    let bytes = text.as_bytes();
    let hex = |i: usize| bytes.get(i).and_then(|b| (*b as char).to_digit(16));
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match (bytes[i], hex(i + 1), hex(i + 2)) {
            (b'%', Some(a), Some(b)) => {
                out.push((a * 16 + b) as u8);
                i += 2;
            }
            (b'+', ..) if query => out.push(b' '),
            (b, ..) => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A request that came in.
#[derive(Debug, Default)]
pub struct Asked {
    pub method: String,
    /// The path with its query, as sent.
    pub target: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Asked {
    fn path(&self) -> &str {
        self.target.split('?').next().unwrap_or_default()
    }

    fn query(&self) -> Vec<(String, String)> {
        let query = self.target.split_once('?').map_or("", |(_, q)| q);
        query
            .split('&')
            .filter(|p| !p.is_empty())
            .map(|p| {
                let (k, v) = p.split_once('=').unwrap_or((p, ""));
                (decode(k, true), decode(v, true))
            })
            .collect()
    }

    fn header(&self, name: &str) -> Option<&str> {
        let found = self
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name));
        found.map(|(_, v)| v.as_str())
    }
}

/// What goes back, and what the log says answered.
#[derive(Debug, PartialEq)]
pub struct Answer {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
    pub by: String,
}

impl Answer {
    /// The server's own answer: why there is no example.
    fn refused(status: u16, why: String) -> Self {
        Self {
            status,
            headers: vec![("Content-Type".into(), "application/json".into())],
            body: json!({ "error": why }).to_string(),
            by: String::new(),
        }
    }
}

/// How many of `rules` are met, and whether all are.
fn met(rules: &[(String, Option<String>)], has: impl Fn(&str, Option<&str>) -> bool) -> usize {
    rules.iter().filter(|(k, v)| has(k, v.as_deref())).count()
}

/// The answer to `asked`: the best route's example, its templates filled.
pub fn answer(routes: &[Route], asked: &Asked) -> Answer {
    let path: Vec<String> = segments(asked.path()).map(|p| decode(p, false)).collect();
    let mut fitting: Vec<(&Route, Vec<(String, String)>)> = Vec::new();
    for r in routes.iter().filter(|r| r.segments.len() == path.len()) {
        let mut params = Vec::new();
        if (r.segments.iter().zip(&path)).all(|(s, p)| s.fits(p, &mut params)) {
            fitting.push((r, params));
        }
    }
    if fitting.is_empty() {
        let what = format!("no route for {} {}", asked.method, asked.path());
        return Answer::refused(404, what);
    }
    let has = |method: &str| fitting.iter().any(|(r, _)| r.method == method);
    let method = match asked.method.as_str() {
        "HEAD" if !has("HEAD") => "GET",
        m => m,
    };
    let query = asked.query();
    let is = |found: &str, want: Option<&str>| want.is_none_or(|w| w == found);
    let score = |r: &Route| {
        let ranks: Vec<u8> = r.segments.iter().map(Segment::rank).collect();
        let q = met(&r.query, |k, v| {
            query.iter().any(|(name, value)| name == k && is(value, v))
        });
        let h = met(&r.headers, |k, v| asked.header(k).is_some_and(|x| is(x, v)));
        (ranks, q == r.query.len(), q, h)
    };
    // `max_by_key` keeps the last of equals; the first in the sidebar wins.
    let best = fitting
        .iter()
        .rev()
        .filter(|(r, _)| r.method == method)
        .max_by_key(|(r, _)| score(r));
    let Some((route, params)) = best else {
        let mut allowed: Vec<&str> = fitting.iter().map(|(r, _)| r.method.as_str()).collect();
        allowed.sort_unstable();
        allowed.dedup();
        let what = format!("{} has no {}", asked.path(), asked.method);
        let mut a = Answer::refused(405, what);
        a.headers
            .push((ALLOW.as_str().to_string(), allowed.join(", ")));
        return a;
    };
    if route.examples.is_empty() {
        let mut a = Answer::refused(501, format!("{} has no saved example", route.name));
        a.by = route.name.clone();
        return a;
    }
    let example = match preferred(asked) {
        Some(Prefer::Code(code)) => route.examples.iter().find(|e| e.status == code),
        Some(Prefer::Name(name)) => route.examples.iter().find(|e| e.name == name),
        None => route.first_example(),
    };
    let Some(example) = example else {
        let mut a = Answer::refused(404, format!("{} has no such example", route.name));
        a.by = route.name.clone();
        return a;
    };
    let fill = Fill {
        asked,
        params,
        query: &query,
        body: serde_json::from_slice(&asked.body).ok(),
    };
    let headers: Vec<(String, String)> = example
        .headers
        .iter()
        .filter(|h| h.enabled && !h.key.trim().is_empty())
        .map(|h| (h.key.trim().to_string(), fill.text(&h.value, false)))
        .collect();
    let json = headers
        .iter()
        .any(|(k, v)| k.eq_ignore_ascii_case(CONTENT_TYPE.as_str()) && v.contains("json"));
    Answer {
        status: example.status,
        body: fill.text(&example.body, json),
        headers,
        by: format!("{} · {}", route.name, example.name),
    }
}

enum Prefer {
    Code(u16),
    Name(String),
}

/// `Prefer: code=404` or `Prefer: example=Sold Out` (RFC 7240).
fn preferred(asked: &Asked) -> Option<Prefer> {
    asked.header("prefer")?.split([',', ';']).find_map(|p| {
        let (k, v) = p.split_once('=')?;
        let v = v.trim().trim_matches('"');
        match k.trim().to_ascii_lowercase().as_str() {
            "code" => v.parse().ok().map(Prefer::Code),
            "example" => Some(Prefer::Name(v.to_string())),
            _ => None,
        }
    })
}

/// What an example's templates are filled from.
struct Fill<'a> {
    asked: &'a Asked,
    params: &'a [(String, String)],
    query: &'a [(String, String)],
    body: Option<Value>,
}

impl Fill<'_> {
    /// What `{{name}}` stands for; `None` for a name that is not one of
    /// the server's, which stays as it is written.
    fn value(&self, name: &str) -> Option<String> {
        // Never the computer's environment: the example may come from a
        // file someone else wrote, and the answer goes to whoever asked.
        if name.starts_with("$env:") {
            return None;
        }
        if name.starts_with('$') {
            return generated_value(name);
        }
        let part = name.strip_prefix("request.")?;
        let of = |list: &[(String, String)], key: &str| {
            let found = list.iter().find(|(k, _)| k == key);
            found.map(|(_, v)| v.clone()).unwrap_or_default()
        };
        if let Some(key) = part.strip_prefix("path.") {
            return Some(of(self.params, key));
        }
        if let Some(key) = part.strip_prefix("query.") {
            return Some(of(self.query, key));
        }
        if let Some(key) = part.strip_prefix("header.") {
            return Some(self.asked.header(key).unwrap_or_default().to_string());
        }
        if let Some(path) = part.strip_prefix("body.") {
            let pointer = format!("/{}", path.replace('.', "/"));
            let found = self.body.as_ref().and_then(|b| b.pointer(&pointer));
            return Some(match found {
                Some(Value::String(t)) => t.clone(),
                Some(Value::Null) | None => String::new(),
                Some(v) => v.to_string(),
            });
        }
        match part {
            "body" => Some(String::from_utf8_lossy(&self.asked.body).into_owned()),
            "method" => Some(self.asked.method.clone()),
            "url" => Some(self.asked.target.clone()),
            _ => None,
        }
    }

    /// `text` with its templates filled; in JSON, so that it stays JSON.
    fn text(&self, text: &str, json: bool) -> String {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        let mut in_string = false;
        while let Some(start) = rest.find("{{") {
            let Some(end) = rest[start..].find("}}").map(|e| start + e) else {
                break;
            };
            in_string = ends_in_string(&rest[..start], in_string);
            out.push_str(&rest[..start]);
            let written = &rest[start..end + 2];
            match self.value(written[2..written.len() - 2].trim()) {
                Some(v) if json => out.push_str(&as_json(&v, in_string)),
                Some(v) => out.push_str(&v),
                None => {
                    // `{{{` and the like: only the first brace is passed.
                    out.push('{');
                    rest = &rest[start + 1..];
                    continue;
                }
            }
            rest = &rest[end + 2..];
        }
        out.push_str(rest);
        out
    }
}

/// Whether the end of `text` lies inside a JSON string, when its start
/// does or does not.
fn ends_in_string(text: &str, mut inside: bool) -> bool {
    let mut escaped = false;
    for b in text.bytes() {
        match b {
            _ if escaped => escaped = false,
            b'\\' if inside => escaped = true,
            b'"' => inside = !inside,
            _ => {}
        }
    }
    inside
}

/// `v` as it is written in a JSON text: escaped inside a string; outside
/// one as it is when it is JSON by itself, else as a string.
fn as_json(v: &str, in_string: bool) -> String {
    let quoted = Value::String(v.to_string()).to_string();
    if in_string {
        quoted[1..quoted.len() - 1].to_string()
    } else if v.is_empty() {
        "null".to_string()
    } else if serde_json::from_str::<serde::de::IgnoredAny>(v).is_ok() {
        v.to_string()
    } else {
        quoted
    }
}

/// One line of the log.
#[derive(Debug, Clone)]
pub struct Logged {
    pub at: chrono::DateTime<chrono::Local>,
    pub method: String,
    pub target: String,
    pub status: u16,
    pub by: String,
    pub micros: u64,
}

/// `target` for the log: a value under a secret's name is masked.
fn safe_target(target: &str) -> String {
    let masked = match target.split_once('?') {
        None => target.to_string(),
        Some((path, query)) => {
            let parts: Vec<String> = query
                .split('&')
                .map(|p| match p.split_once('=') {
                    Some((k, v)) if !v.is_empty() && looks_secret(&decode(k, true)) => {
                        format!("{k}={MASK}")
                    }
                    _ => p.to_string(),
                })
                .collect();
            format!("{path}?{}", parts.join("&"))
        }
    };
    match masked.char_indices().nth(TARGET_MAX) {
        Some((cut, _)) => format!("{}…", &masked[..cut]),
        None => masked,
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub enum Status {
    #[default]
    Starting,
    Running(SocketAddr),
    Failed(String),
    Stopped,
}

/// What the server and the tab share.
#[derive(Default)]
pub struct Shared {
    /// Swapped whole when the source changes.
    pub routes: RwLock<Arc<Vec<Route>>>,
    pub log: Mutex<VecDeque<Logged>>,
    /// Requests answered since the start, and changes of the log.
    pub total: std::sync::atomic::AtomicU64,
    pub status: Mutex<Status>,
}

/// Listen on `addr` and answer until `cancel`. The port and every
/// connection are let go before it returns.
pub async fn run(
    addr: SocketAddr,
    shared: Arc<Shared>,
    cancel: CancellationToken,
    waker: Arc<dyn UiWaker>,
) -> Result<(), String> {
    let set = |s: Status| {
        *shared.status.lock() = s;
        waker.request_repaint();
    };
    let bound = match TcpListener::bind(addr).await {
        Ok(l) => l.local_addr().map(|a| (l, a)),
        Err(e) => Err(e),
    };
    let (listener, at) = match bound {
        Ok(b) => b,
        Err(e) => {
            let why = format!("{addr}: {e}");
            set(Status::Failed(why.clone()));
            return Err(why);
        }
    };
    set(Status::Running(at));
    let mut open = tokio::task::JoinSet::new();
    loop {
        tokio::select! {
            () = cancel.cancelled() => break,
            Some(_) = open.join_next() => {}
            came = listener.accept(), if open.len() < CONNECTIONS_MAX => match came {
                Ok((stream, _)) => {
                    let _ = stream.set_nodelay(true);
                    open.spawn(connection(stream, shared.clone(), waker.clone()));
                }
                // Out of handles, or a caller that left at once: not a
                // reason to stop, nor to spin.
                Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
            }
        }
    }
    drop(listener);
    open.shutdown().await;
    set(Status::Stopped);
    Ok(())
}

async fn connection(stream: tokio::net::TcpStream, shared: Arc<Shared>, waker: Arc<dyn UiWaker>) {
    let service = hyper::service::service_fn(move |req| {
        let (shared, waker) = (shared.clone(), waker.clone());
        async move {
            let answered = serve(req, &shared).await;
            waker.request_repaint();
            Ok::<_, Infallible>(answered)
        }
    });
    // An error is the caller's: it left, or did not speak HTTP.
    let _ = hyper::server::conn::http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(HEADER_TIME)
        .serve_connection(TokioIo::new(stream), service)
        .await;
}

async fn serve(req: hyper::Request<Incoming>, shared: &Shared) -> hyper::Response<Full<Bytes>> {
    let start = Instant::now();
    let (head, body) = req.into_parts();
    let mut asked = Asked {
        method: head.method.to_string(),
        target: head
            .uri
            .path_and_query()
            .map_or("/", |p| p.as_str())
            .to_string(),
        headers: head
            .headers
            .iter()
            .map(|(k, v)| {
                let value = String::from_utf8_lossy(v.as_bytes()).into_owned();
                (k.to_string(), value)
            })
            .collect(),
        body: Vec::new(),
    };
    let answered = match Limited::new(body, BODY_MAX).collect().await {
        Ok(b) => {
            asked.body = b.to_bytes().to_vec();
            let routes = shared.routes.read().clone();
            answer(&routes, &asked)
        }
        Err(e) if e.is::<LengthLimitError>() => {
            Answer::refused(413, "the request's body is over 10 MB".into())
        }
        Err(e) => Answer::refused(400, e.to_string()),
    };
    {
        let mut log = shared.log.lock();
        if log.len() == LOG_MAX {
            log.pop_front();
        }
        log.push_back(Logged {
            at: chrono::Local::now(),
            method: asked.method.clone(),
            target: safe_target(&asked.target),
            status: answered.status,
            by: answered.by.clone(),
            micros: start.elapsed().as_micros() as u64,
        });
    }
    shared
        .total
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    response(answered)
}

/// The answer as `hyper` sends it. The length and the connection are its
/// own to say, and a header no HTTP message can hold is left out.
fn response(a: Answer) -> hyper::Response<Full<Bytes>> {
    // 1xx is no answer by itself, and these two have no body.
    let status = hyper::StatusCode::from_u16(a.status)
        .ok()
        .filter(|s| !s.is_informational())
        .unwrap_or(hyper::StatusCode::INTERNAL_SERVER_ERROR);
    let body = match a.status {
        204 | 304 => String::new(),
        _ => a.body,
    };
    let mut r = hyper::Response::new(Full::new(Bytes::from(body)));
    *r.status_mut() = status;
    for (k, v) in &a.headers {
        let own = ["content-length", "transfer-encoding", "connection"];
        if own.iter().any(|o| k.eq_ignore_ascii_case(o)) {
            continue;
        }
        if let (Ok(k), Ok(v)) = (HeaderName::try_from(k), HeaderValue::from_str(v)) {
            r.headers_mut().append(k, v);
        }
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use hs_core::runtime::NoopWaker;

    fn example(name: &str, status: u16, body: &str) -> Example {
        Example {
            name: name.into(),
            status,
            body: body.into(),
            ..Default::default()
        }
    }

    fn request(name: &str, method: &str, url: &str, body: &str) -> Request {
        Request {
            name: name.into(),
            method: method.into(),
            url: url.into(),
            examples: vec![example("OK", 200, body)],
            ..Default::default()
        }
    }

    fn table(requests: Vec<Request>) -> Vec<Route> {
        routes(&Collection {
            items: requests.into_iter().map(Item::Request).collect(),
            ..Default::default()
        })
    }

    fn ask(method: &str, target: &str) -> Asked {
        Asked {
            method: method.into(),
            target: target.into(),
            ..Default::default()
        }
    }

    fn by(routes: &[Route], asked: &Asked) -> (u16, String) {
        let a = answer(routes, asked);
        (a.status, a.by)
    }

    #[test]
    fn the_most_exact_path_wins_whatever_the_order() {
        let t = table(vec![
            request("Any", "GET", "{{base}}/users/{{id}}", ""),
            request("File", "GET", "{{base}}/users/{{id}}.json", ""),
            request("Me", "GET", "{{base}}/users/me", ""),
            request("Colon", "GET", "https://a.test/shops/:shop/items", ""),
            request("Root", "GET", "{{base}}", ""),
        ]);
        let name = |target: &str| by(&t, &ask("GET", target));
        assert_eq!(name("/users/7"), (200, "Any · OK".into()));
        assert_eq!(name("/users/7.json"), (200, "File · OK".into()));
        assert_eq!(name("/users/me/"), (200, "Me · OK".into()));
        assert_eq!(name("/shops/3/items"), (200, "Colon · OK".into()));
        assert_eq!(name("/"), (200, "Root · OK".into()));
        assert_eq!(name("/users").0, 404);
        assert_eq!(name("/shops//items").0, 404);
    }

    #[test]
    fn a_method_it_has_not_is_405_and_head_is_the_get() {
        let t = table(vec![
            request("List", "GET", "/orders", "[]"),
            request("Add", "POST", "/orders", ""),
        ]);
        assert_eq!(by(&t, &ask("HEAD", "/orders")), (200, "List · OK".into()));
        let a = answer(&t, &ask("DELETE", "/orders"));
        assert_eq!(a.status, 405);
        assert!(a.headers.contains(&("allow".into(), "GET, POST".into())));
    }

    #[test]
    fn query_and_header_rules_choose_between_equal_paths() {
        let mut paid = request("Paid", "GET", "/orders?status=paid", "");
        paid.params = vec![Kv::new("page", "{{page}}")];
        let mut beta = request("Beta", "GET", "/orders", "");
        beta.headers = vec![Kv::new("X-Beta", "1")];
        let t = table(vec![paid, request("All", "GET", "/orders", ""), beta]);
        let name = |a: &Asked| by(&t, a).1;
        assert_eq!(name(&ask("GET", "/orders?status=paid&page=9")), "Paid · OK");
        // One rule of its two is missing: it is no better than the plain one.
        assert_eq!(name(&ask("GET", "/orders?status=paid")), "All · OK");
        assert_eq!(name(&ask("GET", "/orders")), "All · OK");
        let mut a = ask("GET", "/orders");
        a.headers = vec![("x-beta".into(), "1".into())];
        assert_eq!(name(&a), "Beta · OK");
        // Alone on its path, a route answers without its query.
        let one = table(vec![request("Paid", "GET", "/orders?status=paid", "")]);
        assert_eq!(by(&one, &ask("GET", "/orders")).0, 200);
    }

    #[test]
    fn the_caller_picks_an_example_by_name_or_status() {
        let mut r = request("Order", "GET", "/order", "ok");
        r.examples.insert(0, example("Sold Out", 409, "none left"));
        let mut empty = request("Empty", "GET", "/empty", "");
        empty.examples.clear();
        let t = table(vec![r, empty]);
        assert_eq!(answer(&t, &ask("GET", "/order")).body, "ok");
        let prefer = |v: &str| {
            let mut a = ask("GET", "/order");
            a.headers = vec![("Prefer".into(), v.into())];
            answer(&t, &a).status
        };
        assert_eq!(prefer("example=Sold Out"), 409);
        assert_eq!(prefer("return=minimal, code=409"), 409);
        assert_eq!(prefer("code=500"), 404);
        assert_eq!(by(&t, &ask("GET", "/empty")), (501, "Empty".into()));
    }

    #[test]
    fn templates_keep_json_valid_and_never_read_the_environment() {
        let body = r#"{"id": {{request.path.id}}, "note": "say {{request.query.q}}",
            "who": {{request.body.user.name}}, "sku": "{{request.body.items.0}}",
            "gone": {{request.query.none}}, "all": {{request.body}},
            "env": "{{$env:PATH}}", "kept": "{{base}}", "n": {{$randomInt(4,4)}}}"#;
        let t = table(vec![request("Echo", "POST", "/echo/{{id}}", body)]);
        let mut a = ask("POST", "/echo/7?q=%22hi%22+there");
        a.body = br#"{"user":{"name":"Ada \"A\""},"items":["A-1"]}"#.to_vec();
        let got = answer(&t, &a);
        let v: Value = serde_json::from_str(&got.body).expect(&got.body);
        assert_eq!(v["id"], 7);
        assert_eq!(v["note"], "say \"hi\" there");
        assert_eq!(v["who"], "Ada \"A\"");
        assert_eq!(v["sku"], "A-1");
        assert_eq!(v["gone"], Value::Null);
        assert_eq!(v["all"]["items"][0], "A-1");
        assert_eq!(v["env"], "{{$env:PATH}}");
        assert_eq!(v["kept"], "{{base}}");
        assert_eq!(v["n"], 4);
    }

    #[test]
    fn the_log_masks_a_secret_in_the_query_and_odd_escapes_are_kept() {
        assert_eq!(
            safe_target("/a?api_key=k-1&page=2&access%5Ftoken=t"),
            "/a?api_key=***&page=2&access%5Ftoken=***"
        );
        assert_eq!(decode("%é%4", false), "%é%4");
        assert_eq!(decode("a%20b+c", true), "a b c");
        assert!(safe_target(&"é".repeat(5000)).chars().count() <= TARGET_MAX + 1);
    }

    /// The server on a free port, and what stops it.
    async fn started(t: Vec<Route>) -> (SocketAddr, Arc<Shared>, CancellationToken, Job) {
        let shared = Arc::new(Shared::default());
        *shared.routes.write() = Arc::new(t);
        let cancel = CancellationToken::new();
        let any = SocketAddr::from(([127, 0, 0, 1], 0));
        let job = tokio::spawn(run(
            any,
            shared.clone(),
            cancel.clone(),
            Arc::new(NoopWaker),
        ));
        loop {
            match shared.status.lock().clone() {
                Status::Running(at) => return (at, shared.clone(), cancel, job),
                Status::Failed(e) => panic!("{e}"),
                _ => {}
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
    type Job = tokio::task::JoinHandle<Result<(), String>>;

    #[tokio::test]
    async fn over_a_socket_it_answers_logs_and_stop_frees_the_port() {
        let mut order = request("Order", "POST", "{{base}}/orders/{{id}}", "");
        order.examples = vec![Example {
            name: "Made".into(),
            status: 201,
            headers: vec![
                Kv::new("Content-Type", "application/json"),
                Kv::new("X-Trace", "{{request.header.x-trace}}"),
                Kv::new("Content-Length", "9999"),
            ],
            body: r#"{"id": {{request.path.id}}, "sku": "{{request.body.sku}}"}"#.into(),
        }];
        let mut gone = request("Gone", "DELETE", "/orders/{{id}}", "not sent");
        gone.examples[0].status = 204;
        let (at, shared, cancel, job) = started(table(vec![order, gone])).await;
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let url = |p: &str| format!("http://{at}{p}");

        let r = http
            .post(url("/orders/7?token=t-1"))
            .header("X-Trace", "abc")
            .body(r#"{"sku":"A-1"}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 201);
        assert_eq!(r.headers()["x-trace"], "abc");
        let body: Value = serde_json::from_slice(&r.bytes().await.unwrap()).unwrap();
        assert_eq!(body, json!({ "id": 7, "sku": "A-1" }));
        assert_eq!(
            http.get(url("/nothing")).send().await.unwrap().status(),
            404
        );
        let r = http.delete(url("/orders/7")).send().await.unwrap();
        assert_eq!(
            (r.status().as_u16(), r.text().await.unwrap()),
            (204, String::new())
        );
        let r = http.post(url("/orders/7")).body(vec![b'x'; BODY_MAX + 1]);
        // The rest of a refused body is not read, so the client may see
        // its connection closed before the answer.
        if let Ok(r) = r.send().await {
            assert_eq!(r.status(), 413);
        }

        let log: Vec<(String, String, u16, String)> = shared
            .log
            .lock()
            .iter()
            .map(|l| (l.method.clone(), l.target.clone(), l.status, l.by.clone()))
            .collect();
        assert_eq!(log[0].1, "/orders/7?token=***");
        assert_eq!((log[0].2, log[0].3.as_str()), (201, "Order · Made"));
        assert_eq!((log[1].2, log[1].3.as_str()), (404, ""));
        assert_eq!(log[3].2, 413);

        // A second one on the same port says so by its address.
        let other = Arc::new(Shared::default());
        let again = run(at, other.clone(), cancel.clone(), Arc::new(NoopWaker));
        let why = again.await.unwrap_err();
        assert!(why.starts_with(&at.to_string()), "{why}");
        assert_eq!(*other.status.lock(), Status::Failed(why));

        // An open connection does not hold it.
        let _idle = tokio::net::TcpStream::connect(at).await.unwrap();
        cancel.cancel();
        let ended = tokio::time::timeout(Duration::from_secs(5), job).await;
        ended.expect("Stop ends it").unwrap().unwrap();
        assert_eq!(*shared.status.lock(), Status::Stopped);
        TcpListener::bind(at).await.expect("the port is free");
    }

    #[tokio::test]
    async fn a_changed_source_is_served_at_once() {
        let (at, shared, _cancel, _job) =
            started(table(vec![request("A", "GET", "/a", "one")])).await;
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let get = async || {
            let r = http.get(format!("http://{at}/a")).send().await.unwrap();
            r.text().await.unwrap()
        };
        assert_eq!(get().await, "one");
        *shared.routes.write() = Arc::new(table(vec![request("A", "GET", "/a", "two")]));
        assert_eq!(get().await, "two");
    }
}
