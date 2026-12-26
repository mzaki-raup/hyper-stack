//! The API client's collection runner (FEAT-0200) against a server on a
//! real socket, with the app's own services on a throwaway data folder:
//! the order, what one request's script hands the next, a data file's
//! rows, stopping, cancelling, the protected environment and what a report
//! may not hold.

use std::sync::Arc;
use std::sync::Mutex;

use hs_core::paths::DataDir;
use hs_core::runtime::NoopWaker;
use hs_core::secrets::KdfParams;
use tool_api::assertions::{Assertion, Op, Source};
use tool_api::model::{Collection, Folder, Globals, Item, Kv, Request};
use tool_api::runner::{self, Input, Live, Options, Report};

/// What the server was asked, in order: "GET /me".
type Seen = Arc<Mutex<Vec<String>>>;

/// A server that answers by path: `/login` gives a token, `/me` wants it
/// back, `/users/<name>` echoes the name, `/fail` is a 500 and `/slow`
/// takes two seconds.
fn serve() -> (String, Seen) {
    use std::io::{BufRead, BufReader, Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let seen: Seen = Arc::default();
    let log = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let log = log.clone();
            std::thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut first = String::new();
                if reader.read_line(&mut first).unwrap_or(0) == 0 {
                    return;
                }
                let mut auth = String::new();
                let mut len = 0usize;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 {
                        return;
                    }
                    let line = line.trim_end();
                    if line.is_empty() {
                        break;
                    }
                    let lower = line.to_ascii_lowercase();
                    if let Some(v) = lower.strip_prefix("content-length:") {
                        len = v.trim().parse().unwrap_or(0);
                    }
                    if lower.starts_with("authorization:") {
                        auth = line[14..].trim().to_string();
                    }
                }
                let mut body = vec![0u8; len];
                let _ = reader.read_exact(&mut body);
                let mut parts = first.split_whitespace();
                let (method, path) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
                log.lock().unwrap().push(format!("{method} {path}"));
                let path_only = path.split('?').next().unwrap_or("");
                let (status, answer) = match path_only {
                    "/login" => ("200 OK", r#"{"token":"t-123"}"#.to_string()),
                    "/me" if auth == "Bearer t-123" => ("200 OK", r#"{"user":"ada"}"#.to_string()),
                    "/me" => ("401 Unauthorized", r#"{"error":"no token"}"#.to_string()),
                    "/fail" => ("500 Internal Server Error", "{}".to_string()),
                    "/slow" => {
                        std::thread::sleep(std::time::Duration::from_secs(2));
                        ("200 OK", "{}".to_string())
                    }
                    p if p.starts_with("/users/") => {
                        ("200 OK", format!(r#"{{"name":"{}"}}"#, &p[7..]))
                    }
                    _ => ("200 OK", "{}".to_string()),
                };
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    answer.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(answer.as_bytes());
            });
        }
    });
    (base, seen)
}

fn request(name: &str, method: &str, url: &str) -> Request {
    Request {
        name: name.into(),
        method: method.into(),
        url: url.into(),
        ..Default::default()
    }
}

fn status_is(expected: &str) -> Assertion {
    Assertion {
        enabled: true,
        source: Source::Status,
        target: String::new(),
        op: Op::Equals,
        expected: expected.into(),
    }
}

fn collection(base: &str, items: Vec<Item>) -> Collection {
    Collection {
        name: "Shop".into(),
        variables: vec![Kv::new("base", base)],
        items,
        ..Default::default()
    }
}

struct Bench {
    boot: crate::bootstrap::Boot,
    tmp: std::path::PathBuf,
}

fn bench(tag: &str) -> Bench {
    let tmp = std::env::temp_dir().join(format!("hs-api-run-{tag}-{}", hs_core::new_id()));
    let paths = DataDir::resolve(Some(&tmp)).unwrap();
    let boot = crate::bootstrap::services(paths, Arc::new(NoopWaker), KdfParams::FAST).unwrap();
    Bench { boot, tmp }
}

impl Bench {
    fn input(&self, collection: Collection, options: Options) -> Input {
        Input {
            collection,
            folder: None,
            libraries: Vec::new(),
            globals: Globals::default(),
            options,
            data: Vec::new(),
            data_file: String::new(),
        }
    }

    fn run(&self, input: &Input) -> Report {
        let s = &self.boot.services;
        let live = Arc::new(parking_lot::Mutex::new(Live::default()));
        let cancel = runner::CancellationToken::new();
        let client = hs_core::ai::http_client();
        s.runtime
            .handle()
            .block_on(runner::run(s, input, &client, &cancel, &live, &|_| {}))
    }
}

#[test]
fn a_run_goes_in_order_and_one_requests_script_feeds_the_next() {
    let (base, seen) = serve();
    let b = bench("order");
    let mut login = request("Login", "POST", "{{base}}/login");
    login.post_script =
        "pm.collectionVariables.set('token', pm.response.json().token);".to_string();
    let mut me = request("Me", "GET", "{{base}}/me");
    me.headers = vec![Kv::new("Authorization", "Bearer {{token}}")];
    me.assertions = vec![status_is("200")];
    me.post_script =
        "pm.test('is ada', () => pm.expect(pm.response.json().user).to.eql('ada'));".to_string();
    let c = collection(
        &base,
        vec![
            Item::Request(login),
            Item::Folder(Folder {
                name: "Account".into(),
                items: vec![Item::Request(me)],
                ..Default::default()
            }),
            Item::Request(request("After", "GET", "{{base}}/after")),
        ],
    );
    let before = c.clone();
    let input = b.input(c, Options::default());
    let report = b.run(&input);

    let names: Vec<&str> = report.rows.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["Login", "Me", "After"]);
    assert_eq!(
        *seen.lock().unwrap(),
        ["POST /login", "GET /me", "GET /after"]
    );
    let me = &report.rows[1];
    assert_eq!(me.folder, "Account");
    assert_eq!(me.status, 200, "the token the first request set was sent");
    assert_eq!(
        me.tests.iter().map(|t| t.passed).collect::<Vec<_>>(),
        [true, true],
        "the table's check and the script's test: {:?}",
        me.tests
    );
    let t = report.totals();
    assert_eq!(
        (t.requests, t.failed, t.tests, t.tests_failed),
        (3, 0, 2, 0)
    );
    assert!(!report.cancelled);
    // What the script set lasted for the run only.
    assert_eq!(input.collection, before);
    let _ = std::fs::remove_dir_all(&b.tmp);
}

#[test]
fn each_iteration_takes_its_row_of_the_data_file_and_the_last_row_again() {
    let (base, seen) = serve();
    let b = bench("data");
    let mut user = request("User", "GET", "{{base}}/users/{{user}}");
    user.assertions = vec![Assertion {
        enabled: true,
        source: Source::JsonPath,
        target: "$.name".into(),
        op: Op::Equals,
        expected: "{{user}}".into(),
    }];
    let mut input = b.input(
        collection(&base, vec![Item::Request(user)]),
        Options {
            iterations: 3,
            ..Default::default()
        },
    );
    input.data = runner::parse_data("user\nada\nbob\n").unwrap();
    let report = b.run(&input);
    assert_eq!(
        *seen.lock().unwrap(),
        ["GET /users/ada", "GET /users/bob", "GET /users/bob"]
    );
    assert_eq!(
        report.rows.iter().map(|r| r.iteration).collect::<Vec<_>>(),
        [1, 2, 3]
    );
    assert!(report.rows.iter().all(|r| !r.failed()), "{:?}", report.rows);
    let _ = std::fs::remove_dir_all(&b.tmp);
}

#[test]
fn a_run_stops_at_the_first_failure_only_when_told_to() {
    let (base, seen) = serve();
    let b = bench("stop");
    let mut fail = request("Fail", "GET", "{{base}}/fail");
    fail.assertions = vec![status_is("200")];
    let items = vec![
        Item::Request(fail),
        Item::Request(request("After", "GET", "{{base}}/after")),
    ];
    let report = b.run(&b.input(collection(&base, items.clone()), Options::default()));
    let t = report.totals();
    assert_eq!((t.requests, t.failed), (2, 1));
    assert_eq!(report.rows[0].tests[0].message, "got 500");

    seen.lock().unwrap().clear();
    let report = b.run(&b.input(
        collection(&base, items),
        Options {
            stop_on_failure: true,
            ..Default::default()
        },
    ));
    assert_eq!(report.rows.len(), 1);
    assert_eq!(*seen.lock().unwrap(), ["GET /fail"]);
    assert!(!report.cancelled, "stopped, not cancelled");
    let _ = std::fs::remove_dir_all(&b.tmp);
}

#[test]
fn a_request_that_cannot_be_sent_fails_its_row_and_the_run_goes_on() {
    let (base, _) = serve();
    let b = bench("unsent");
    let report = b.run(&b.input(
        collection(
            &base,
            vec![
                Item::Request(request("Lost", "GET", "{{base}}/x/{{nowhere}}")),
                Item::Request(request("After", "GET", "{{base}}/after")),
            ],
        ),
        Options::default(),
    ));
    assert_eq!(report.rows.len(), 2);
    assert!(report.rows[0].failed());
    assert!(
        report.rows[0].error.contains("nowhere"),
        "{}",
        report.rows[0].error
    );
    assert_eq!(report.rows[1].status, 200);
    let _ = std::fs::remove_dir_all(&b.tmp);
}

#[test]
fn a_cancel_stops_the_request_in_flight_and_keeps_what_ran() {
    let (base, seen) = serve();
    let b = bench("cancel");
    let s = b.boot.services.clone();
    let input = b.input(
        collection(
            &base,
            vec![
                Item::Request(request("First", "GET", "{{base}}/first")),
                Item::Request(request("Slow", "GET", "{{base}}/slow")),
                Item::Request(request("After", "GET", "{{base}}/after")),
            ],
        ),
        Options::default(),
    );
    let live = Arc::new(parking_lot::Mutex::new(Live::default()));
    let cancel = runner::CancellationToken::new();
    let (live2, cancel2, s2) = (live.clone(), cancel.clone(), s.clone());
    let task = s.runtime.spawn(async move {
        let client = hs_core::ai::http_client();
        runner::run(&s2, &input, &client, &cancel2, &live2, &|_| {}).await
    });
    // Cancel once the first result is in and the slow request is under way.
    let began = std::time::Instant::now();
    while seen.lock().unwrap().len() < 2 {
        assert!(began.elapsed().as_secs() < 20, "the run never got going");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let asked = std::time::Instant::now();
    cancel.cancel();
    let report = s.runtime.handle().block_on(task).unwrap();
    assert!(
        asked.elapsed() < std::time::Duration::from_millis(1500),
        "the slow request was dropped, not waited for"
    );
    assert!(report.cancelled);
    assert_eq!(report.rows.len(), 1, "only what finished is reported");
    assert_eq!(report.rows[0].name, "First");
    assert_eq!(live.lock().rows.len(), 1);
    assert_eq!(live.lock().total, 3);
    assert!(!seen.lock().unwrap().contains(&"GET /after".to_string()));
    let _ = std::fs::remove_dir_all(&b.tmp);
}

#[test]
fn a_protected_environment_skips_the_requests_that_write_until_allowed() {
    let (base, seen) = serve();
    let b = bench("protected");
    let s = &b.boot.services;
    let env = hs_core::environments::Environment {
        name: "Production".into(),
        protected: true,
        ..Default::default()
    };
    let id = env.id.clone();
    {
        let mut envs = s.environments.write();
        envs.upsert(env).unwrap();
        envs.active = Some(id);
    }
    let items = vec![
        Item::Request(request("Read", "GET", "{{base}}/read")),
        Item::Request(request("Write", "POST", "{{base}}/write")),
    ];
    let report = b.run(&b.input(collection(&base, items.clone()), Options::default()));
    assert_eq!(*seen.lock().unwrap(), ["GET /read"]);
    let write = &report.rows[1];
    assert!(write.skipped && !write.failed());
    assert!(write.error.contains("Production"), "{}", write.error);
    assert_eq!(report.environment, "Production");
    let t = report.totals();
    assert_eq!((t.requests, t.failed, t.skipped), (2, 0, 1));

    seen.lock().unwrap().clear();
    let report = b.run(&b.input(
        collection(&base, items),
        Options {
            allow_protected: true,
            ..Default::default()
        },
    ));
    assert_eq!(*seen.lock().unwrap(), ["GET /read", "POST /write"]);
    assert_eq!(report.totals().skipped, 0);
    let _ = std::fs::remove_dir_all(&b.tmp);
}

/// A key with characters a URL has to escape is sent escaped as a Param,
/// and the report keeps it in neither form (found with BUG-0184).
#[test]
fn a_vault_secret_escaped_in_a_url_is_not_written_to_the_report() {
    use secrecy::SecretString;
    let (base, seen) = serve();
    let b = bench("escaped");
    let s = &b.boot.services;
    const KEY: &str = "aB3/x+9=Zq/not+for=disk";
    const SENT: &str = "aB3%2Fx%2B9%3DZq%2Fnot%2Bfor%3Ddisk";
    s.secrets
        .initialize(&SecretString::from("master-for-a-test".to_string()))
        .unwrap();
    let secret = s
        .secrets
        .create("api key", &SecretString::from(KEY.to_string()))
        .unwrap();
    let c = collection(
        &base,
        vec![Item::Request({
            let mut r = request("Keyed", "GET", "{{base}}/users/ada");
            r.params.push(Kv::new("key", &secret.to_string_ref()));
            r
        })],
    );
    let report = b.run(&b.input(c, Options::default()));

    assert_eq!(
        *seen.lock().unwrap(),
        [format!("GET /users/ada?key={SENT}")]
    );
    let row = &report.rows[0];
    assert!(row.url.ends_with("key=***"), "{}", row.url);
    runner::save_report(&runner::reports_dir(&b.tmp), &report).unwrap();
    let text = std::fs::read_to_string(
        std::fs::read_dir(runner::reports_dir(&b.tmp))
            .unwrap()
            .flatten()
            .next()
            .unwrap()
            .path(),
    )
    .unwrap();
    assert!(!text.contains(KEY) && !text.contains(SENT), "{text}");
    let _ = std::fs::remove_dir_all(&b.tmp);
}

#[test]
fn a_vault_secret_sent_in_a_url_is_not_written_to_the_report() {
    use secrecy::SecretString;
    let (base, seen) = serve();
    let b = bench("secret");
    let s = &b.boot.services;
    const KEY: &str = "k-9f3a71c2-not-for-disk";
    s.secrets
        .initialize(&SecretString::from("master-for-a-test".to_string()))
        .unwrap();
    let secret = s
        .secrets
        .create("api key", &SecretString::from(KEY.to_string()))
        .unwrap();
    let mut c = collection(
        &base,
        vec![Item::Request({
            let mut r = request("Keyed", "GET", "{{base}}/users/ada?key={{key}}");
            // A check that fails and says what it got: the key, echoed.
            r.assertions = vec![Assertion {
                enabled: true,
                source: Source::Body,
                target: String::new(),
                op: Op::Equals,
                expected: "{{key}}".into(),
            }];
            r
        })],
    );
    c.variables.push(Kv::new("key", &secret.to_string_ref()));
    let report = b.run(&b.input(c, Options::default()));

    // The server was given the key itself…
    assert_eq!(*seen.lock().unwrap(), [format!("GET /users/ada?key={KEY}")]);
    // …and the report has it nowhere.
    let row = &report.rows[0];
    assert!(row.url.ends_with("key=***"), "{}", row.url);
    assert!(row.failed());
    let saved = runner::save_report(&runner::reports_dir(&b.tmp), &report).unwrap();
    assert!(saved.exists());
    fn holds(dir: &std::path::Path, needle: &[u8]) -> Vec<std::path::PathBuf> {
        let mut hits = Vec::new();
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let p = entry.path();
            if p.is_dir() {
                hits.extend(holds(&p, needle));
            } else if let Ok(bytes) = std::fs::read(&p)
                && bytes.windows(needle.len()).any(|w| w == needle)
            {
                hits.push(p);
            }
        }
        hits
    }
    assert_eq!(
        holds(&b.tmp, KEY.as_bytes()),
        Vec::<std::path::PathBuf>::new(),
        "the secret is in no file of the data folder"
    );
    let _ = std::fs::remove_dir_all(&b.tmp);
}
