//! CouchDB's replications (FEAT-0214, nosql.md, *CouchDB replication*): the
//! scheduler's answer as rows, and the document a new one is. No I/O here.
//!
//! The document holds passwords in plain text, since that is how CouchDB
//! takes them. It is built when it is sent and never logged, shown or kept.

use serde_json::{Value, json};

use crate::store::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Initializing,
    Running,
    Pending,
    Crashing,
    Completed,
    Failed,
    Error,
    Unknown,
}

impl State {
    fn read(text: &str) -> State {
        match text {
            "initializing" => State::Initializing,
            "running" => State::Running,
            "pending" => State::Pending,
            "crashing" => State::Crashing,
            "completed" => State::Completed,
            "failed" => State::Failed,
            "error" => State::Error,
            _ => State::Unknown,
        }
    }

    /// The server tries no more; what is left is the record.
    pub fn ended(self) -> bool {
        matches!(self, State::Completed | State::Failed)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Replication {
    pub doc_id: String,
    pub state: State,
    pub source: String,
    pub target: String,
    /// `None` when the scheduler does not say, which is of a failed one.
    pub continuous: Option<bool>,
    pub written: Option<u64>,
    pub refused: u64,
    /// The server's reason, for one that failed or keeps trying.
    pub why: Option<String>,
    pub updated: String,
}

/// The rows of `_scheduler/docs`, the last changed first.
pub fn rows(answer: &Value) -> Vec<Replication> {
    let mut out: Vec<Replication> = answer
        .get("docs")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(row)
        .collect();
    out.sort_by(|a, b| b.updated.cmp(&a.updated).then(a.doc_id.cmp(&b.doc_id)));
    out
}

fn row(d: &Value) -> Option<Replication> {
    let text = |k: &str| d.get(k).and_then(Value::as_str).unwrap_or_default();
    let info = |k: &str| d.pointer(&format!("/info/{k}")).and_then(Value::as_u64);
    let state = State::read(text("state"));
    Some(Replication {
        doc_id: d.get("doc_id")?.as_str()?.to_string(),
        state,
        source: without_login(text("source")),
        target: without_login(text("target")),
        // The job's id says it: `…+continuous+create_target`.
        continuous: d
            .get("id")
            .and_then(Value::as_str)
            .map(|id| id.contains("+continuous"))
            // An ended one has no job; only a one-shot one completes.
            .or((state == State::Completed).then_some(false)),
        written: info("docs_written"),
        refused: info("doc_write_failures").unwrap_or(0),
        why: d
            .pointer("/info/error")
            .and_then(Value::as_str)
            .map(without_login),
        updated: text("last_updated").to_string(),
    })
}

/// `scheme://user:password@host` without its login, wherever it stands in
/// the text. CouchDB takes it out by itself; an old one may not.
pub(crate) fn without_login(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("://") {
        let (head, tail) = rest.split_at(at + 3);
        out.push_str(head);
        let end = tail
            .find(|c: char| c == '/' || c.is_whitespace())
            .unwrap_or(tail.len());
        let host = tail[..end].rfind('@').map_or(0, |i| i + 1);
        out.push_str(&tail[host..end]);
        rest = &tail[end..];
    }
    out.push_str(rest);
    out
}

/// One side of a new replication. No `Debug`: it holds a password.
#[derive(Clone, Default)]
pub struct Side {
    /// The server's address as the replicating server reaches it.
    pub address: String,
    pub database: String,
    pub user: String,
    pub password: String,
}

impl Side {
    /// The database's whole address, or what is wrong with it.
    fn url(&self) -> Result<String> {
        let base = self.address.trim().trim_end_matches('/');
        let rest = base
            .strip_prefix("http://")
            .or_else(|| base.strip_prefix("https://"))
            .ok_or_else(|| Error::msg("an address starts with http:// or https://"))?;
        if rest.contains('@') {
            return Err(Error::msg(
                "an address holds no user or password here; save them in a connection",
            ));
        }
        if rest.is_empty() || self.database.trim().is_empty() {
            return Err(Error::msg("a side needs an address and a database"));
        }
        Ok(format!(
            "{base}/{}",
            crate::couch::encode_id(self.database.trim())
        ))
    }

    fn json(&self) -> Result<Value> {
        let url = self.url()?;
        Ok(if self.user.is_empty() {
            json!({ "url": url })
        } else {
            json!({ "url": url, "auth": {"basic": {
                "username": self.user, "password": self.password }}})
        })
    }
}

/// The `_replicator` document of a new replication.
pub fn document(source: &Side, target: &Side, continuous: bool, create: bool) -> Result<Value> {
    if source.url()? == target.url()? {
        return Err(Error::msg(
            "the source and the target are the same database",
        ));
    }
    Ok(json!({
        "source": source.json()?,
        "target": target.json()?,
        "continuous": continuous,
        "create_target": create,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// CouchDB 3.5's own answer, 2026-12-27, shortened.
    fn answer() -> Value {
        json!({"total_rows": 3, "offset": 0, "docs": [
            {"doc_id": "p1", "id": null, "source": "http://db:5984/a/", "target": "http://db:5984/b/",
             "state": "completed", "error_count": 0,
             "info": {"docs_written": 3, "doc_write_failures": 0}, "last_updated": "2026-12-26T20:50:56Z"},
            {"doc_id": "p2", "id": "ff70+continuous+create_target", "source": "http://db:5984/a/",
             "target": "http://db:5984/c/", "state": "running",
             "info": {"docs_written": 3, "doc_write_failures": 2}, "last_updated": "2026-12-26T20:50:53Z"},
            {"doc_id": "p3", "id": "e938", "source": "http://db:5984/a/", "target": "http://db:5984/d/",
             "state": "crashing", "error_count": 1,
             "info": {"error": "unauthorized: unauthorized to access http://u:pw@db:5984/a/"},
             "last_updated": "2026-12-26T20:50:55Z"}
        ]})
    }

    #[test]
    fn the_schedulers_answer_becomes_rows() {
        let r = rows(&answer());
        let ids: Vec<_> = r.iter().map(|x| x.doc_id.as_str()).collect();
        assert_eq!(ids, ["p1", "p3", "p2"], "the last changed first");
        assert_eq!((r[0].state, r[0].written), (State::Completed, Some(3)));
        assert!(r[0].state.ended() && r[0].continuous == Some(false));
        assert_eq!(
            (r[1].state, r[1].continuous),
            (State::Crashing, Some(false))
        );
        assert!(!r[1].state.ended(), "it is tried again");
        assert_eq!((r[2].continuous, r[2].refused), (Some(true), 2));
    }

    #[test]
    fn a_login_in_an_address_is_never_shown() {
        let r = rows(&answer());
        assert_eq!(
            r[1].why.as_deref(),
            Some("unauthorized: unauthorized to access http://db:5984/a/")
        );
        assert_eq!(without_login("https://u:p@h/a@b"), "https://h/a@b");
        assert_eq!(without_login("no address"), "no address");
    }

    fn side(address: &str, database: &str) -> Side {
        Side {
            address: address.into(),
            database: database.into(),
            user: "ada".into(),
            password: "pw".into(),
        }
    }

    #[test]
    fn a_new_one_logs_in_beside_its_address_not_in_it() {
        let d = document(
            &side("http://db:5984/", "a"),
            &side("https://far", "b/c"),
            true,
            true,
        )
        .unwrap();
        assert_eq!(d["source"]["url"], "http://db:5984/a");
        assert_eq!(d["target"]["url"], "https://far/b%2Fc");
        assert_eq!(d["source"]["auth"]["basic"]["username"], "ada");
        assert_eq!(
            (d["continuous"].as_bool(), d["create_target"].as_bool()),
            (Some(true), Some(true))
        );
        let open = Side {
            user: String::new(),
            ..side("http://db", "a")
        };
        let d = document(&open, &side("http://db", "b"), false, false).unwrap();
        assert!(d["source"].get("auth").is_none());
    }

    #[test]
    fn what_cannot_be_a_side_is_refused() {
        let ok = side("http://db:5984", "a");
        for bad in [
            side("db:5984", "b"),
            side("http://u:pw@db", "b"),
            side("http://db", " "),
            side("http://db:5984/", "a"),
        ] {
            assert!(
                document(&ok, &bad, false, false).is_err(),
                "{}",
                bad.address
            );
        }
    }
}
