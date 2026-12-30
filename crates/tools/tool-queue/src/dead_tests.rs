use std::collections::BTreeMap;
use std::sync::Arc;

use parking_lot::Mutex;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::*;
use crate::driver::Driver;
use crate::profile::{Auth, ConnectConfig};

/// A broker behind the management API's own paths: queues of messages as
/// its `get` answers them.
#[derive(Default)]
struct Broker {
    queues: BTreeMap<String, Vec<Value>>,
    consumers: u64,
    /// A read message goes to the end of its queue.
    turns: bool,
    /// Answer this publish, counted from one, with a 500.
    fail_publish: Option<usize>,
    published: usize,
    /// Another program takes the head of `dead` after so many publishes.
    raced_at: Option<usize>,
    /// Requests that change a queue.
    writes: usize,
    /// What the overview says; empty is no version.
    version: &'static str,
    /// The queues are quorum queues, with this delivery limit when set.
    quorum: Option<Option<u64>>,
}

impl Broker {
    fn answer(&mut self, path: &str, body: &Value) -> (u16, Value) {
        if path == "/api/overview" {
            return (
                200,
                json!({"product_name": "RabbitMQ", "rabbitmq_version": self.version}),
            );
        }
        if let Some(name) = path
            .strip_prefix("/api/queues/%2F/")
            .and_then(|p| p.strip_suffix("/get"))
        {
            let take = body["ackmode"] == "ack_requeue_false";
            let turns = self.turns;
            let q = self.queues.get_mut(name).expect("a queue that is there");
            if q.is_empty() {
                return (200, json!([]));
            }
            if let (Some(limit), false) = (self.quorum, take) {
                // What was read goes to the end, in the order it had.
                let n = q.len().min(body["count"].as_u64().unwrap() as usize);
                let left = q.len() - n;
                let mut read: Vec<Value> = q.drain(..n).collect();
                let mut said = read.clone();
                for (i, m) in said.iter_mut().enumerate() {
                    m["message_count"] = json!(left + n - 1 - i);
                }
                // Before 4.3 each read is a delivery that failed; since
                // then only a reject is.
                let failed = body["ackmode"] == "reject_requeue_true" || self.version < "4.3";
                read.retain_mut(|m| {
                    let h = &mut m["properties"]["headers"];
                    let more = |v: &Value| json!(v.as_u64().unwrap_or(0) + 1);
                    if self.version >= "4.3" {
                        h["x-acquired-count"] = more(&h["x-acquired-count"]);
                    }
                    if failed {
                        h["x-delivery-count"] = more(&h["x-delivery-count"]);
                    }
                    !limit.is_some_and(|l| h["x-delivery-count"].as_u64() > Some(l))
                });
                q.extend(read);
                return (200, json!(said));
            }
            let m = q[0].clone();
            if take {
                q.remove(0);
                self.writes += 1;
            } else if turns {
                q.rotate_left(1);
            }
            return (200, json!([m]));
        }
        if path.starts_with("/api/queues/") {
            let mut q = json!({"consumers": self.consumers, "arguments": {}});
            if let Some(limit) = self.quorum {
                q["type"] = json!("quorum");
                if let Some(l) = limit {
                    q["arguments"]["x-delivery-limit"] = json!(l);
                }
            }
            return (200, q);
        }
        assert_eq!(path, "/api/exchanges/%2F/amq.default/publish");
        self.published += 1;
        if self.fail_publish == Some(self.published) {
            return (500, json!({"reason": "the disk is full"}));
        }
        let key = body["routing_key"].as_str().unwrap();
        let routed = if let Some(q) = self.queues.get_mut(key) {
            let payload = body["payload"].as_str().unwrap();
            let bytes = if body["payload_encoding"] == "base64" {
                base64::engine::general_purpose::STANDARD
                    .decode(payload)
                    .unwrap()
                    .len()
            } else {
                payload.len()
            };
            q.push(json!({
                "payload": payload, "payload_bytes": bytes,
                "payload_encoding": body["payload_encoding"],
                "exchange": "", "routing_key": key,
                "properties": body["properties"],
            }));
            self.writes += 1;
            true
        } else {
            false
        };
        if self.raced_at == Some(self.published) {
            self.queues.get_mut("dead").unwrap().remove(0);
        }
        (200, json!({"routed": routed}))
    }

    /// The payloads of a queue, in order.
    fn has(&self, queue: &str) -> Vec<&str> {
        self.queues[queue]
            .iter()
            .map(|m| m["payload"].as_str().unwrap())
            .collect()
    }
}

/// A dead letter of `queue`; no queue is a message that does not say.
fn letter(payload: &str, queue: Option<&str>) -> Value {
    let mut headers = json!({"tries": 3, "x-delivery-count": 1, "CC": ["audit"]});
    if let Some(q) = queue {
        headers["x-death"] = json!([
            {"queue": q, "reason": "rejected", "count": 1},
            {"queue": "older", "reason": "expired", "count": 1},
        ]);
        headers["x-first-death-queue"] = json!("older");
        headers["x-last-death-queue"] = json!(q);
    }
    json!({
        "payload": payload, "payload_bytes": payload.len(), "payload_encoding": "string",
        "exchange": "dlx", "routing_key": "k",
        "properties": {"content_type": "application/json", "priority": 4, "headers": headers},
    })
}

async fn serve(broker: Arc<Mutex<Broker>>) -> String {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((mut c, _)) = l.accept().await {
            let mut got = Vec::new();
            let (head, body) = loop {
                let mut b = [0u8; 4096];
                let n = c.read(&mut b).await.unwrap();
                got.extend_from_slice(&b[..n]);
                let Some(at) = got.windows(4).position(|w| w == b"\r\n\r\n") else {
                    assert!(n > 0);
                    continue;
                };
                let head = String::from_utf8(got[..at].to_vec()).unwrap();
                let len: usize = head
                    .lines()
                    .find_map(|l| {
                        l.to_lowercase()
                            .strip_prefix("content-length: ")?
                            .parse()
                            .ok()
                    })
                    .unwrap_or(0);
                if got.len() >= at + 4 + len {
                    break (head, got[at + 4..].to_vec());
                }
            };
            let path = head.split(' ').nth(1).unwrap();
            let body = serde_json::from_slice(&body).unwrap_or_default();
            let (code, said) = broker.lock().answer(path, &body);
            let said = said.to_string();
            let out = format!(
                "HTTP/1.1 {code} X\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{said}",
                said.len()
            );
            c.write_all(out.as_bytes()).await.unwrap();
        }
    });
    base
}

/// `dead` holding `letters`, beside empty `orders` and `mails`.
fn broker(letters: Vec<Value>) -> Broker {
    Broker {
        queues: [
            ("dead".to_string(), letters),
            ("orders".to_string(), Vec::new()),
            ("mails".to_string(), Vec::new()),
        ]
        .into(),
        ..Default::default()
    }
}

async fn session(base: String, read_only: bool) -> Box<dyn Driver> {
    crate::driver::connect(&ConnectConfig {
        kind: "rabbitmq".into(),
        address: base,
        tls: false,
        auth: Auth::None,
        vhost: String::new(),
        sasl: String::new(),
        db: 0,
        client_id: String::new(),
        protocol: String::new(),
        read_only,
        timeout: std::time::Duration::from_secs(5),
        mqtt_window: std::time::Duration::from_secs(1),
    })
    .await
    .unwrap()
}

fn dead() -> Destination {
    Destination {
        name: "dead".into(),
        scope: "/".into(),
        ..Default::default()
    }
}

/// Run it against `b`; what it said, and what the broker has afterwards.
fn run(b: Broker, to: &str, count: usize) -> (Result<Sent>, Broker) {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let b = Arc::new(Mutex::new(b));
    let said = rt.block_on(async {
        let base = serve(b.clone()).await;
        let mut d = session(base, false).await;
        d.send_back(&dead(), to, count, &Progress::default()).await
    });
    drop(rt);
    let b = Arc::into_inner(b).expect("the server is gone").into_inner();
    (said, b)
}

#[test]
fn each_goes_to_the_queue_it_died_in_as_it_was() {
    let mut raw = letter("", Some("mails"));
    raw["payload"] = json!("/wA=");
    raw["payload_encoding"] = json!("base64");
    raw["payload_bytes"] = json!(2);
    let (said, b) = run(
        broker(vec![
            letter("1", Some("orders")),
            raw,
            letter("3", Some("orders")),
        ]),
        "",
        10,
    );
    let said = said.unwrap();
    assert_eq!((said.count, said.stopped), (3, None));
    assert_eq!(b.has("orders"), ["1", "3"]);
    assert_eq!(b.has("mails"), ["/wA="]);
    assert!(b.has("dead").is_empty());
    // Types and all, without the death and without more receivers.
    assert_eq!(
        b.queues["orders"][0]["properties"],
        json!({"content_type": "application/json", "priority": 4, "headers": {"tries": 3}})
    );
}

#[test]
fn a_message_is_never_lost_when_the_publish_fails() {
    let letters = || {
        vec![
            letter("1", Some("orders")),
            letter("2", Some("orders")),
            letter("3", Some("orders")),
        ]
    };
    // The broker refuses the second copy.
    let mut b = broker(letters());
    b.fail_publish = Some(2);
    let (said, b) = run(b, "", 3);
    let said = said.unwrap();
    assert_eq!(said.count, 1);
    let why = said.stopped.unwrap();
    assert!(
        why.contains("the disk is full") && why.contains("still in “dead”"),
        "{why}"
    );
    assert_eq!(
        (b.has("orders"), b.has("dead")),
        (vec!["1"], vec!["2", "3"])
    );
    // The queue it came from is gone.
    let mut b = broker(letters());
    b.queues.remove("orders");
    let (said, b) = run(b, "", 3);
    assert!(said.unwrap().stopped.unwrap().contains("orders"));
    assert_eq!(b.has("dead"), ["1", "2", "3"]);
}

#[test]
fn one_that_does_not_say_where_from_waits_for_a_queue_to_be_chosen() {
    let letters = || vec![letter("1", Some("orders")), letter("2", None)];
    let (said, b) = run(broker(letters()), "", 2);
    let said = said.unwrap();
    assert_eq!(said.count, 1);
    assert!(said.stopped.is_some());
    assert_eq!(b.has("dead"), ["2"]);
    let (said, b) = run(broker(letters()), "mails", 2);
    assert_eq!(said.unwrap().count, 2);
    assert_eq!(b.has("mails"), ["1", "2"]);
    // Never round in a circle.
    let (said, b) = run(broker(vec![letter("1", Some("dead"))]), "", 1);
    assert_eq!(said.unwrap().count, 0);
    assert_eq!((b.has("dead"), b.writes), (vec!["1"], 0));
}

#[test]
fn nothing_is_sent_where_the_head_cannot_be_trusted() {
    let letters = || vec![letter("1", Some("orders")), letter("2", Some("orders"))];
    let mut b = broker(letters());
    b.consumers = 1;
    let (said, b) = run(b, "", 2);
    assert!(said.unwrap_err().contains("consumer"));
    assert_eq!(b.writes, 0);
    let mut b = broker(letters());
    b.turns = true;
    let (said, b) = run(b, "", 2);
    assert!(said.unwrap_err().contains("nothing was sent"));
    assert_eq!(b.writes, 0);
}

/// Peek the queue `times` over; the last answer, and the broker after.
fn peeked(b: Broker, times: usize) -> (Result<Vec<Message>>, Broker) {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let b = Arc::new(Mutex::new(b));
    let said = rt.block_on(async {
        let mut d = session(serve(b.clone()).await, false).await;
        let one = crate::driver::PeekRequest {
            count: 1,
            ..Default::default()
        };
        let mut last = Ok(Vec::new());
        for _ in 0..times {
            last = d.peek(&dead(), &one).await;
        }
        last
    });
    drop(rt);
    let b = Arc::into_inner(b).expect("the server is gone").into_inner();
    (said, b)
}

fn quorum(version: &'static str, limit: Option<u64>) -> Broker {
    Broker {
        version,
        quorum: Some(limit),
        ..broker(vec![
            letter("1", Some("orders")),
            letter("2", Some("mails")),
        ])
    }
}

/// BUG-0228: a quorum queue drops a message whose deliveries failed more
/// often than its limit, and a peek was such a delivery.
#[test]
fn peeking_never_uses_a_quorum_queues_message_up() {
    let (said, b) = peeked(quorum("4.4.0", Some(3)), 12);
    assert_eq!(said.unwrap().len(), 1);
    assert_eq!(b.has("dead"), ["1", "2"]);
    // Before 4.3 every way to read counts, so it is not read at all.
    for (version, limit) in [("3.13.7", Some(3)), ("4.2.1", Some(3)), ("4.0.1", None)] {
        let (said, b) = peeked(quorum(version, limit), 12);
        let e = said.unwrap_err();
        assert!(e.contains("delivery limit"), "{version}: {e}");
        assert_eq!(b.has("dead"), ["1", "2"], "{version}");
        let (said, b) = run(quorum(version, limit), "", 2);
        assert!(said.unwrap_err().contains("delivery limit"), "{version}");
        assert_eq!((b.has("dead"), b.writes), (vec!["1", "2"], 0));
    }
    // RabbitMQ 3 has no limit unless one is set.
    let (said, b) = peeked(quorum("3.13.7", None), 12);
    assert_eq!(said.unwrap().len(), 1);
    assert_eq!(b.has("dead"), ["1", "2"]);
}

/// BUG-0229: a quorum queue puts a message that was read at its end, and
/// RabbitMQ 4.3 and later count the reads in a header.
#[test]
fn a_quorum_queue_is_read_whole_and_sent_back() {
    let (said, b) = run(quorum("4.4.0", Some(3)), "", 1);
    assert_eq!(said.unwrap().count, 1);
    assert_eq!((b.has("orders"), b.has("dead")), (vec!["1"], vec!["2"]));
    // The copy cannot be sent: the message stays.
    let mut refused = quorum("4.4.0", Some(3));
    refused.fail_publish = Some(2);
    let (said, b) = run(refused, "", 2);
    let said = said.unwrap();
    assert_eq!(said.count, 1);
    assert!(said.stopped.unwrap().contains("still in “dead”"));
    assert_eq!((b.has("orders"), b.has("dead")), (vec!["1"], vec!["2"]));
    // More than is held in one go is not begun.
    let mut long = quorum("4.4.0", Some(3));
    *long.queues.get_mut("dead").unwrap() = vec![letter("x", Some("orders")); MOST + 1];
    let (said, b) = run(long, "", 1);
    assert!(said.unwrap_err().contains("nothing was sent"));
    assert_eq!((b.has("dead").len(), b.writes), (MOST + 1, 0));

    let (said, b) = run(quorum("4.4.0", Some(3)), "", 2);
    let said = said.unwrap();
    assert_eq!((said.count, said.stopped), (2, None));
    assert_eq!((b.has("orders"), b.has("mails")), (vec!["1"], vec!["2"]));
    assert!(b.has("dead").is_empty());
    assert_eq!(
        b.queues["orders"][0]["properties"]["headers"],
        json!({"tries": 3})
    );
}

#[test]
fn a_head_another_reader_moved_is_sent_on_and_ends_the_run() {
    let mut b = broker(vec![
        letter("1", Some("orders")),
        letter("2", Some("mails")),
        letter("3", Some("orders")),
    ]);
    b.raced_at = Some(1);
    let (said, b) = run(b, "", 3);
    let said = said.unwrap();
    assert!(said.stopped.unwrap().contains("another program"));
    assert_eq!(
        (b.has("orders"), b.has("mails"), b.has("dead")),
        (vec!["1"], vec!["2"], vec!["3"])
    );
    // It cannot be sent on, so it is put back with where it came from.
    let mut b = broker(vec![letter("1", Some("orders")), letter("2", Some("gone"))]);
    b.raced_at = Some(1);
    let (said, b) = run(b, "", 2);
    assert_eq!(said.unwrap().held, None);
    assert_eq!(b.has("dead"), ["2"]);
    assert_eq!(
        b.queues["dead"][0]["properties"]["headers"]["x-death"][0]["queue"],
        "gone"
    );
}

#[test]
fn the_number_asked_for_and_the_stop_button_bound_the_run() {
    let letters = || {
        (0..4)
            .map(|_| letter("x", Some("orders")))
            .collect::<Vec<_>>()
    };
    let (said, b) = run(broker(letters()), "", 2);
    assert_eq!(said.unwrap().count, 2);
    assert_eq!((b.has("orders").len(), b.has("dead").len()), (2, 2));
    assert!(run(broker(letters()), "", 0).0.is_err());
    assert!(run(broker(letters()), "", MOST + 1).0.is_err());
    assert!(run(broker(letters()), "dead", 1).0.is_err());

    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let b = Arc::new(Mutex::new(broker(letters())));
        let base = serve(b.clone()).await;
        let stop = Progress::default();
        stop.cancel
            .store(true, std::sync::atomic::Ordering::Relaxed);
        let mut d = session(base.clone(), false).await;
        assert_eq!(
            d.send_back(&dead(), "", 4, &stop).await.unwrap(),
            Sent::default()
        );
        // And a protected session does not get as far as asking.
        let mut d = session(base, true).await;
        let e = d
            .send_back(&dead(), "", 4, &Progress::default())
            .await
            .unwrap_err();
        assert!(e.contains("read-only"), "{e}");
        assert_eq!(b.lock().writes, 0);
    });
}

#[test]
fn the_preview_counts_the_messages_by_where_they_died() {
    let m = |v: &Value| crate::rabbitmq::message_of(0, v).unwrap();
    let list = [
        m(&letter("1", Some("orders"))),
        m(&letter("2", None)),
        m(&letter("3", Some("orders"))),
    ];
    let found = origins(&list);
    assert_eq!(found.len(), 2);
    assert_eq!(found[0].1, 2);
    let o = found[0].0.as_ref().unwrap();
    assert_eq!(
        (o.queue.as_str(), o.reason.as_str()),
        ("orders", "rejected")
    );
    assert_eq!(found[1], (None, 1));
}
