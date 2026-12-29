//! A note's steps as they run through the tools themselves (FEAT-0234):
//! what asks, what is refused, what the audit log has and what is hidden.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::time::Duration;

use hs_core::Services;
use hs_core::audit::{Outcome, Record};
use hs_core::connections::ConnectionProfile;
use hs_core::environments::Environment;
use hs_core::paths::DataDir;
use hs_core::runbook::{Answer, CancellationToken, Step};
use hs_core::runtime::NoopWaker;
use hs_core::secrets::KdfParams;
use hs_core::tunnels::{
    ExecOutput, ExecResult, ForwardResult, ForwardSpec, TunnelError, TunnelInfo, Tunnels,
};
use parking_lot::Mutex;
use secrecy::SecretString;
use tokio::sync::oneshot;

/// A host that answers every command with what it was sent.
#[derive(Default)]
struct Echo {
    ran: Mutex<Vec<String>>,
}

impl Tunnels for Echo {
    fn ensure_local_forward(&self, _: &str, _: &str, _: u16) -> oneshot::Receiver<ForwardResult> {
        let (tx, rx) = oneshot::channel();
        let _ = tx.send(Err(TunnelError::Other("not here".into())));
        rx
    }
    fn open(&self, _: ForwardSpec) -> u64 {
        0
    }
    fn stop(&self, _: u64) {}
    fn list(&self) -> Vec<TunnelInfo> {
        Vec::new()
    }
    fn exec(&self, _: &str, line: &str, _: Option<SecretString>) -> oneshot::Receiver<ExecResult> {
        self.ran.lock().push(line.to_string());
        let (tx, rx) = oneshot::channel();
        let _ = tx.send(Ok(ExecOutput {
            stdout: format!("ran {line}"),
            stderr: String::new(),
            status: u32::from(line.contains("false")),
        }));
        rx
    }
}

struct Bench {
    tmp: tempfile::TempDir,
    boot: crate::bootstrap::Boot,
    host: Arc<Echo>,
}

const SECRET: &str = "zq7-made-up-secret";

fn bench() -> Bench {
    let tmp = tempfile::tempdir().unwrap();
    let paths = DataDir::resolve(Some(tmp.path())).unwrap();
    let mut boot = crate::bootstrap::services(paths, Arc::new(NoopWaker), KdfParams::FAST).unwrap();
    let host = Arc::new(Echo::default());
    boot.services.tunnels = host.clone();
    let s = &boot.services;
    s.secrets
        .initialize(&SecretString::from("made-up"))
        .unwrap();
    let secret = s.secrets.create("t", &SecretString::from(SECRET)).unwrap();
    for (id, protected) in [("dev", false), ("prod", true)] {
        let e = Environment {
            id: id.into(),
            name: id.into(),
            protected,
            variables: [
                ("table".to_string(), "orders".to_string()),
                ("login".to_string(), secret.to_string_ref()),
            ]
            .into(),
            ..Default::default()
        };
        s.environments.write().upsert(e).unwrap();
        let file = tmp.path().join(format!("{id}.db"));
        for (kind, name, fields) in [
            (
                "db",
                "shop",
                format!("db = {{ engine = 'sqlite', path = '{}' }}", file.display()),
            ),
            ("ssh", "web", "ssh = { host = '127.0.0.1' }".to_string()),
            ("docker", "engine", String::new()),
        ] {
            let c = ConnectionProfile {
                id: format!("{kind}-{id}"),
                name: format!("{name} {id}"),
                kind: kind.into(),
                environment: Some(id.into()),
                fields: fields.parse().unwrap(),
                ..Default::default()
            };
            s.connections.write().upsert(c).unwrap();
        }
    }
    Bench { tmp, boot, host }
}

impl Bench {
    fn s(&self) -> &Services {
        &self.boot.services
    }

    fn ready(&self, info: &str, code: &str) -> Result<hs_core::runbook::Ready, String> {
        let step = Step::parse(info, code).expect("a step");
        self.s().runbook.ready(self.s(), &step)
    }

    fn run(&self, info: &str, code: &str) -> Result<Answer, String> {
        let r = self.ready(info, code)?;
        self.s()
            .runtime
            .handle()
            .block_on((r.run)(CancellationToken::new()))
    }

    fn log(&self) -> Vec<Record> {
        assert!(self.s().audit.flush(Duration::from_secs(10)));
        self.s().audit.read().unwrap().0
    }
}

fn holds(dir: &std::path::Path, needle: &str) -> bool {
    std::fs::read_dir(dir).unwrap().flatten().any(|e| {
        let p = e.path();
        if p.is_dir() {
            holds(&p, needle)
        } else {
            std::fs::read(&p).is_ok_and(|b| b.windows(needle.len()).any(|w| w == needle.as_bytes()))
        }
    })
}

#[test]
fn a_sql_step_reads_at_once_and_asks_before_a_write() {
    let b = bench();
    let on = "sql run on=\"shop dev\"";
    let make =
        "create table {{table}} (id int, who text); insert into orders values (1, 'zq7-row')";
    let asked = b.ready(on, make).unwrap().ask.expect("asked about");
    assert!(asked.contains("create table orders"), "{asked}");
    b.run(on, make).unwrap();
    assert!(b.ready(on, "select * from orders").unwrap().ask.is_none());
    let a = b.run(on, "select * from {{table}}").unwrap();
    assert_eq!(a.columns, ["id", "who"]);
    assert_eq!(a.rows, [["1", "zq7-row"]]);
    let e = b.run(on, "select * from nowhere").unwrap_err();
    assert!(e.contains("nowhere"), "{e}");
    // An open transaction ends with its step, and says so.
    let left = b.run(on, "begin; delete from orders").unwrap();
    assert!(left.failed);
    assert_eq!(b.run(on, "select * from orders").unwrap().rows.len(), 1);
    // The writes are in the log, the reads are not, and no value is.
    let log = b.log();
    let verbs: Vec<&str> = log.iter().map(|r| r.verb.as_str()).collect();
    assert_eq!(verbs, ["create", "insert", "delete"]);
    assert!(!format!("{log:?}").contains("zq7-row"));
}

#[test]
fn a_protected_environment_refuses_every_write() {
    let b = bench();
    let refused = |info: &str, code: &str| {
        let e = b.ready(info, code).err().expect("refused");
        assert!(e.contains("prod"), "{e}");
    };
    refused("sql run on='shop prod'", "delete from orders");
    refused("bash run on='web prod'", "uptime");
    refused("restart run on='engine prod'", "web-1");
    b.s().environments.write().active = Some("prod".into());
    refused("http run", "DELETE http://127.0.0.1:1/orders/1");
    assert!(b.host.ran.lock().is_empty());
    let log = b.log();
    assert_eq!(log.len(), 4);
    assert!(
        log.iter()
            .all(|r| r.outcome == Outcome::Refused && r.protected)
    );
}

#[test]
fn an_environment_protected_while_the_question_is_open_refuses() {
    let b = bench();
    let (on, code) = ("bash run on='web dev'", "uptime");
    assert!(b.ready(on, code).unwrap().ask.is_some());
    let mut dev = b.s().environments.read().by_id("dev").unwrap().clone();
    dev.protected = true;
    b.s().environments.write().upsert(dev).unwrap();
    assert!(b.ready(on, code).is_err());
}

#[test]
fn a_command_is_always_asked_about_and_takes_no_secret() {
    let b = bench();
    let on = "sh run on='web dev'";
    let r = b.ready(on, "echo {{table}}").unwrap();
    assert_eq!(r.ask.as_deref(), Some("echo orders"));
    assert_eq!(b.run(on, "echo {{table}}").unwrap().text, "ran echo orders");
    assert!(b.run(on, "false").unwrap().failed);
    assert!(b.ready(on, "mysql -p{{login}}").is_err());
    assert_eq!(*b.host.ran.lock(), ["echo orders", "false"]);
    let log = b.log();
    assert_eq!(log[0].target, "echo");
    assert_eq!(log[1].outcome, Outcome::Failed);
}

#[test]
fn a_step_names_one_connection_of_its_own_kind() {
    let b = bench();
    for (info, code) in [
        ("sql run", "select 1"),
        ("sql run on=nothing", "select 1"),
        ("sql run on='web dev'", "select 1"),
        ("rust run on='shop dev'", "fn main() {}"),
        ("http run on='shop dev'", "GET http://127.0.0.1/"),
        ("sql run on='shop dev'", "  "),
        ("restart run on='engine dev'", "--help"),
    ] {
        assert!(b.ready(info, code).is_err(), "{info}");
    }
    let mut twin = b.s().connections.read().by_id("db-dev").unwrap().clone();
    twin.id = "db-twin".into();
    b.s().connections.write().upsert(twin).unwrap();
    assert!(b.ready("sql run on='shop dev'", "select 1").is_err());
}

/// The server sends the secret back: it is in the request, and not in what
/// is asked, answered, logged or on disk.
#[test]
fn a_request_with_a_secret_asks_and_shows_none_of_it() {
    let b = bench();
    b.s().environments.write().active = Some("dev".into());
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let mut heads = Vec::new();
        for _ in 0..3 {
            let (mut c, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let n = c.read(&mut buf).unwrap();
            let head = String::from_utf8_lossy(&buf[..n]).into_owned();
            let body = format!("{{\"you\":\"{SECRET}\"}}");
            write!(
                c,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
            heads.push(head);
        }
        heads
    });
    let at = format!("http://127.0.0.1:{port}/{{{{table}}}}");
    assert!(b.ready("http run", &at).unwrap().ask.is_none());
    let plain = b.run("http run", &at).unwrap();
    assert_eq!(plain.summary, "200 OK");
    assert!(!plain.text.contains(SECRET));
    let with = format!("GET {at}\nAuthorization: Bearer {{{{login}}}}");
    let asked = b.ready("http run", &with).unwrap().ask.expect("asked");
    assert!(
        asked.contains("/orders") && !asked.contains(SECRET),
        "{asked}"
    );
    assert!(!b.run("http run", &with).unwrap().text.contains(SECRET));
    let body = b.ready("http run", &format!("GET {at}\n\n{{{{login}}}}"));
    let asked = body.unwrap().ask.expect("a secret in the body");
    assert!(!asked.contains(SECRET), "{asked}");
    let post = format!("POST {at}?k={{{{login}}}}\n\n{{\"n\": 1}}");
    assert!(b.ready("http run", &post).unwrap().ask.is_some());
    b.run("http run", &post).unwrap();
    let heads = server.join().unwrap();
    assert!(heads[0].starts_with("GET /orders"));
    assert!(heads[1].contains(SECRET));
    let log = b.log();
    assert_eq!(log.len(), 1);
    assert_eq!(
        (log[0].verb.as_str(), log[0].target.as_str()),
        ("post", "127.0.0.1/orders")
    );
    assert!(!holds(b.tmp.path(), SECRET), "a secret is on disk");
}
