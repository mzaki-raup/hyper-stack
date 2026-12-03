//! The HTTP server source (docs/tools/logs.md §22): a web server that
//! publishes a folder of log files is browsed as a browser browses it,
//! and a file on it is read by byte ranges - the tail first, then the
//! bytes added since, then older ranges on demand.
//!
//! Everything here only sends `GET` and `HEAD`, always with
//! `Accept-Encoding: identity`, so an offset is a byte of the file itself
//! whatever the server would compress. Nothing here knows about the tab;
//! [`crate::engine`] runs these on the runtime and feeds what they return.

use std::collections::{HashSet, VecDeque};
use std::sync::LazyLock;
use std::time::Duration;

use futures_util::StreamExt;
use hs_core::service_http::{status_error, transport_error};
use regex::Regex;
use reqwest::header::{
    ACCEPT, ACCEPT_ENCODING, ACCEPT_RANGES, CONTENT_RANGE, CONTENT_TYPE, ETAG, IF_MODIFIED_SINCE,
    IF_NONE_MATCH, LAST_MODIFIED, RANGE,
};
use reqwest::{Client, RequestBuilder, Response, StatusCode, Url};

use crate::engine::{LineSplitter, line_text};

/// The first suffix range asked for; doubled until enough lines are held.
pub const FIRST_RANGE: u64 = 256 * 1024;
/// The most one read brings, and the largest file read without ranges.
pub const READ_CAP: u64 = 32 * 1024 * 1024;
/// How much of a listing page is read.
pub const PAGE_CAP: usize = 2 * 1024 * 1024;
/// How many entries one folder shows.
pub const ENTRY_CAP: usize = 5000;

/// Why the form's URL cannot be saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UrlError {
    /// Not an `http` or `https` address.
    Invalid,
    /// It carries a user name or a password: a saved source is plain
    /// text, and this source does not sign in.
    SignIn,
}

/// The form's URL as it is saved: the folder the browse column starts
/// at, and the file to read (empty for none). `…/app/app.log` is the
/// folder `…/app/` and the file `app.log`; a folder typed without its
/// slash is told apart when it is first read, by its content type.
pub fn split_url(typed: &str) -> Result<(String, String), UrlError> {
    let typed = typed.trim();
    let mut url = Url::parse(typed)
        .ok()
        .filter(|u| matches!(u.scheme(), "http" | "https"))
        .or_else(|| {
            // `10.0.0.5:9000/app/` and `localhost:9000` are addresses a
            // browser would take.
            (!typed.is_empty() && !typed.contains("://"))
                .then(|| Url::parse(&format!("http://{typed}")).ok())
                .flatten()
        })
        .ok_or(UrlError::Invalid)?;
    if url.host_str().is_none_or(str::is_empty) {
        return Err(UrlError::Invalid);
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(UrlError::SignIn);
    }
    url.set_query(None);
    url.set_fragment(None);
    let path = url.path().to_string();
    let cut = path.rfind('/').map_or(0, |i| i + 1);
    let file = path[cut..].to_string();
    url.set_path(&path[..cut]);
    Ok((url.to_string(), file))
}

/// The address of `file` under `folder`. `file` is the path below the
/// folder as the server spelled it, or a whole address when the server
/// redirected the folder somewhere else.
pub fn file_url(folder: &str, file: &str) -> Result<Url, String> {
    let base = Url::parse(folder).map_err(|e| format!("{folder}: {e}"))?;
    if file.is_empty() {
        return Ok(base);
    }
    if file.contains("://") {
        return Url::parse(file)
            .map(without_sign_in)
            .map_err(|e| format!("{file}: {e}"));
    }
    // `./` keeps a name with a colon in it from being read as a scheme.
    base.join(&format!("./{file}"))
        .map_err(|e| format!("{file}: {e}"))
}

/// An address without a user name or password. The form refuses a
/// sign-in typed into the URL; a listing's link or a redirect can carry
/// one too, and it must not reach the saved source, the header or a
/// request either (§22, *Guards*).
fn without_sign_in(mut url: Url) -> Url {
    // Both fail only for an address that cannot have a sign-in at all.
    let _ = url.set_username("");
    let _ = url.set_password(None);
    url
}

/// `host:port` (the port only when the address names one): what the tab
/// and the name hint call a server.
pub fn host_port(url: &str) -> String {
    match Url::parse(url) {
        Ok(u) => match (u.host_str(), u.port()) {
            (Some(h), Some(p)) => format!("{h}:{p}"),
            (Some(h), None) => h.to_string(),
            _ => url.to_string(),
        },
        Err(_) => url.to_string(),
    }
}

/// A path as a person reads it: `%20` is a space.
pub fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        if b[i] == b'%'
            && i + 2 < b.len()
            && let (Some(hi), Some(lo)) = (hex(b[i + 1]), hex(b[i + 2]))
        {
            out.push((hi * 16 + lo) as u8);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// One link of a folder's page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Its path below the page's folder, decoded, without a trailing `/`.
    pub name: String,
    /// Its whole address, without a query or a fragment.
    pub url: String,
    pub folder: bool,
    /// As the listing wrote it (`1.2M`), or bytes made readable.
    pub size: Option<String>,
    /// As the listing wrote it.
    pub modified: Option<String>,
}

static ANCHOR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?is)<a\s[^>]*?href\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))[^>]*>.*?</a>"#)
        .expect("a valid pattern")
});
static TAG: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)<[^>]*>").expect("a valid pattern"));
/// The date and size Apache's table and `<pre>` listings and nginx's
/// write after a link.
static META: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(\d{4}-\d{2}-\d{2} \d{2}:\d{2}(?::\d{2})?|\d{1,2}-[A-Za-z]{3}-\d{4} \d{2}:\d{2}(?::\d{2})?)\s+(-|\d+(?:\.\d+)?[KMGT]?)(?:\s|$)",
    )
    .expect("a valid pattern")
});

/// The files and folders a page links, whatever server wrote it: every
/// `<a href>` resolved against the page's address and kept when it is on
/// the same origin and below the page's own folder. Sort links, the
/// parent link, the page itself and other sites are not entries. Folders
/// first, then files, each by name.
pub fn parse_listing(page: &Url, html: &str) -> Vec<Entry> {
    let own = page.path();
    let folder = &own[..own.rfind('/').map_or(0, |i| i + 1)];
    let mut seen: HashSet<String> = HashSet::new();
    let mut out: Vec<Entry> = Vec::new();
    let anchors: Vec<regex::Captures<'_>> = ANCHOR.captures_iter(html).collect();
    for (i, c) in anchors.iter().enumerate() {
        let Some(href) = c.get(1).or_else(|| c.get(2)).or_else(|| c.get(3)) else {
            continue;
        };
        let href = href.as_str().trim().replace("&amp;", "&");
        if href.is_empty() || href.starts_with('#') {
            continue;
        }
        let Ok(to) = page.join(&href) else {
            continue;
        };
        let mut to = without_sign_in(to);
        let same_origin = to.scheme() == page.scheme()
            && to.host_str() == page.host_str()
            && to.port_or_known_default() == page.port_or_known_default();
        if !same_origin {
            continue;
        }
        to.set_query(None);
        to.set_fragment(None);
        let path = to.path();
        if path == own || path.len() <= folder.len() || !path.starts_with(folder) {
            continue;
        }
        if !seen.insert(to.to_string()) {
            continue;
        }
        let rel = &path[folder.len()..];
        let is_folder = rel.ends_with('/');
        // What the listing wrote between this link and the next.
        let whole = c.get(0).map_or(0, |m| m.end());
        let until = anchors
            .get(i + 1)
            .and_then(|n| n.get(0))
            .map_or(html.len(), |m| m.start());
        let after: String = html[whole..until].chars().take(400).collect();
        let after = TAG.replace_all(&after, " ").replace("&nbsp;", " ");
        let (modified, size) = match META.captures(&after) {
            Some(m) => {
                let size = m.get(2).map(|s| s.as_str()).filter(|s| *s != "-");
                (
                    m.get(1).map(|d| d.as_str().to_string()),
                    size.map(readable_size),
                )
            }
            None => (None, None),
        };
        out.push(Entry {
            name: percent_decode(rel.trim_end_matches('/')),
            url: to.to_string(),
            folder: is_folder,
            size: if is_folder { None } else { size },
            modified,
        });
        if out.len() >= ENTRY_CAP {
            break;
        }
    }
    out.sort_by(|a, b| {
        b.folder
            .cmp(&a.folder)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    out
}

/// nginx writes a file's size in bytes; Apache already wrote `1.2M`.
fn readable_size(s: &str) -> String {
    match s.parse::<u64>() {
        Ok(n) => crate::ui::human_bytes(n),
        Err(_) => s.to_string(),
    }
}

/// One client for a source: a connect timeout, and a read timeout so a
/// server that stops answering mid-body is noticed. No whole-request
/// timeout, because a first read may be 32 MiB on a slow line.
pub fn client() -> Result<Client, String> {
    Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(30))
        .user_agent(concat!("HyperStack/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| e.to_string())
}

fn get(c: &Client, url: &Url) -> RequestBuilder {
    c.get(url.clone()).header(ACCEPT_ENCODING, "identity")
}

async fn send(rb: RequestBuilder) -> Result<Response, String> {
    rb.send().await.map_err(|e| transport_error(&e))
}

async fn refusal(resp: Response) -> String {
    let status = resp.status();
    let at = without_sign_in(resp.url().clone());
    // Only the start of the body is ever quoted; an error page is not
    // downloaded whole for it, least of all on every poll.
    let body = body_up_to(resp, 4096).await.unwrap_or_default();
    let body = String::from_utf8_lossy(&body);
    // The address last: a sentence that starts with it gets its scheme
    // capitalised where sentences are shown.
    format!("{}: {at}", status_error(status, &body))
}

fn header(resp: &Response, name: reqwest::header::HeaderName) -> String {
    resp.headers()
        .get(name)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string()
}

/// A body, up to `cap` bytes; the rest is left unread.
async fn body_up_to(resp: Response, cap: usize) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| transport_error(&e))?;
        let room = cap - out.len();
        if chunk.len() >= room {
            out.extend_from_slice(&chunk[..room]);
            break;
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

/// `bytes 100-199/1000` → (100, 199, Some(1000)).
fn content_range(value: &str) -> Option<(u64, u64, Option<u64>)> {
    let rest = value.trim().strip_prefix("bytes")?.trim();
    let (span, total) = rest.split_once('/')?;
    let (a, b) = span.trim().split_once('-')?;
    Some((
        a.trim().parse().ok()?,
        b.trim().parse().ok()?,
        total.trim().parse().ok(),
    ))
}

/// What a `HEAD` says about an address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Probe {
    /// The address after redirects.
    pub url: Url,
    pub content_type: String,
    pub len: Option<u64>,
    /// `Accept-Ranges: bytes`.
    pub ranges: bool,
    pub etag: String,
    pub modified: String,
}

/// Ask for an address's headers. A server that will not answer `HEAD` is
/// asked for the first byte instead.
pub async fn probe(c: &Client, url: &Url) -> Result<Probe, String> {
    let mut resp = send(c.head(url.clone()).header(ACCEPT_ENCODING, "identity")).await?;
    let mut len = None;
    if matches!(
        resp.status(),
        StatusCode::METHOD_NOT_ALLOWED | StatusCode::NOT_IMPLEMENTED
    ) {
        resp = send(get(c, url).header(RANGE, "bytes=0-0")).await?;
        len = content_range(&header(&resp, CONTENT_RANGE)).and_then(|(_, _, total)| total);
    } else if resp.status().is_success() {
        len = header(&resp, reqwest::header::CONTENT_LENGTH).parse().ok();
    }
    if !resp.status().is_success() {
        return Err(refusal(resp).await);
    }
    Ok(Probe {
        url: without_sign_in(resp.url().clone()),
        content_type: header(&resp, CONTENT_TYPE).to_ascii_lowercase(),
        len,
        ranges: header(&resp, ACCEPT_RANGES)
            .to_ascii_lowercase()
            .contains("bytes"),
        etag: header(&resp, ETAG),
        modified: header(&resp, LAST_MODIFIED),
    })
}

/// What an address turned out to be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    /// A page: a folder linked without its slash is opened as one.
    Folder,
    Text,
    /// Not text, with the sentence that says so.
    Refused(String),
}

/// Text only (§22): `text/html` is a folder's page, any other `text/*`
/// is read, a file with no type - or with `application/octet-stream`,
/// which is how a server says it does not know (nginx sends it for a
/// `.log` out of the box) - is read unless its first bytes hold a NUL,
/// and anything else (a `.jar`, a `.gz`) is refused.
pub async fn kind_of(c: &Client, p: &Probe) -> Result<Kind, String> {
    let ty = p.content_type.split(';').next().unwrap_or_default().trim();
    if ty == "text/html" || ty == "application/xhtml+xml" {
        return Ok(Kind::Folder);
    }
    if ty.starts_with("text/") {
        return Ok(Kind::Text);
    }
    if !ty.is_empty() && ty != "application/octet-stream" {
        return Ok(Kind::Refused(format!(
            "only text files are read: {} is {ty}.",
            p.url
        )));
    }
    let resp = send(get(c, &p.url).header(RANGE, "bytes=0-511")).await?;
    if !resp.status().is_success() {
        return Err(refusal(resp).await);
    }
    let head = body_up_to(resp, 512).await?;
    Ok(if head.contains(&0) {
        Kind::Refused(format!(
            "only text files are read: {} holds a NUL in its first bytes.",
            p.url
        ))
    } else {
        Kind::Text
    })
}

/// A folder's entries, and the page's address after redirects.
pub async fn list(c: &Client, url: &Url) -> Result<(Url, Vec<Entry>), String> {
    let resp = send(get(c, url).header(ACCEPT, "text/html,*/*;q=0.5")).await?;
    if !resp.status().is_success() {
        return Err(refusal(resp).await);
    }
    let at = without_sign_in(resp.url().clone());
    let ty = header(&resp, CONTENT_TYPE).to_ascii_lowercase();
    if !ty.is_empty() && !ty.starts_with("text/html") && !ty.starts_with("application/xhtml") {
        return Err(format!("not a page that lists files: {at} is a file."));
    }
    let body = body_up_to(resp, PAGE_CAP).await?;
    let html = String::from_utf8_lossy(&body);
    Ok((at.clone(), parse_listing(&at, &html)))
}

/// What Test Connection found at the form's URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TestAnswer {
    /// A page that can be browsed.
    Page,
    File {
        size: Option<u64>,
        modified: String,
        ranges: bool,
    },
    Refused(String),
}

pub async fn test(url: &Url) -> Result<TestAnswer, String> {
    let c = client()?;
    let p = probe(&c, url).await?;
    Ok(match kind_of(&c, &p).await? {
        Kind::Folder => TestAnswer::Page,
        Kind::Refused(why) => TestAnswer::Refused(why),
        Kind::Text => TestAnswer::File {
            size: p.len,
            modified: p.modified,
            ranges: p.ranges,
        },
    })
}

/// The first read of a file: its last lines.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tail {
    pub lines: Vec<String>,
    /// The offset of the first byte held: where Load Older reads back from.
    pub start: u64,
    /// The file's length when it was read: where Follow starts.
    pub end: u64,
    /// The bytes after the last line break, kept until theirs arrives.
    pub pending: Vec<u8>,
    /// The server answered the range with `206`.
    pub ranges: bool,
    /// The 32 MiB cap stopped the read before the lines asked for came.
    pub capped: bool,
    pub etag: String,
    pub modified: String,
}

/// Where each whole line of `data` starts, and where the text after the
/// last line break starts.
fn line_starts(data: &[u8]) -> (Vec<usize>, usize) {
    let mut starts = Vec::new();
    let mut at = 0;
    for (i, b) in data.iter().enumerate() {
        if *b == b'\n' {
            starts.push(at);
            at = i + 1;
        }
    }
    (starts, at)
}

fn lines_from(data: &[u8], starts: &[usize], rest: usize) -> Vec<String> {
    starts
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let end = starts.get(i + 1).copied().unwrap_or(rest);
            line_text(&data[*s..end - 1])
        })
        .collect()
}

/// The tail by a suffix range (`Range: bytes=-N`), from 256 KiB and
/// doubling to the cap until `history` lines are held or the range
/// reaches the file's start. The first line of a range that does not
/// start at byte 0 is dropped as partial.
pub async fn read_tail(c: &Client, url: &Url, history: usize) -> Result<Tail, String> {
    let history = history.max(1);
    let mut n = FIRST_RANGE;
    loop {
        let resp = send(get(c, url).header(RANGE, format!("bytes=-{n}"))).await?;
        let (etag, modified) = (header(&resp, ETAG), header(&resp, LAST_MODIFIED));
        match resp.status() {
            StatusCode::PARTIAL_CONTENT => {
                let (a, _, total) = content_range(&header(&resp, CONTENT_RANGE))
                    .ok_or("The server answered a range request without saying which bytes.")?;
                let body = body_up_to(resp, READ_CAP as usize).await?;
                let last = n >= READ_CAP;
                let skip = if a == 0 {
                    0
                } else {
                    match body.iter().position(|b| *b == b'\n') {
                        Some(i) => i + 1,
                        // Not one line break in the whole range.
                        None if !last => {
                            n = (n * 2).min(READ_CAP);
                            continue;
                        }
                        None => body.len(),
                    }
                };
                let data = &body[skip..];
                let (starts, rest) = line_starts(data);
                if starts.len() < history && a > 0 && !last {
                    n = (n * 2).min(READ_CAP);
                    continue;
                }
                let keep = starts.len().saturating_sub(history);
                let first = starts.get(keep).copied().unwrap_or(rest);
                return Ok(Tail {
                    lines: lines_from(data, &starts[keep..], rest),
                    start: a + (skip + first) as u64,
                    end: total.unwrap_or(a + body.len() as u64),
                    pending: data[rest..].to_vec(),
                    ranges: true,
                    capped: a > 0 && starts.len() < history,
                    etag,
                    modified,
                });
            }
            // An empty file has no last byte to give.
            StatusCode::RANGE_NOT_SATISFIABLE => {
                return Ok(Tail {
                    ranges: true,
                    etag,
                    modified,
                    ..Default::default()
                });
            }
            s if s.is_success() => {
                let (lines, start, end, pending) = tail_of_stream(resp, history, u64::MAX).await?;
                return Ok(Tail {
                    lines,
                    start,
                    end,
                    pending,
                    ranges: false,
                    capped: false,
                    etag,
                    modified,
                });
            }
            _ => return Err(refusal(resp).await),
        }
    }
}

/// The last `history` lines of a whole body - or of its first `limit`
/// bytes - read as it streams: only those lines are held, never the
/// file, and never more than the 32 MiB cap of them (older lines go
/// first; a single line longer than the cap is cut there). Returns the
/// lines, the offset of the first one, how many bytes were read and the
/// text after the last line break.
async fn tail_of_stream(
    resp: Response,
    history: usize,
    limit: u64,
) -> Result<(Vec<String>, u64, u64, Vec<u8>), String> {
    // Each line with the bytes cut from it, so offsets stay the file's.
    let mut ring: VecDeque<(Vec<u8>, u64)> = VecDeque::with_capacity(history.min(4096));
    let mut held: u64 = 0;
    let mut cur: Vec<u8> = Vec::new();
    let mut cut: u64 = 0;
    let mut total: u64 = 0;
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| transport_error(&e))?;
        let room = (limit - total).min(chunk.len() as u64) as usize;
        total += room as u64;
        let mut piece = &chunk[..room];
        while let Some(i) = piece.iter().position(|b| *b == b'\n') {
            push_capped(&mut cur, &mut cut, &piece[..i]);
            held += cur.len() as u64 + cut + 1;
            ring.push_back((std::mem::take(&mut cur), std::mem::take(&mut cut)));
            while (ring.len() > history || held > READ_CAP) && ring.len() > 1 {
                if let Some((gone, cut)) = ring.pop_front() {
                    held -= gone.len() as u64 + cut + 1;
                }
            }
            piece = &piece[i + 1..];
        }
        push_capped(&mut cur, &mut cut, piece);
        if total >= limit {
            break;
        }
    }
    let start = total - held - cur.len() as u64 - cut;
    let lines = ring.iter().map(|(l, _)| line_text(l)).collect();
    Ok((lines, start, total, cur))
}

/// Add to a line being read, up to the cap; what does not fit is counted
/// in `cut` and dropped.
fn push_capped(line: &mut Vec<u8>, cut: &mut u64, more: &[u8]) {
    let room = (READ_CAP as usize)
        .saturating_sub(line.len())
        .min(more.len());
    line.extend_from_slice(&more[..room]);
    *cut += (more.len() - room) as u64;
}

/// What one Follow read found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Poll {
    /// The bytes added since the offset.
    Bytes(Vec<u8>),
    Nothing,
    /// The file is shorter than the offset: it started again.
    Rotated,
    /// The server answered the range with the whole file.
    NoRanges,
}

/// `Range: bytes=<offset>-`: `206` is what was added, `416` nothing new
/// or a shorter file - the headers tell which.
pub async fn poll(c: &Client, url: &Url, offset: u64) -> Result<Poll, String> {
    let resp = send(get(c, url).header(RANGE, format!("bytes={offset}-"))).await?;
    match resp.status() {
        StatusCode::PARTIAL_CONTENT => {
            let from = content_range(&header(&resp, CONTENT_RANGE)).map(|(a, ..)| a);
            if from.is_some_and(|a| a != offset) {
                return Ok(Poll::Nothing);
            }
            let body = body_up_to(resp, READ_CAP as usize).await?;
            Ok(if body.is_empty() {
                Poll::Nothing
            } else {
                Poll::Bytes(body)
            })
        }
        StatusCode::RANGE_NOT_SATISFIABLE => {
            let p = probe(c, url).await?;
            Ok(match p.len {
                Some(len) if len < offset => Poll::Rotated,
                _ => Poll::Nothing,
            })
        }
        s if s.is_success() => Ok(Poll::NoRanges),
        _ => Err(refusal(resp).await),
    }
}

/// What one Follow read of a server without byte ranges found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WholePoll {
    /// `304`.
    NotModified,
    /// The whole file was downloaded: the bytes past the offset, or all
    /// of them when the file is shorter than the offset (`rotated`).
    Read {
        data: Vec<u8>,
        total: u64,
        rotated: bool,
        etag: String,
        modified: String,
    },
}

/// A conditional `GET` of the whole file, skipping to `offset` while the
/// body streams.
pub async fn poll_whole(
    c: &Client,
    url: &Url,
    offset: u64,
    etag: &str,
    modified: &str,
) -> Result<WholePoll, String> {
    let ask = |conditional: bool| {
        let mut rb = get(c, url);
        if conditional && !etag.is_empty() {
            rb = rb.header(IF_NONE_MATCH, etag);
        }
        if conditional && !modified.is_empty() {
            rb = rb.header(IF_MODIFIED_SINCE, modified);
        }
        rb
    };
    let resp = send(ask(true)).await?;
    if resp.status() == StatusCode::NOT_MODIFIED {
        return Ok(WholePoll::NotModified);
    }
    if !resp.status().is_success() {
        return Err(refusal(resp).await);
    }
    let (new_etag, new_modified) = (header(&resp, ETAG), header(&resp, LAST_MODIFIED));
    let known = resp.content_length();
    // A shorter file is read from its start; one of unknown length is
    // skipped through first and read again if it turns out shorter.
    let skip = if known.is_some_and(|len| len < offset) {
        0
    } else {
        offset
    };
    let (data, total) = skip_then_read(resp, skip).await?;
    if skip > 0 && total < offset {
        let (data, total) = skip_then_read(send(ask(false)).await?, 0).await?;
        return Ok(WholePoll::Read {
            data,
            total,
            rotated: true,
            etag: new_etag,
            modified: new_modified,
        });
    }
    Ok(WholePoll::Read {
        data,
        total,
        rotated: skip == 0 && offset > 0,
        etag: new_etag,
        modified: new_modified,
    })
}

async fn skip_then_read(resp: Response, skip: u64) -> Result<(Vec<u8>, u64), String> {
    let mut out = Vec::new();
    let mut total: u64 = 0;
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| transport_error(&e))?;
        let before = total;
        total += chunk.len() as u64;
        if total <= skip || out.len() as u64 >= READ_CAP {
            continue;
        }
        let from = skip.saturating_sub(before) as usize;
        out.extend_from_slice(&chunk[from..]);
    }
    Ok((out, total))
}

/// The lines before the oldest byte held.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Older {
    pub lines: Vec<String>,
    /// The new oldest byte held.
    pub start: u64,
}

/// The range that ends at `oldest`, widened as the first read is until
/// `history` more lines are held or it reaches the file's start.
pub async fn read_older(
    c: &Client,
    url: &Url,
    oldest: u64,
    history: usize,
) -> Result<Older, String> {
    if oldest == 0 {
        return Ok(Older::default());
    }
    let history = history.max(1);
    let mut n = FIRST_RANGE;
    loop {
        let from = oldest.saturating_sub(n);
        let resp = send(get(c, url).header(RANGE, format!("bytes={from}-{}", oldest - 1))).await?;
        if resp.status() != StatusCode::PARTIAL_CONTENT {
            if resp.status().is_success() {
                return Err("The server no longer serves byte ranges for this file.".into());
            }
            return Err(refusal(resp).await);
        }
        // A proxy that answers with another span would put lines in
        // front that are not the ones before the oldest held.
        let got = content_range(&header(&resp, CONTENT_RANGE)).map(|(a, b, _)| (a, b));
        if got.is_some_and(|span| span != (from, oldest - 1)) {
            return Err("the server answered with other bytes than were asked for.".into());
        }
        let body = body_up_to(resp, READ_CAP as usize).await?;
        let last = n >= READ_CAP || from == 0;
        let skip = if from == 0 {
            0
        } else {
            match body.iter().position(|b| *b == b'\n') {
                Some(i) => i + 1,
                None if !last => {
                    n = (n * 2).min(READ_CAP);
                    continue;
                }
                None => return Err("A line before this one is longer than 32 MiB.".into()),
            }
        };
        let data = &body[skip..];
        // The range ends where a line starts, so its last line is whole
        // even when the range's own last byte is not a line break.
        let (mut starts, rest) = line_starts(data);
        let mut end = rest;
        if rest < data.len() {
            starts.push(rest);
            end = data.len() + 1;
        }
        if starts.len() < history && !last {
            n = (n * 2).min(READ_CAP);
            continue;
        }
        let keep = starts.len().saturating_sub(history);
        let first = starts.get(keep).copied().unwrap_or(data.len());
        let lines = starts[keep..]
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let stop = starts[keep..].get(i + 1).copied().unwrap_or(end);
                line_text(&data[*s..stop - 1])
            })
            .collect();
        return Ok(Older {
            lines,
            start: from + (skip + first) as u64,
        });
    }
}

/// [`read_older`] for a server without byte ranges: the whole file is
/// downloaded again and the `history` lines that end at `oldest` are
/// kept as it streams.
pub async fn read_older_whole(
    c: &Client,
    url: &Url,
    oldest: u64,
    history: usize,
) -> Result<Older, String> {
    if oldest == 0 {
        return Ok(Older::default());
    }
    let resp = send(get(c, url)).await?;
    if !resp.status().is_success() {
        return Err(refusal(resp).await);
    }
    let (mut lines, start, read, rest) = tail_of_stream(resp, history.max(1), oldest).await?;
    if read < oldest {
        return Err("The file is shorter than it was: it started again.".into());
    }
    // `oldest` is where a line starts, so nothing is left over - unless
    // the file changed under us, and then the text is still a line.
    if !rest.is_empty() {
        lines.push(line_text(&rest));
    }
    Ok(Older { lines, start })
}

/// Bytes into lines for a followed file. A line is held back until its
/// line break arrives, as on any stream - except a last line that is a
/// whole JSON object, which is its record's trailer and is given at once:
/// an application that writes each record as a line, a line break and an
/// object with no line break after it would otherwise show every record's
/// fields one record late (§22, *The records*).
#[derive(Default)]
pub struct Tailer {
    splitter: LineSplitter,
    /// The last thing given was such an object: the line break that may
    /// still follow it ends a line already given.
    after_object: bool,
}

impl Tailer {
    pub fn push(&mut self, mut bytes: &[u8]) -> Vec<String> {
        if self.after_object && !bytes.is_empty() {
            bytes = bytes
                .strip_prefix(b"\r\n")
                .or_else(|| bytes.strip_prefix(b"\n"))
                .unwrap_or(bytes);
            self.after_object = false;
        }
        let mut lines = self.splitter.push(bytes);
        let whole = std::str::from_utf8(self.splitter.pending())
            .is_ok_and(|t| !t.is_empty() && crate::parse::leading_object(t) == Some(t.len()));
        if whole && let Some(object) = self.splitter.flush() {
            lines.push(object);
            self.after_object = true;
        }
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_typed_url_is_saved_as_its_folder_and_its_file() {
        assert_eq!(
            split_url("http://10.0.0.5:9000/app/app.log"),
            Ok(("http://10.0.0.5:9000/app/".into(), "app.log".into()))
        );
        assert_eq!(
            split_url("https://logs.example.com/"),
            Ok(("https://logs.example.com/".into(), String::new()))
        );
        // No path at all is the server itself.
        assert_eq!(
            split_url("http://10.0.0.5:9000"),
            Ok(("http://10.0.0.5:9000/".into(), String::new()))
        );
        // An address as a browser's bar takes it.
        assert_eq!(
            split_url("localhost:8080/logs/"),
            Ok(("http://localhost:8080/logs/".into(), String::new()))
        );
        // A query and a fragment are not part of what is saved.
        assert_eq!(
            split_url("http://h/app/?C=M;O=D#top"),
            Ok(("http://h/app/".into(), String::new()))
        );
        assert_eq!(split_url("ftp://h/app/"), Err(UrlError::Invalid));
        assert_eq!(split_url(""), Err(UrlError::Invalid));
    }

    #[test]
    fn a_url_that_carries_a_sign_in_is_refused() {
        assert_eq!(
            split_url("http://ada:secret@10.0.0.5:9000/app/"),
            Err(UrlError::SignIn)
        );
        assert_eq!(split_url("http://ada@10.0.0.5/app/"), Err(UrlError::SignIn));
    }

    #[test]
    fn a_file_is_addressed_below_its_folder() {
        assert_eq!(
            file_url("http://h:9000/app/", "logs/app%20one.log")
                .unwrap()
                .as_str(),
            "http://h:9000/app/logs/app%20one.log"
        );
        // A colon in a name is not a scheme.
        assert_eq!(
            file_url("http://h/app/", "app:1.log").unwrap().as_str(),
            "http://h/app/app:1.log"
        );
        assert_eq!(
            file_url("http://h/app/", "").unwrap().as_str(),
            "http://h/app/"
        );
        assert_eq!(host_port("http://10.0.0.5:9000/app/"), "10.0.0.5:9000");
        assert_eq!(
            host_port("https://logs.example.com/app/"),
            "logs.example.com"
        );
        assert_eq!(percent_decode("app%20one.log"), "app one.log");
        assert_eq!(percent_decode("100%"), "100%");
    }

    const APACHE_TABLE: &str = include_str!("../tests/fixtures/apache-autoindex.html");
    const APACHE_PRE: &str = include_str!("../tests/fixtures/apache-pre.html");
    const NGINX: &str = include_str!("../tests/fixtures/nginx-autoindex.html");
    const HAND_WRITTEN: &str = include_str!("../tests/fixtures/hand-written.html");

    fn names(entries: &[Entry]) -> Vec<(&str, bool)> {
        entries
            .iter()
            .map(|e| (e.name.as_str(), e.folder))
            .collect()
    }

    #[test]
    fn an_apache_table_listing_is_read_into_folders_and_files() {
        let page = Url::parse("http://10.0.0.5:9000/app/").unwrap();
        let got = parse_listing(&page, APACHE_TABLE);
        // Folders first, then files, each by name; the four sort links
        // and Parent Directory are not entries.
        assert_eq!(
            names(&got),
            vec![
                ("config", true),
                ("logs", true),
                ("app.jar", false),
                ("app.log", false),
                ("gc.log", false),
            ]
        );
        let log = got.iter().find(|e| e.name == "app.log").unwrap();
        assert_eq!(log.url, "http://10.0.0.5:9000/app/app.log");
        assert_eq!(log.size.as_deref(), Some("1.2M"));
        assert_eq!(log.modified.as_deref(), Some("2026-12-02 16:11"));
        // A folder has a date and no size.
        let logs = got.iter().find(|e| e.name == "logs").unwrap();
        assert_eq!(logs.size, None);
        assert_eq!(logs.modified.as_deref(), Some("2026-12-01 00:00"));
    }

    #[test]
    fn an_apache_pre_listing_and_an_nginx_listing_are_read_the_same_way() {
        let page = Url::parse("http://h/app/logs/").unwrap();
        let apache = parse_listing(&page, APACHE_PRE);
        assert_eq!(
            names(&apache),
            vec![("app.2026-12-01.log", false), ("app.2026-12-02.log", false)]
        );
        assert_eq!(apache[0].size.as_deref(), Some("48M"));
        assert_eq!(apache[0].modified.as_deref(), Some("2026-12-01 23:59"));

        let nginx = parse_listing(&page, NGINX);
        assert_eq!(
            names(&nginx),
            vec![
                ("archive", true),
                ("access log.txt", false),
                ("app.log", false)
            ]
        );
        let app = nginx.iter().find(|e| e.name == "app.log").unwrap();
        // nginx writes bytes; they are made readable.
        assert_eq!(app.size.as_deref(), Some("1.2 MB"));
        assert_eq!(app.modified.as_deref(), Some("02-Dec-2026 16:11"));
        // A name with a space keeps its escape in the address.
        let spaced = nginx.iter().find(|e| e.name == "access log.txt").unwrap();
        assert_eq!(spaced.url, "http://h/app/logs/access%20log.txt");
    }

    #[test]
    fn a_hand_written_page_gives_its_links_below_its_own_folder() {
        // The page is an index.html: its folder is the folder it is in.
        let page = Url::parse("http://10.0.0.5:9000/index.html").unwrap();
        let got = parse_listing(&page, HAND_WRITTEN);
        // Another site, a parent link, the page itself, a fragment and a
        // mail link are dropped; a link listed twice is one entry; a
        // folder linked without its slash is a file until it is read.
        assert_eq!(
            names(&got),
            vec![("app", true), ("app/logs/app.log", false), ("docs", false)]
        );
        assert!(got.iter().all(|e| e.size.is_none() && e.modified.is_none()));
    }

    /// A listing's link may carry a sign-in for the same server. Picked,
    /// its address would be the saved source's `file`, in plain text.
    #[test]
    fn a_sign_in_in_a_listed_link_is_left_out_of_its_address() {
        let page = Url::parse("http://10.0.0.5:9000/app/").unwrap();
        let html = r#"<a href="http://ada:secret@10.0.0.5:9000/app/app.log">app.log</a>
            <a href="http://ada@10.0.0.5:9000/app/logs/">logs/</a>"#;
        let got = parse_listing(&page, html);
        assert_eq!(names(&got), vec![("logs", true), ("app.log", false)]);
        for e in &got {
            assert!(
                !e.url.contains("ada") && !e.url.contains("secret"),
                "{}",
                e.url
            );
        }
        // An address kept whole from an older save loses it when read.
        let kept = file_url("http://10.0.0.5:9000/", "http://ada:secret@10.0.0.9/x.log").unwrap();
        assert_eq!(kept.as_str(), "http://10.0.0.9/x.log");
    }

    /// A line is held up to the cap and no further; what is cut is
    /// counted, so offsets stay the file's own.
    #[test]
    fn a_line_longer_than_the_cap_is_cut_and_counted() {
        let mut line = vec![b'a'; READ_CAP as usize - 2];
        let mut cut = 0;
        push_capped(&mut line, &mut cut, b"bcdef");
        assert_eq!(line.len(), READ_CAP as usize);
        assert_eq!(cut, 3);
        push_capped(&mut line, &mut cut, b"gh");
        assert_eq!((line.len(), cut), (READ_CAP as usize, 5));
    }

    #[test]
    fn a_range_header_is_read() {
        assert_eq!(
            content_range("bytes 100-199/1000"),
            Some((100, 199, Some(1000)))
        );
        assert_eq!(content_range("bytes 0-0/*"), Some((0, 0, None)));
        assert_eq!(content_range("items 0-1/2"), None);
    }

    #[test]
    fn a_last_line_that_is_a_whole_object_is_given_at_once() {
        let mut t = Tailer::default();
        // A line is held until its line break arrives.
        assert!(t.push(b"2026-12-02T16:11:16 WARN one").is_empty());
        // Its trailer has no line break after it, and is given anyway.
        assert_eq!(
            t.push(b"\n{\"app\": \"orders\"}"),
            vec!["2026-12-02T16:11:16 WARN one", "{\"app\": \"orders\"}"]
        );
        // The next record's time runs straight on from the brace.
        assert_eq!(
            t.push(b"2026-12-02T16:11:17 WARN two\n{\"app\": \"ord"),
            vec!["2026-12-02T16:11:17 WARN two"]
        );
        // Half an object is not one.
        assert_eq!(t.push(b"ers\"}"), vec!["{\"app\": \"orders\"}"]);
        // A file of JSON lines: the line break that follows the object
        // ends a line already given, and adds no empty one.
        assert_eq!(t.push(b"\n{\"a\": 1}\n"), vec!["{\"a\": 1}"]);
    }
}
