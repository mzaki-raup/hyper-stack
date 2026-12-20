//! The HTTP server source against a local mock server
//! (docs/tools/logs.md §22): a static file server with byte ranges, and
//! one without. Nothing here leaves 127.0.0.1.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::Mutex;

use reqwest::Url;
use tool_logs::http::{self, Kind, Poll, TestAnswer, WholePoll};

/// One file the mock serves.
#[derive(Clone)]
struct Served {
    body: Vec<u8>,
    /// Empty sends no `Content-Type` at all.
    content_type: &'static str,
}

/// One request the mock saw.
#[derive(Debug, Clone)]
struct Seen {
    method: String,
    path: String,
    range: Option<String>,
    accept_encoding: Option<String>,
}

struct Mock {
    base: String,
    files: Arc<Mutex<HashMap<String, Served>>>,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl Mock {
    fn url(&self, path: &str) -> Url {
        Url::parse(&format!("{}{path}", self.base)).unwrap()
    }

    fn put(&self, path: &str, body: &[u8], content_type: &'static str) {
        self.files.lock().unwrap().insert(
            path.to_string(),
            Served {
                body: body.to_vec(),
                content_type,
            },
        );
    }

    fn append(&self, path: &str, more: &[u8]) {
        let mut files = self.files.lock().unwrap();
        files.get_mut(path).unwrap().body.extend_from_slice(more);
    }

    fn ranges_asked(&self) -> Vec<String> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .filter_map(|s| s.range.clone())
            .collect()
    }
}

fn etag(body: &[u8]) -> String {
    let sum: u64 = body.iter().map(|b| u64::from(*b)).sum();
    format!("\"{}-{sum}\"", body.len())
}

/// A static file server on a free port. With `ranges` it answers byte
/// ranges as Apache does - a suffix range, an open one, `416` with no
/// `Content-Range` past the end; without, every `GET` is the whole file,
/// conditional on its `ETag`.
fn serve(ranges: bool) -> Mock {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let files: Arc<Mutex<HashMap<String, Served>>> = Arc::default();
    let seen: Arc<Mutex<Vec<Seen>>> = Arc::default();
    let (their_files, their_seen) = (files.clone(), seen.clone());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut head = Vec::new();
            let mut byte = [0u8; 1];
            while !head.ends_with(b"\r\n\r\n") {
                match stream.read(&mut byte) {
                    Ok(1) => head.push(byte[0]),
                    _ => break,
                }
            }
            let head = String::from_utf8_lossy(&head).to_string();
            let mut lines = head.lines();
            let mut first = lines.next().unwrap_or_default().split_whitespace();
            let method = first.next().unwrap_or_default().to_string();
            let path = first.next().unwrap_or_default().to_string();
            let headers: HashMap<String, String> = lines
                .filter_map(|l| l.split_once(':'))
                .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
                .collect();
            their_seen.lock().unwrap().push(Seen {
                method: method.clone(),
                path: path.clone(),
                range: headers.get("range").cloned(),
                accept_encoding: headers.get("accept-encoding").cloned(),
            });
            let file = their_files.lock().unwrap().get(&path).cloned();
            let Some(file) = file else {
                let body = b"<html><body><h1>Not Found</h1></body></html>";
                let _ = write!(
                    stream,
                    "HTTP/1.1 404 Not Found\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                if method != "HEAD" {
                    let _ = stream.write_all(body);
                }
                continue;
            };
            let len = file.body.len();
            let tag = etag(&file.body);
            let mut common = format!(
                "ETag: {tag}\r\nLast-Modified: Wed, 02 Dec 2026 08:11:16 GMT\r\nConnection: close\r\n"
            );
            if !file.content_type.is_empty() {
                common.push_str(&format!("Content-Type: {}\r\n", file.content_type));
            }
            if ranges {
                common.push_str("Accept-Ranges: bytes\r\n");
            }
            if method == "HEAD" {
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\n{common}Content-Length: {len}\r\n\r\n"
                );
                continue;
            }
            let span = headers
                .get("range")
                .filter(|_| ranges)
                .and_then(|r| r.strip_prefix("bytes="))
                .and_then(|r| r.split_once('-'))
                .map(|(a, b)| (a.to_string(), b.to_string()));
            match span {
                Some((a, b)) => {
                    let (from, to) = if a.is_empty() {
                        // A suffix range: the last N bytes.
                        let n: usize = b.parse().unwrap_or(0);
                        (len.saturating_sub(n), len)
                    } else {
                        let from: usize = a.parse().unwrap_or(0);
                        let to = b.parse::<usize>().map_or(len, |b| (b + 1).min(len));
                        (from, to)
                    };
                    if from >= len {
                        let _ = write!(
                            stream,
                            "HTTP/1.1 416 Range Not Satisfiable\r\n{common}Content-Length: 0\r\n\r\n"
                        );
                        continue;
                    }
                    let _ = write!(
                        stream,
                        "HTTP/1.1 206 Partial Content\r\n{common}Content-Range: bytes {from}-{}/{len}\r\nContent-Length: {}\r\n\r\n",
                        to - 1,
                        to - from
                    );
                    let _ = stream.write_all(&file.body[from..to]);
                }
                None => {
                    if headers.get("if-none-match") == Some(&tag) {
                        let _ = write!(stream, "HTTP/1.1 304 Not Modified\r\n{common}\r\n");
                        continue;
                    }
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\n{common}Content-Length: {len}\r\n\r\n"
                    );
                    let _ = stream.write_all(&file.body);
                }
            }
        }
    });
    Mock { base, files, seen }
}

fn block_on<T>(fut: impl std::future::Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(fut)
}

/// `count` numbered lines, each about a hundred bytes.
fn log(count: usize) -> (Vec<String>, Vec<u8>) {
    let lines: Vec<String> = (1..=count)
        .map(|i| {
            format!(
                "2026-12-02T16:11:16.246+08:00  INFO 429685 --- [nio-8001-exec-4] o.s.a.Orders : line {i:06} of the file"
            )
        })
        .collect();
    let mut body = lines.join("\n").into_bytes();
    body.push(b'\n');
    (lines, body)
}

#[test]
fn the_tail_comes_by_a_suffix_range_and_the_partial_first_line_is_dropped() {
    let mock = serve(true);
    // About 2 MB: the first 256 KiB hold some 2,500 lines.
    let (lines, body) = log(20_000);
    mock.put("/app/app.log", &body, "text/plain");
    let url = mock.url("/app/app.log");
    block_on(async {
        let c = http::client().unwrap();
        let tail = http::read_tail(&c, &url, 2_000).await.unwrap();
        assert_eq!(tail.lines.len(), 2_000);
        assert_eq!(tail.lines, lines[18_000..]);
        assert!(tail.ranges && !tail.capped);
        assert_eq!(tail.end, body.len() as u64);
        assert!(tail.pending.is_empty());
        // `start` is the first byte held: the file from there is exactly
        // the lines that came.
        let held = &body[tail.start as usize..];
        assert!(held.starts_with(lines[18_000].as_bytes()));
        assert_eq!(mock.ranges_asked(), vec!["bytes=-262144"]);
    });
    // More lines than the first range holds: the range doubles.
    block_on(async {
        mock.seen.lock().unwrap().clear();
        let c = http::client().unwrap();
        let tail = http::read_tail(&c, &url, 6_000).await.unwrap();
        assert_eq!(tail.lines, lines[14_000..]);
        assert_eq!(
            mock.ranges_asked(),
            vec!["bytes=-262144", "bytes=-524288", "bytes=-1048576"]
        );
        // Every request asked for the file's own bytes.
        assert!(
            mock.seen
                .lock()
                .unwrap()
                .iter()
                .all(|s| s.accept_encoding.as_deref() == Some("identity"))
        );
    });
}

#[test]
fn a_file_smaller_than_the_range_comes_whole_and_an_empty_one_has_no_lines() {
    let mock = serve(true);
    let (lines, body) = log(40);
    mock.put("/small.log", &body, "text/plain; charset=utf-8");
    mock.put("/empty.log", b"", "text/plain");
    block_on(async {
        let c = http::client().unwrap();
        let tail = http::read_tail(&c, &mock.url("/small.log"), 2_000)
            .await
            .unwrap();
        assert_eq!(tail.lines, lines);
        // The file's start is held: there is nothing older.
        assert_eq!(tail.start, 0);
        let older = http::read_older(&c, &mock.url("/small.log"), tail.start, 2_000)
            .await
            .unwrap();
        assert!(older.lines.is_empty());
        let empty = http::read_tail(&c, &mock.url("/empty.log"), 2_000)
            .await
            .unwrap();
        assert!(empty.lines.is_empty());
        assert_eq!((empty.start, empty.end), (0, 0));
    });
}

#[test]
fn follow_reads_what_was_added_and_notices_a_file_that_started_again() {
    let mock = serve(true);
    let (_, body) = log(100);
    mock.put("/app.log", &body, "text/plain");
    let url = mock.url("/app.log");
    block_on(async {
        let c = http::client().unwrap();
        let mut offset = body.len() as u64;
        // Nothing new: the server answers 416 with no Content-Range, and
        // the headers say the file is as long as it was.
        assert_eq!(http::poll(&c, &url, offset).await.unwrap(), Poll::Nothing);
        mock.append("/app.log", b"one more line\nand half of ");
        let Poll::Bytes(added) = http::poll(&c, &url, offset).await.unwrap() else {
            panic!("the bytes added");
        };
        assert_eq!(added, b"one more line\nand half of ");
        offset += added.len() as u64;
        // The half line waits for its line break.
        let mut tailer = http::Tailer::default();
        assert_eq!(tailer.push(&added), vec!["one more line"]);
        mock.append("/app.log", b"the next\n");
        let Poll::Bytes(added) = http::poll(&c, &url, offset).await.unwrap() else {
            panic!("the bytes added");
        };
        assert_eq!(tailer.push(&added), vec!["and half of the next"]);
        offset += added.len() as u64;
        // Rotated: a shorter file. Reading resumes from byte 0.
        mock.put("/app.log", b"a new file\n", "text/plain");
        assert_eq!(http::poll(&c, &url, offset).await.unwrap(), Poll::Rotated);
        assert_eq!(
            http::poll(&c, &url, 0).await.unwrap(),
            Poll::Bytes(b"a new file\n".to_vec())
        );
    });
}

#[test]
fn load_older_walks_back_to_the_files_start() {
    let mock = serve(true);
    let (lines, body) = log(9_000);
    mock.put("/app.log", &body, "text/plain");
    let url = mock.url("/app.log");
    block_on(async {
        let c = http::client().unwrap();
        let tail = http::read_tail(&c, &url, 2_000).await.unwrap();
        let mut held = tail.lines.clone();
        let mut oldest = tail.start;
        let mut presses = 0;
        while oldest > 0 {
            let older = http::read_older(&c, &url, oldest, 2_000).await.unwrap();
            assert!(older.lines.len() <= 2_000 && !older.lines.is_empty());
            assert!(older.start < oldest);
            let mut all = older.lines;
            all.extend(held);
            held = all;
            oldest = older.start;
            presses += 1;
        }
        // 9,000 lines, 2,000 at a time: four presses, and every line of
        // the file once, in order.
        assert_eq!(presses, 4);
        assert_eq!(held, lines);
    });
}

#[test]
fn a_server_without_byte_ranges_is_read_whole_and_polled_conditionally() {
    let mock = serve(false);
    let (lines, body) = log(5_000);
    mock.put("/app.log", &body, "text/plain");
    let url = mock.url("/app.log");
    block_on(async {
        let c = http::client().unwrap();
        let tail = http::read_tail(&c, &url, 2_000).await.unwrap();
        // The range came back as the whole file: its last lines are kept.
        assert!(!tail.ranges);
        assert_eq!(tail.lines, lines[3_000..]);
        assert_eq!(tail.end, body.len() as u64);
        assert!(body[tail.start as usize..].starts_with(lines[3_000].as_bytes()));
        // Unchanged: 304.
        let poll = http::poll_whole(&c, &url, tail.end, &tail.etag, &tail.modified)
            .await
            .unwrap();
        assert_eq!(poll, WholePoll::NotModified);
        // Grown: the whole file is downloaded and skipped to the offset.
        mock.append("/app.log", b"added\n");
        let WholePoll::Read {
            data,
            total,
            rotated,
            etag,
            ..
        } = http::poll_whole(&c, &url, tail.end, &tail.etag, &tail.modified)
            .await
            .unwrap()
        else {
            panic!("a read");
        };
        assert_eq!((data.as_slice(), rotated), (&b"added\n"[..], false));
        assert_eq!(total, body.len() as u64 + 6);
        // Started again: all of the shorter file.
        mock.put("/app.log", b"new\n", "text/plain");
        let WholePoll::Read { data, rotated, .. } =
            http::poll_whole(&c, &url, total, &etag, "").await.unwrap()
        else {
            panic!("a read");
        };
        assert_eq!((data.as_slice(), rotated), (&b"new\n"[..], true));
        // Older lines without ranges: the file again, kept up to the
        // oldest byte held.
        mock.put("/app.log", &body, "text/plain");
        let older = http::read_older_whole(&c, &url, tail.start, 2_000)
            .await
            .unwrap();
        assert_eq!(older.lines, lines[1_000..3_000]);
        // A poll that asks a range of a server without them is told so.
        assert_eq!(http::poll(&c, &url, 10).await.unwrap(), Poll::NoRanges);
    });
}

#[test]
fn only_text_is_read_and_a_page_is_a_folder() {
    let mock = serve(true);
    mock.put(
        "/app/app.jar",
        b"PK\x03\x04\0\0binary",
        "application/java-archive",
    );
    mock.put("/app/app.log", b"a line\n", "text/plain");
    mock.put("/app/notype.log", b"plain text with no type\n", "");
    mock.put("/app/notype.bin", b"\x7fELF\0\0\0binary", "");
    // How a server says it does not know: nginx, for a `.log`.
    mock.put("/app/unknown.log", b"a line\n", "application/octet-stream");
    mock.put(
        "/app/unknown.bin",
        b"MZ\0\0binary",
        "application/octet-stream",
    );
    // A folder linked without its slash answers as its page.
    mock.put(
        "/app/logs",
        include_bytes!("fixtures/nginx-autoindex.html"),
        "text/html",
    );
    block_on(async {
        let c = http::client().unwrap();
        let kind = |path: &'static str| {
            let (c, url) = (c.clone(), mock.url(path));
            async move {
                let p = http::probe(&c, &url).await.unwrap();
                http::kind_of(&c, &p).await.unwrap()
            }
        };
        assert_eq!(kind("/app/app.log").await, Kind::Text);
        assert_eq!(kind("/app/notype.log").await, Kind::Text);
        assert_eq!(kind("/app/logs").await, Kind::Folder);
        let Kind::Refused(why) = kind("/app/app.jar").await else {
            panic!("a jar is refused");
        };
        assert!(why.contains("application/java-archive") && why.starts_with("only text files"));
        assert!(matches!(kind("/app/notype.bin").await, Kind::Refused(_)));
        assert_eq!(kind("/app/unknown.log").await, Kind::Text);
        assert!(matches!(kind("/app/unknown.bin").await, Kind::Refused(_)));
        // What Test Connection says of each.
        assert_eq!(
            http::test(&mock.url("/app/logs")).await.unwrap(),
            TestAnswer::Page
        );
        assert_eq!(
            http::test(&mock.url("/app/app.log")).await.unwrap(),
            TestAnswer::File {
                size: Some(7),
                modified: "Wed, 02 Dec 2026 08:11:16 GMT".into(),
                ranges: true,
            }
        );
        // The page read as a listing, resolved against its own address.
        let (at, entries) = http::list(&c, &mock.url("/app/logs")).await.unwrap();
        assert_eq!(at.path(), "/app/logs");
        // Below `/app/`, the page's own folder: its links resolve there.
        assert!(entries.iter().any(|e| e.name == "app.log"));
        // A file is not a page that lists files.
        let err = http::list(&c, &mock.url("/app/app.log")).await.unwrap_err();
        assert!(err.contains("not a page that lists files"), "{err}");
    });
}

#[test]
fn a_missing_file_and_a_closed_port_are_sentences() {
    let mock = serve(true);
    block_on(async {
        let c = http::client().unwrap();
        let err = http::probe(&c, &mock.url("/nope.log")).await.unwrap_err();
        assert!(err.contains("not found (404)"), "{err}");
        let err = http::list(&c, &mock.url("/nope/")).await.unwrap_err();
        assert!(err.contains("not found (404)"), "{err}");
        // A port held by a socket that does not listen, so nothing answers
        // and no other test is given it (BUG-0159); port 9 is open on a
        // machine that runs Windows' Simple TCP/IP Services (BUG-0150).
        let held = socket2::Socket::new(
            socket2::Domain::IPV4,
            socket2::Type::STREAM,
            Some(socket2::Protocol::TCP),
        )
        .unwrap();
        held.bind(&std::net::SocketAddr::from(([127, 0, 0, 1], 0)).into())
            .unwrap();
        let port = held
            .local_addr()
            .ok()
            .and_then(|a| a.as_socket())
            .unwrap()
            .port();
        let closed = Url::parse(&format!("http://127.0.0.1:{port}/app.log")).unwrap();
        let err = http::probe(&c, &closed).await.unwrap_err();
        assert!(
            err.contains(&format!("nothing answered at 127.0.0.1:{port}")),
            "{err}"
        );
    });
    // HEAD was what asked: the source only sends GET and HEAD.
    let seen = mock.seen.lock().unwrap();
    assert!(seen.iter().all(|s| s.method == "HEAD" || s.method == "GET"));
    assert!(
        seen.iter()
            .any(|s| s.method == "HEAD" && s.path == "/nope.log")
    );
}

#[test]
fn two_servers_on_two_ports_are_read_side_by_side() {
    let (one, two) = (serve(true), serve(true));
    one.put("/app.log", b"from the first\n", "text/plain");
    two.put("/app.log", b"from the second\n", "text/plain");
    assert_ne!(one.base, two.base);
    block_on(async {
        let c = http::client().unwrap();
        let a = http::read_tail(&c, &one.url("/app.log"), 10).await.unwrap();
        let b = http::read_tail(&c, &two.url("/app.log"), 10).await.unwrap();
        assert_eq!(a.lines, vec!["from the first"]);
        assert_eq!(b.lines, vec!["from the second"]);
    });
    // Each is a source of its own, named by its host and port.
    let spec = |m: &Mock| tool_logs::source::SourceSpec::Http {
        url: format!("{}/", m.base),
        file: "app.log".into(),
        follow_secs: 5,
    };
    assert_ne!(spec(&one).uri(), spec(&two).uri());
    assert_ne!(spec(&one).label(), spec(&two).label());
    assert!(spec(&one).label().starts_with("127.0.0.1:"));
}
