//! The API client's collection runner (FEAT-0200) against a server on a
//! real socket, with the app's own services on a throwaway data folder:
//! the order, what one request's script hands the next, a data file's
//! rows, stopping, cancelling, the protected environment and what a report
//! may not hold. The proxy (FEAT-0201) is tried the same way, since a run
//! sends through the path Send does, and so is the cookie jar (FEAT-0202).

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
        s.runtime
            .handle()
            .block_on(runner::run(s, input, &cancel, &live, &|_| {}))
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
    let task = s
        .runtime
        .spawn(async move { runner::run(&s2, &input, &cancel2, &live2, &|_| {}).await });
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

/// What a proxy was asked: the request line's target and the
/// `Proxy-Authorization` it came with ("" when none).
type Proxied = Arc<Mutex<Vec<(String, String)>>>;

/// A proxy for plain HTTP: it answers every request itself with
/// `{"via":"proxy"}` and says what it was asked. Returns its URL.
fn proxy() -> (String, Proxied) {
    use std::io::{BufRead, BufReader, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let seen: Proxied = Arc::default();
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
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 {
                        return;
                    }
                    let line = line.trim_end();
                    if line.is_empty() {
                        break;
                    }
                    if line
                        .to_ascii_lowercase()
                        .starts_with("proxy-authorization:")
                    {
                        auth = line[20..].trim().to_string();
                    }
                }
                let target = first.split_whitespace().nth(1).unwrap_or("").to_string();
                log.lock().unwrap().push((target, auth));
                let answer = r#"{"via":"proxy"}"#;
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    answer.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(answer.as_bytes());
            });
        }
    });
    (url, seen)
}

/// Settings → API Client → Proxy set to `url`, Custom.
fn use_proxy(s: &hs_core::Services, url: &str) {
    let mut settings = s.settings.write();
    settings.api.proxy.mode = hs_core::settings::ProxyMode::Custom;
    settings.api.proxy.url = url.to_string();
}

/// FEAT-0201: a request goes through the proxy Settings names, with the
/// user and the vault's password, and the password is in no file.
#[test]
fn a_request_goes_through_the_proxy_with_its_credentials() {
    use secrecy::SecretString;
    const PASSWORD: &str = "pr0xy/pass+not=for-disk";
    // `ada:<PASSWORD>` as Basic sends it.
    const BASIC: &str = "YWRhOnByMHh5L3Bhc3Mrbm90PWZvci1kaXNr";
    let (proxy_url, proxied) = proxy();
    let b = bench("proxy");
    let s = &b.boot.services;
    s.secrets
        .initialize(&SecretString::from("master-for-a-test".to_string()))
        .unwrap();
    let secret = s
        .secrets
        .create(
            "API Client proxy: password",
            &SecretString::from(PASSWORD.to_string()),
        )
        .unwrap();
    use_proxy(s, &proxy_url);
    {
        let mut settings = s.settings.write();
        settings.api.proxy.user = "ada".into();
        settings.api.proxy.password = secret.to_string_ref();
    }
    s.save_settings().unwrap();

    // A host that does not exist: only the proxy can answer for it.
    let c = collection(
        "http://shop.invalid",
        vec![Item::Request(request("Me", "GET", "{{base}}/me"))],
    );
    let report = b.run(&b.input(c, Options::default()));

    assert_eq!(report.rows[0].error, "");
    assert_eq!(report.rows[0].status, 200);
    assert_eq!(
        *proxied.lock().unwrap(),
        [(
            "http://shop.invalid/me".to_string(),
            format!("Basic {BASIC}")
        )]
    );
    runner::save_report(&runner::reports_dir(&b.tmp), &report).unwrap();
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
    let settings = std::fs::read_to_string(b.tmp.join("settings.toml")).unwrap();
    assert!(settings.contains(&secret.to_string_ref()), "{settings}");
    for needle in [PASSWORD, BASIC] {
        assert_eq!(
            holds(&b.tmp, needle.as_bytes()),
            Vec::<std::path::PathBuf>::new(),
            "{needle} is in no file of the data folder"
        );
    }
    let _ = std::fs::remove_dir_all(&b.tmp);
}

/// A host on the No Proxy list is reached directly; another is not.
#[test]
fn a_host_on_the_no_proxy_list_is_reached_directly() {
    let (base, seen) = serve();
    let (proxy_url, proxied) = proxy();
    let b = bench("noproxy");
    let s = &b.boot.services;
    use_proxy(s, &proxy_url);
    s.settings.write().api.proxy.no_proxy = "localhost, 127.0.0.1".into();
    let c = collection(
        &base,
        vec![
            Item::Request(request("Near", "GET", "{{base}}/users/ada")),
            Item::Request(request("Far", "GET", "http://shop.invalid/far")),
        ],
    );
    let report = b.run(&b.input(c, Options::default()));

    assert_eq!(report.rows[0].error, "");
    assert_eq!(*seen.lock().unwrap(), ["GET /users/ada"]);
    assert_eq!(
        *proxied.lock().unwrap(),
        [("http://shop.invalid/far".to_string(), String::new())]
    );
    let _ = std::fs::remove_dir_all(&b.tmp);
}

/// A request's own Settings tab wins over Settings → API Client, both
/// ways: No Proxy under a proxy, and a proxy of its own under None.
#[test]
fn a_requests_own_proxy_choice_wins_over_the_settings() {
    use tool_api::model::ProxyChoice;
    let (base, seen) = serve();
    let (proxy_url, proxied) = proxy();
    let b = bench("override");
    let s = &b.boot.services;

    use_proxy(s, &proxy_url);
    let mut direct = request("Direct", "GET", "{{base}}/users/ada");
    direct.settings.proxy = ProxyChoice::None;
    let report = b.run(&b.input(
        collection(&base, vec![Item::Request(direct)]),
        Options::default(),
    ));
    assert_eq!(report.rows[0].error, "");
    assert_eq!(*seen.lock().unwrap(), ["GET /users/ada"]);
    assert!(proxied.lock().unwrap().is_empty());

    s.settings.write().api.proxy.mode = hs_core::settings::ProxyMode::None;
    let mut through = request("Through", "GET", "http://shop.invalid/own");
    through.settings.proxy = ProxyChoice::Custom;
    // The address takes variables, as the URL does.
    through.settings.proxy_url = "{{proxy}}".into();
    let mut c = collection(&base, vec![Item::Request(through)]);
    c.variables.push(Kv::new("proxy", &proxy_url));
    let report = b.run(&b.input(c, Options::default()));
    assert_eq!(report.rows[0].error, "");
    assert_eq!(
        *proxied.lock().unwrap(),
        [("http://shop.invalid/own".to_string(), String::new())]
    );
    let _ = std::fs::remove_dir_all(&b.tmp);
}

/// A proxy that cannot be used stops the request before anything is
/// sent, with a sentence: a locked vault that holds its password, an
/// address that is not http or https, no address at all.
#[test]
fn a_proxy_that_cannot_be_used_stops_the_send_with_the_reason() {
    use secrecy::SecretString;
    let (proxy_url, proxied) = proxy();
    let b = bench("badproxy");
    let s = &b.boot.services;
    s.secrets
        .initialize(&SecretString::from("master-for-a-test".to_string()))
        .unwrap();
    let secret = s
        .secrets
        .create(
            "API Client proxy: password",
            &SecretString::from("p4ss-in-vault".to_string()),
        )
        .unwrap();
    let one = || {
        collection(
            "http://shop.invalid",
            vec![Item::Request(request("Me", "GET", "{{base}}/me"))],
        )
    };

    use_proxy(s, &proxy_url);
    {
        let mut settings = s.settings.write();
        settings.api.proxy.user = "ada".into();
        settings.api.proxy.password = secret.to_string_ref();
    }
    s.secrets.lock();
    let report = b.run(&b.input(one(), Options::default()));
    assert_eq!(report.rows[0].error, s.t("api-proxy-vault-locked"));

    s.settings.write().api.proxy.password.clear();
    use_proxy(s, "socks5://127.0.0.1:1080");
    let report = b.run(&b.input(one(), Options::default()));
    assert!(
        report.rows[0].error.contains("socks5://127.0.0.1:1080"),
        "{}",
        report.rows[0].error
    );

    use_proxy(s, "  ");
    let report = b.run(&b.input(one(), Options::default()));
    assert_eq!(report.rows[0].error, s.t("api-proxy-no-url"));

    assert!(proxied.lock().unwrap().is_empty());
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

/// What a cookie server was asked: the path, and the `Cookie` header it
/// came with (empty for none).
type Asked = Arc<Mutex<Vec<(String, String)>>>;

/// The value `/signin` sets, which no file may hold.
const SID: &str = "c00kie-v4lue-not-for-disk";

/// A server that sets cookies: `/signin` sets `sid` for an hour, `/hop`
/// sets `hop` and redirects to `/landed`, and every other path answers
/// `{}`. Returns its port.
fn cookie_server() -> (u16, Asked) {
    use std::io::{BufRead, BufReader, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let asked: Asked = Arc::default();
    let log = asked.clone();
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
                let mut cookie = String::new();
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 {
                        return;
                    }
                    let line = line.trim_end();
                    if line.is_empty() {
                        break;
                    }
                    if line.to_ascii_lowercase().starts_with("cookie:") {
                        cookie = line[7..].trim().to_string();
                    }
                }
                let path = first.split_whitespace().nth(1).unwrap_or("").to_string();
                let (status, extra) = match path.as_str() {
                    "/signin" => (
                        "200 OK",
                        format!("Set-Cookie: sid={SID}; Max-Age=3600; Path=/\r\n"),
                    ),
                    "/hop" => (
                        "302 Found",
                        "Set-Cookie: hop=1; Max-Age=3600; Path=/\r\nLocation: /landed\r\n"
                            .to_string(),
                    ),
                    _ => ("200 OK", String::new()),
                };
                log.lock().unwrap().push((path, cookie));
                let head = format!(
                    "HTTP/1.1 {status}\r\n{extra}Content-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
                );
                let _ = stream.write_all(head.as_bytes());
            });
        }
    });
    (port, asked)
}

/// The cookies of a `Cookie` header, by name: the jar promises which
/// cookies are sent, not their order.
fn cookies_of(header: &str) -> Vec<&str> {
    let mut cookies: Vec<&str> = header.split("; ").filter(|c| !c.is_empty()).collect();
    cookies.sort_unstable();
    cookies
}

/// Every file under `dir` that holds `needle`.
fn files_holding(dir: &std::path::Path, needle: &[u8]) -> Vec<std::path::PathBuf> {
    let mut hits = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let p = entry.path();
        if p.is_dir() {
            hits.extend(files_holding(&p, needle));
        } else if let Ok(bytes) = std::fs::read(&p)
            && bytes.windows(needle.len()).any(|w| w == needle)
        {
            hits.push(p);
        }
    }
    hits
}

/// FEAT-0202: a cookie one request's response sets - a redirect's too -
/// is sent by the next request to that host and to no other, is stored
/// in the vault and in no file, and Clear empties what is stored.
#[test]
fn a_cookie_set_by_one_request_is_sent_by_the_next_and_kept_in_the_vault() {
    use secrecy::SecretString;
    let (port, asked) = cookie_server();
    let base = format!("http://127.0.0.1:{port}");
    let b = bench("cookies");
    let s = &b.boot.services;
    s.secrets
        .initialize(&SecretString::from("master-for-a-test".to_string()))
        .unwrap();

    let items = vec![
        Item::Request(request("Sign In", "GET", "{{base}}/signin")),
        Item::Request(request("Hop", "GET", "{{base}}/hop")),
        Item::Request(request("Orders", "GET", "{{base}}/orders")),
        // The same server by another name is another host.
        Item::Request(request(
            "Elsewhere",
            "GET",
            &format!("http://localhost:{port}/elsewhere"),
        )),
    ];
    let report = b.run(&b.input(collection(&base, items), Options::default()));
    for row in &report.rows {
        assert_eq!(row.error, "", "{}", row.name);
    }
    {
        let asked = asked.lock().unwrap();
        let cookie = |path: &str| {
            let (_, c) = asked.iter().find(|(p, _)| p == path).unwrap();
            cookies_of(c).join("; ")
        };
        assert_eq!(cookie("/signin"), "");
        assert_eq!(cookie("/hop"), format!("sid={SID}"));
        // The redirect's own cookie is there for where it leads.
        assert_eq!(cookie("/landed"), format!("hop=1; sid={SID}"));
        assert_eq!(cookie("/orders"), format!("hop=1; sid={SID}"));
        assert_eq!(cookie("/elsewhere"), "");
    }

    // The run stored the jar: the index names a vault entry, and the
    // value is in no file, the report's included.
    runner::save_report(&runner::reports_dir(&b.tmp), &report).unwrap();
    let jar = tool_api::cookies::active(s).0;
    let index = std::fs::read_to_string(&jar.id().index).unwrap();
    assert!(index.contains("secret:"), "{index}");
    assert_eq!(
        files_holding(&b.tmp, SID.as_bytes()),
        Vec::<std::path::PathBuf>::new(),
        "the cookie's value is in no file of the data folder"
    );
    let labels = |s: &hs_core::Services| -> Vec<String> {
        let mut labels: Vec<String> = s.secrets.list().unwrap().into_iter().map(|e| e.1).collect();
        labels.sort();
        labels
    };
    assert_eq!(labels(s), ["API Client cookies"]);

    // Clear Cookies: nothing is sent, and nothing is left stored.
    jar.clear().unwrap();
    assert_eq!(labels(s), Vec::<String>::new());
    let index = std::fs::read_to_string(&jar.id().index).unwrap();
    assert!(!index.contains("secret:"), "{index}");
    asked.lock().unwrap().clear();
    let after = vec![Item::Request(request("Orders", "GET", "{{base}}/orders"))];
    b.run(&b.input(collection(&base, after), Options::default()));
    assert_eq!(
        *asked.lock().unwrap(),
        [("/orders".to_string(), String::new())]
    );
    let _ = std::fs::remove_dir_all(&b.tmp);
}

/// Each environment has a jar of its own, and no environment has one too.
#[test]
fn the_cookie_jar_is_the_active_environments_own() {
    let (port, asked) = cookie_server();
    let base = format!("http://127.0.0.1:{port}");
    let b = bench("cookie-envs");
    let s = &b.boot.services;
    let mut ids = Vec::new();
    for name in ["Staging", "Production"] {
        let env = hs_core::environments::Environment {
            name: name.into(),
            ..Default::default()
        };
        ids.push(env.id.clone());
        s.environments.write().upsert(env).unwrap();
    }
    let run = |path: &str| {
        let items = vec![Item::Request(request(
            "One",
            "GET",
            &format!("{{{{base}}}}{path}"),
        ))];
        let report = b.run(&b.input(collection(&base, items), Options::default()));
        assert_eq!(report.rows[0].error, "");
        asked.lock().unwrap().pop().unwrap().1
    };

    s.environments.write().active = Some(ids[0].clone());
    run("/signin");
    assert_eq!(run("/orders"), format!("sid={SID}"));
    // Production was never signed in to, and neither was no environment.
    s.environments.write().active = Some(ids[1].clone());
    assert_eq!(run("/orders"), "");
    s.environments.write().active = None;
    assert_eq!(run("/orders"), "");
    // Back in Staging the cookie is still there.
    s.environments.write().active = Some(ids[0].clone());
    assert_eq!(run("/orders"), format!("sid={SID}"));
    let _ = std::fs::remove_dir_all(&b.tmp);
}

/// With cookies off - for one request, or in Settings - nothing is sent
/// from the jar and nothing a response sets is kept.
#[test]
fn a_request_or_the_settings_can_leave_the_cookie_jar_out() {
    let (port, asked) = cookie_server();
    let base = format!("http://127.0.0.1:{port}");
    let b = bench("cookie-off");
    let s = &b.boot.services;
    let run = |items: Vec<Item>| {
        asked.lock().unwrap().clear();
        let report = b.run(&b.input(collection(&base, items), Options::default()));
        for row in &report.rows {
            assert_eq!(row.error, "", "{}", row.name);
        }
        let asked = asked.lock().unwrap();
        asked.iter().map(|(_, c)| c.clone()).collect::<Vec<_>>()
    };
    let plain = |name: &str, path: &str| request(name, "GET", &format!("{{{{base}}}}{path}"));
    let without = |name: &str, path: &str| {
        let mut r = plain(name, path);
        r.settings.no_cookies = true;
        r
    };

    // A request with cookies off keeps none of what its response sets…
    let sent = run(vec![
        Item::Request(without("Sign In", "/signin")),
        Item::Request(plain("Orders", "/orders")),
    ]);
    assert_eq!(sent, ["", ""]);
    // …and sends none of what another request's kept.
    let sent = run(vec![
        Item::Request(plain("Sign In", "/signin")),
        Item::Request(without("Quiet", "/orders")),
        Item::Request(plain("Orders", "/orders")),
    ]);
    assert_eq!(sent, [String::new(), String::new(), format!("sid={SID}")]);

    // Off in Settings: no request sends one, though the jar still has it.
    s.settings.write().api.cookies = false;
    let sent = run(vec![Item::Request(plain("Orders", "/orders"))]);
    assert_eq!(sent, [""]);
    s.settings.write().api.cookies = true;
    let sent = run(vec![Item::Request(plain("Orders", "/orders"))]);
    assert_eq!(sent, [format!("sid={SID}")]);
    let _ = std::fs::remove_dir_all(&b.tmp);
}

// ---- Client certificates (FEAT-0203) ---------------------------------

/// A file of tool-api's mutual TLS fixtures (their README says how they
/// were made).
fn mtls_fixture(name: &str) -> String {
    format!(
        "{}/../tools/tool-api/tests/fixtures/mtls/{name}",
        env!("CARGO_MANIFEST_DIR").replace('\\', "/")
    )
}

/// The passphrase of the encrypted fixtures.
const MTLS_PASSPHRASE: &str = "fixture-passphrase";

/// A TLS server on the loopback address that refuses a client without a
/// certificate of the fixtures' authority. It answers `{}` and keeps the
/// path of each request it was let read.
fn mtls_server() -> (u16, Arc<Mutex<Vec<String>>>) {
    use rustls::pki_types::pem::PemObject;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};
    use std::io::{BufRead, BufReader, Write};
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut roots = rustls::RootCertStore::empty();
    for ca in CertificateDer::pem_file_iter(mtls_fixture("ca.pem")).unwrap() {
        roots.add(ca.unwrap()).unwrap();
    }
    let verifier = rustls::server::WebPkiClientVerifier::builder_with_provider(
        Arc::new(roots),
        provider.clone(),
    )
    .build()
    .unwrap();
    let certs: Vec<_> = CertificateDer::pem_file_iter(mtls_fixture("server.pem"))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let key = PrivateKeyDer::from_pem_file(mtls_fixture("server.key")).unwrap();
    let config = Arc::new(
        rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_client_cert_verifier(verifier)
            .with_single_cert(certs, key)
            .unwrap(),
    );
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let log = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { break };
            let (config, log) = (config.clone(), log.clone());
            std::thread::spawn(move || {
                let Ok(conn) = rustls::ServerConnection::new(config) else {
                    return;
                };
                let mut tls = rustls::StreamOwned::new(conn, stream);
                let mut first = String::new();
                {
                    // A client that showed no certificate fails here.
                    let mut reader = BufReader::new(&mut tls);
                    if reader.read_line(&mut first).unwrap_or(0) == 0 {
                        // Read what it had already sent: a socket closed
                        // over unread bytes is reset, and the reset can
                        // overtake the alert that says why.
                        let tcp = &mut reader.get_mut().sock;
                        let _ = tcp.shutdown(std::net::Shutdown::Write);
                        let _ = tcp.set_read_timeout(Some(std::time::Duration::from_secs(5)));
                        let _ = std::io::copy(tcp, &mut std::io::sink());
                        return;
                    }
                    loop {
                        let mut line = String::new();
                        if reader.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
                            break;
                        }
                    }
                }
                log.lock()
                    .unwrap()
                    .push(first.split_whitespace().nth(1).unwrap_or("").to_string());
                let _ = tls.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
                );
                tls.conn.send_close_notify();
                let _ = tls.flush();
            });
        }
    });
    (port, seen)
}

#[test]
fn a_host_is_shown_its_client_certificate_and_refuses_a_request_without_one() {
    use hs_core::settings::ApiCertificate;
    use secrecy::SecretString;
    let (port, seen) = mtls_server();
    let base = format!("https://127.0.0.1:{port}");
    let b = bench("mtls");
    let s = &b.boot.services;
    s.secrets
        .initialize(&SecretString::from("master-for-a-test".to_string()))
        .unwrap();
    let store = |value: &str| {
        s.secrets
            .create(
                "API Client certificate: passphrase",
                &SecretString::from(value.to_string()),
            )
            .unwrap()
            .to_string_ref()
    };
    let passphrase = store(MTLS_PASSPHRASE);
    let wrong = store("not-the-passphrase");
    let entry = |host: String, cert: &str, key: &str, passphrase: &str| ApiCertificate {
        host,
        cert: if cert.is_empty() {
            String::new()
        } else {
            mtls_fixture(cert)
        },
        key: if key.is_empty() {
            String::new()
        } else {
            mtls_fixture(key)
        },
        passphrase: passphrase.to_string(),
        ca: mtls_fixture("ca.pem"),
    };
    let here = format!("127.0.0.1:{port}");
    let run = |certificates: Vec<ApiCertificate>| {
        s.settings.write().api.certificates = certificates;
        s.save_settings().unwrap();
        seen.lock().unwrap().clear();
        let c = collection(
            &base,
            vec![Item::Request(request("Me", "GET", "{{base}}/me"))],
        );
        let report = b.run(&b.input(c, Options::default()));
        (report.rows[0].error.clone(), report.rows[0].status)
    };

    // The authority alone: the server is trusted, and it refuses a client
    // that shows no certificate. The message says where one is set.
    let (error, _) = run(vec![entry(here.clone(), "", "", "")]);
    assert!(
        error.contains("asks for a client certificate"),
        "the refusal is explained: {error}"
    );
    assert!(seen.lock().unwrap().is_empty());

    // An entry for another port of the host is not this server's.
    let (error, _) = run(vec![entry(
        "127.0.0.1:1".into(),
        "client.pem",
        "client.key",
        "",
    )]);
    assert_ne!(error, "", "no entry, so not even the authority is trusted");

    // A PEM pair; an encrypted key with its passphrase from the vault; a
    // PKCS#12 file, new and old. The host matches with and without port.
    for (host, cert, key, pass) in [
        (here.clone(), "client.pem", "client.key", ""),
        (
            "127.0.0.1".to_string(),
            "client.pem",
            "client-enc.key",
            passphrase.as_str(),
        ),
        (here.clone(), "client.pfx", "", passphrase.as_str()),
        (here.clone(), "client-legacy.pfx", "", passphrase.as_str()),
    ] {
        let (error, status) = run(vec![entry(host, cert, key, pass)]);
        assert_eq!((error.as_str(), status), ("", 200), "{cert} {key}");
        assert_eq!(*seen.lock().unwrap(), ["/me"], "{cert} {key}");
    }

    // What cannot be opened stops the send with a sentence naming the file.
    let (error, _) = run(vec![entry(
        here.clone(),
        "client.pem",
        "client-enc.key",
        &wrong,
    )]);
    assert!(
        error.contains("passphrase does not open") && error.contains("client-enc.key"),
        "{error}"
    );
    let (error, _) = run(vec![entry(here.clone(), "client.pfx", "", "")]);
    assert!(error.contains("no passphrase is stored"), "{error}");
    let (error, _) = run(vec![entry(here.clone(), "gone.pem", "", "")]);
    assert!(
        error.contains("gone.pem") && error.contains("could not be read"),
        "{error}"
    );
    assert!(seen.lock().unwrap().is_empty());

    // The passphrase is in the vault only: the settings hold its
    // reference, and no file of the data folder holds the passphrase.
    let (error, _) = run(vec![entry(here.clone(), "client.pfx", "", &passphrase)]);
    assert_eq!(error, "");
    let settings = std::fs::read_to_string(b.tmp.join("settings.toml")).unwrap();
    assert!(settings.contains(&passphrase), "{settings}");
    assert_eq!(
        files_holding(&b.tmp, MTLS_PASSPHRASE.as_bytes()),
        Vec::<std::path::PathBuf>::new()
    );

    // A locked vault: the request is not sent without the passphrase.
    s.secrets.lock();
    let (error, _) = run(vec![entry(here, "client.pfx", "", &passphrase)]);
    assert!(error.contains("vault is locked"), "{error}");
    let _ = std::fs::remove_dir_all(&b.tmp);
}
