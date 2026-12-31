//! Dead letters sent back to the queue they came from (FEAT-0245):
//! RabbitMQ only, as no other broker says where a message died
//! (docs/tools/queue.md, addendum of 2026-12-30).
//!
//! The order is what keeps a message: read the head and leave it, send a
//! copy, and take the head off only once the broker says the copy was
//! routed. Whatever breaks, the message is in one of the two queues.

use base64::Engine;
use serde_json::{Value, json};

use crate::driver::{Destination, Message, Progress, Result};
use crate::rabbitmq::{LEAVE, Rabbit, seg, vhost_of};

/// The most messages sent back in one go.
pub const MOST: usize = 1_000;

/// A message larger than this is not sent back: the answer it is read
/// from is held in memory whole.
const MOST_BYTES: usize = 16 * 1024 * 1024;

/// A quorum queue is held in memory whole while it is sent back, so one
/// with more bytes than this is not.
const MOST_WHOLE: u64 = 64 * 1024 * 1024;

/// Where a message died and why.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Origin {
    pub queue: String,
    pub reason: String,
}

/// What a run did.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Sent {
    pub count: usize,
    /// Why it ended before the number asked for, when it did.
    pub stopped: Option<String>,
    /// A message in no queue any more, which only the tab still has. Never
    /// part of `stopped`: that text goes to the logs.
    pub held: Option<Message>,
}

/// Why one message ended the run.
struct Stop {
    why: String,
    held: Option<Box<Message>>,
}

impl From<String> for Stop {
    fn from(why: String) -> Stop {
        Stop { why, held: None }
    }
}

/// The latest death an `x-death` header tells of; it is the first there.
fn origin_of(deaths: &Value) -> Option<Origin> {
    let d = deaths.as_array()?.first()?;
    let text = |k: &str| d.get(k).and_then(Value::as_str).unwrap_or_default();
    (!text("queue").is_empty()).then(|| Origin {
        queue: text("queue").to_string(),
        reason: text("reason").to_string(),
    })
}

/// Where a peeked message came from.
pub fn origin(m: &Message) -> Option<Origin> {
    let (_, deaths) = m.headers.iter().find(|(k, _)| k == "x-death")?;
    origin_of(&serde_json::from_str(deaths).ok()?)
}

/// How many of the messages came from where, the most first; `None` is
/// those that do not say.
pub fn origins(messages: &[Message]) -> Vec<(Option<Origin>, usize)> {
    let mut found = std::collections::BTreeMap::<_, usize>::new();
    for m in messages {
        *found.entry(origin(m)).or_default() += 1;
    }
    let mut out: Vec<_> = found.into_iter().collect();
    out.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    out
}

/// The headers a quorum queue counts its deliveries and reads in.
const COUNTS: [&str; 2] = ["x-delivery-count", "x-acquired-count"];

/// The properties of the copy: as they were, types and all, without what
/// the broker wrote about the death and without `CC` and `BCC`, which
/// would send it to more queues than the one.
fn fresh(properties: &Value) -> Value {
    let mut p = properties.clone();
    // A message with no properties at all has an empty list here.
    if !p.is_object() {
        return json!({});
    }
    if let Some(h) = p.get_mut("headers").and_then(Value::as_object_mut) {
        h.retain(|k, _| {
            !(k == "x-death"
                || k.starts_with("x-first-death-")
                || k.starts_with("x-last-death-")
                || COUNTS.contains(&k.as_str())
                || k == "CC"
                || k == "BCC")
        });
    }
    p
}

/// Whether two answers are of one message: everything but what reading it
/// changes.
fn same(a: &Value, b: &Value) -> bool {
    let bare = |m: &Value| {
        let mut p = m.get("properties").cloned().unwrap_or_default();
        if let Some(h) = p.get_mut("headers").and_then(Value::as_object_mut) {
            h.retain(|k, _| !COUNTS.contains(&k.as_str()));
        }
        p
    };
    ["payload", "payload_encoding", "exchange", "routing_key"]
        .iter()
        .all(|k| a.get(k) == b.get(k))
        && bare(a) == bare(b)
}

/// The head of the queue: left there, or taken off it.
async fn head(r: &Rabbit, from: &Destination, take: bool) -> Result<Option<Value>> {
    Ok(read(r, from, 1, take).await?.into_iter().next())
}

/// Up to `count` messages from the head on: left there, or taken.
async fn read(r: &Rabbit, from: &Destination, count: usize, take: bool) -> Result<Vec<Value>> {
    let body = json!({
        "count": count,
        "ackmode": if take { "ack_requeue_false" } else { LEAVE },
        "encoding": "auto",
        "truncate": MOST_BYTES,
    });
    let path = format!("{}/get", Rabbit::queue_path(from));
    let got = r
        .send(r.request(reqwest::Method::POST, &path).json(&body))
        .await?;
    Ok(match got {
        Value::Array(all) => all,
        _ => Vec::new(),
    })
}

/// Every message of a quorum queue, in order. Such a queue puts what was
/// read at its end, so the head is only known after a read of the whole
/// queue, which leaves the order as it was. It is read twice to see that.
async fn whole_queue(r: &Rabbit, from: &Destination, queue: &Value) -> Result<Vec<Value>> {
    let no = |why: &str| Err(format!("“{}” {why}; nothing was sent", from.name));
    if queue.get("message_bytes_ready").and_then(Value::as_u64) > Some(MOST_WHOLE) {
        return no("is a quorum queue of more than 64 MB, too much to read in one go");
    }
    let all = read(r, from, MOST, false).await?;
    if all
        .last()
        .is_some_and(|m| m.get("message_count").and_then(Value::as_u64) != Some(0))
    {
        return no("is a quorum queue of more than 1,000 messages, too many to read in one go");
    }
    let again = read(r, from, MOST, false).await?;
    if all.len() != again.len() || !all.iter().zip(&again).all(|(a, b)| same(a, b)) {
        return no("changed while it was read");
    }
    Ok(all)
}

/// Whether the payload is all there, and not cut at the bound above.
fn whole(m: &Value) -> bool {
    let text = m.get("payload").and_then(Value::as_str).unwrap_or_default();
    let len = if m.get("payload_encoding").and_then(Value::as_str) == Some("base64") {
        base64::engine::general_purpose::STANDARD
            .decode(text)
            .map(|b| b.len())
            .unwrap_or(0)
    } else {
        text.len()
    };
    m.get("payload_bytes").and_then(Value::as_u64) == Some(len as u64)
}

/// Put a copy of `m` on `queue`, and hear from the broker that it is
/// there.
async fn put(r: &Rabbit, vhost: &str, queue: &str, m: &Value, properties: Value) -> Result<()> {
    let body = json!({
        "properties": properties,
        "routing_key": queue,
        "payload": m.get("payload"),
        "payload_encoding": m.get("payload_encoding"),
    });
    let path = format!("/api/exchanges/{}/amq.default/publish", seg(vhost));
    let said = r
        .send(r.request(reqwest::Method::POST, &path).json(&body))
        .await?;
    if said.get("routed").and_then(Value::as_bool) == Some(true) {
        Ok(())
    } else {
        Err(format!("there is no queue “{queue}” to take it"))
    }
}

/// Send up to `count` messages of `from` back: each to the queue it died
/// in, or all to `to` when that is given.
pub async fn send_back(
    r: &Rabbit,
    from: &Destination,
    to: &str,
    count: usize,
    progress: &Progress,
) -> Result<Sent> {
    if count == 0 || count > MOST {
        return Err(format!(
            "1 to {MOST} messages are sent back in one go; {count} was asked for"
        ));
    }
    if to == from.name {
        return Err("the messages are in that queue already".into());
    }
    let queue = r.get(&Rabbit::queue_path(from)).await?;
    r.may_read(&from.name, &queue)?;
    if queue.get("consumers").and_then(Value::as_u64) != Some(0) {
        return Err(format!(
            "“{}” has a consumer, which may take a message while it is being sent back; stop it first",
            from.name
        ));
    }
    // Reading must leave the head where it was, or the one taken below is
    // not the one that was sent.
    let quorum = queue.get("type").and_then(Value::as_str) == Some("quorum");
    let (first, mut rest) = if quorum {
        let mut all = whole_queue(r, from, &queue).await?.into_iter();
        (all.next(), Some(all))
    } else {
        (head(r, from, false).await?, None)
    };
    let Some(mut next) = first else {
        return Ok(Sent::default());
    };
    if !quorum {
        match head(r, from, false).await? {
            Some(again) if same(&next, &again) => {}
            _ => {
                return Err(format!(
                    "“{}” gives another message each time it is read, so its messages cannot be sent back safely; nothing was sent",
                    from.name
                ));
            }
        }
    }
    let vhost = vhost_of(from);
    let mut sent = Sent::default();
    while sent.count < count && !progress.cancelled() {
        match one(r, from, vhost, to, &next).await {
            Ok(()) => {
                sent.count += 1;
                progress.step();
            }
            Err(e) => {
                sent.stopped = Some(e.why);
                sent.held = e.held.map(|m| *m);
                break;
            }
        }
        if sent.count == count {
            break;
        }
        let after = match &mut rest {
            Some(all) => Ok(all.next()),
            None => head(r, from, false).await,
        };
        match after {
            Ok(Some(m)) => next = m,
            Ok(None) => break,
            Err(e) => {
                sent.stopped = Some(e);
                break;
            }
        }
    }
    Ok(sent)
}

/// Send one message, the head of the queue, and take it off.
async fn one(
    r: &Rabbit,
    from: &Destination,
    vhost: &str,
    to: &str,
    m: &Value,
) -> std::result::Result<(), Stop> {
    let left = |why: String| format!("{why}. The message is still in “{}”", from.name);
    let target = |m: &Value| -> Result<String> {
        if !to.is_empty() {
            return Ok(to.to_string());
        }
        match m.pointer("/properties/headers/x-death").and_then(origin_of) {
            Some(o) if o.queue != from.name => Ok(o.queue),
            Some(_) => Err("the next message died in this queue itself".into()),
            None => Err("the next message does not say where it came from".into()),
        }
    };
    let properties = |m: &Value| fresh(m.get("properties").unwrap_or(&Value::Null));
    if !whole(m) {
        return Err(left("the next message is over 16 MB".into()).into());
    }
    let queue = target(m).map_err(left)?;
    put(r, vhost, &queue, m, properties(m))
        .await
        .map_err(left)?;
    let twice = format!(
        "a message was sent to “{queue}” and may still be in “{}” too",
        from.name
    );
    let taken = match head(r, from, true).await {
        Ok(Some(t)) => t,
        // Another reader has taken it: it is where it was sent.
        Ok(None) => return Ok(()),
        Err(e) => return Err(format!("{e}: {twice}").into()),
    };
    if same(m, &taken) {
        return Ok(());
    }
    // Another reader moved the head, and the one in hand is in no queue.
    // Send it where it belongs, else put it back as it was.
    let sent_on = match target(&taken) {
        Ok(q) if whole(&taken) => put(r, vhost, &q, &taken, properties(&taken)).await,
        Ok(_) => Err(String::new()),
        Err(e) => Err(e),
    };
    if sent_on.is_err() {
        let as_it_was = taken.get("properties").cloned().unwrap_or(json!({}));
        let back = if whole(&taken) {
            put(r, vhost, &from.name, &taken, as_it_was).await
        } else {
            Err("a message is over 16 MB".into())
        };
        if let Err(e) = back {
            return Err(Stop {
                why: format!(
                    "{e}: another program is reading “{}”, and one message of it could not be put back. It is shown under Messages: save it before anything else",
                    from.name
                ),
                held: crate::rabbitmq::message_of(0, &taken).ok().map(Box::new),
            });
        }
    }
    Err(format!("another program is reading “{}”; {twice}", from.name).into())
}

#[cfg(test)]
#[path = "dead_tests.rs"]
mod tests;
