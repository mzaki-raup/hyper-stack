//! What the providers that read raw sources share: plain GETs and writes
//! that turn a failure into a [`MailError`] without the URL, the last
//! source read (a message, its headers, its parts and its raw text are
//! one source, read once), and the list paged and searched in memory for
//! a server that cannot (§4.1, §4.2).

use std::sync::Arc;

use hs_core::service_http::Http;
use parking_lot::Mutex;
use serde_json::Value;

use super::{ListQuery, Listing, MailError, Result, Summary};

/// The most a server that cannot page is listed to (§4.2, §7).
pub const LOCAL_CAP: usize = 5_000;

/// A request, sent raw: the status and the body.
pub async fn send(http: &Http, method: reqwest::Method, path: &str) -> Result<(u16, Vec<u8>)> {
    let resp = http
        .request(method, path)
        .send()
        .await
        .map_err(|e| MailError::from_transport(&e))?;
    let status = resp.status().as_u16();
    let body = resp
        .bytes()
        .await
        .map_err(|e| MailError::from_transport(&e))?;
    Ok((status, body.to_vec()))
}

/// A write with a JSON body; a 2xx answer is done.
pub async fn write_json(
    http: &Http,
    method: reqwest::Method,
    path: &str,
    body: &Value,
) -> Result<()> {
    let resp = http
        .request(method, path)
        .header("content-type", "application/json")
        .body(body.to_string())
        .send()
        .await
        .map_err(|e| MailError::from_transport(&e))?;
    let status = resp.status().as_u16();
    if (200..300).contains(&status) {
        return Ok(());
    }
    let text = resp.text().await.unwrap_or_default();
    Err(MailError::from_status(status, &text))
}

/// A 2xx answer's bytes, or the failure.
pub async fn bytes(http: &Http, method: reqwest::Method, path: &str) -> Result<Vec<u8>> {
    let (status, body) = send(http, method, path).await?;
    if (200..300).contains(&status) {
        Ok(body)
    } else {
        Err(MailError::from_status(
            status,
            &String::from_utf8_lossy(&body),
        ))
    }
}

/// A 2xx answer as JSON, or the failure; an answer that is not JSON is not
/// the product's.
pub async fn json(http: &Http, path: &str) -> Result<Value> {
    let body = bytes(http, reqwest::Method::GET, path).await?;
    serde_json::from_slice(&body).map_err(|_| MailError::NotAList)
}

/// The last source read, by message id.
#[derive(Default)]
pub struct Source(Mutex<Option<(String, Arc<Vec<u8>>)>>);

impl Source {
    pub fn get(&self, id: &str) -> Option<Arc<Vec<u8>>> {
        self.0
            .lock()
            .as_ref()
            .filter(|(i, _)| i == id)
            .map(|(_, b)| b.clone())
    }

    pub fn put(&self, id: &str, bytes: Vec<u8>) -> Arc<Vec<u8>> {
        let b = Arc::new(bytes);
        *self.0.lock() = Some((id.to_string(), b.clone()));
        b
    }
}

/// Whether a row matches a local search: every word of it in the sender,
/// a recipient or the subject, without case (§4.2).
pub fn matches(s: &Summary, search: &str) -> bool {
    let hay = format!(
        "{} {} {} {}",
        s.from.name,
        s.from.address,
        s.to.iter()
            .map(|a| format!("{} {}", a.name, a.address))
            .collect::<Vec<_>>()
            .join(" "),
        s.subject
    )
    .to_lowercase();
    search
        .split_whitespace()
        .all(|w| hay.contains(&w.to_lowercase()))
}

/// A page of a whole list (newest first), searched and paged here, capped
/// at [`LOCAL_CAP`].
pub fn local_page(mut all: Vec<Summary>, q: &ListQuery) -> Listing {
    let capped = all.len() > LOCAL_CAP;
    all.truncate(LOCAL_CAP);
    let total = all.len() as u64;
    let total_unread = unread_count(&all);
    let search = q.search.trim();
    let found: Vec<Summary> = if search.is_empty() {
        all
    } else {
        all.into_iter().filter(|s| matches(s, search)).collect()
    };
    let matched = found.len() as u64;
    let unread = unread_count(&found);
    let start = usize::try_from(q.start).unwrap_or(usize::MAX);
    let limit = usize::try_from(q.limit.max(1)).unwrap_or(usize::MAX);
    Listing {
        messages: found.into_iter().skip(start).take(limit).collect(),
        start: q.start,
        matched,
        unread,
        total,
        total_unread,
        capped,
        mailbox: q.mailbox.clone(),
    }
}

/// How many rows are unread, where the rows carry a read flag at all.
pub fn unread_count(rows: &[Summary]) -> Option<u64> {
    rows.iter()
        .any(|s| s.read.is_some())
        .then(|| rows.iter().filter(|s| s.read == Some(false)).count() as u64)
}

/// `"Name" <a@b>` or `<a@b> size=384` (MailCatcher's sender keeps the
/// SMTP parameters) into an address.
pub fn address(text: &str) -> super::Address {
    let t = text.trim();
    match (t.find('<'), t.find('>')) {
        (Some(a), Some(b)) if a < b => super::Address {
            name: t[..a].trim().trim_matches('"').to_string(),
            address: t[a + 1..b].trim().to_string(),
        },
        _ => super::Address {
            name: String::new(),
            address: t.split_whitespace().next().unwrap_or("").to_string(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::Address;

    fn row(i: usize) -> Summary {
        Summary {
            id: i.to_string(),
            from: Address {
                name: String::new(),
                address: "noreply@bench.test".into(),
            },
            to: vec![Address {
                name: String::new(),
                address: if i.is_multiple_of(2) {
                    "ada@bench.test"
                } else {
                    "bob@bench.test"
                }
                .into(),
            }],
            subject: format!("Message {i}"),
            ..Default::default()
        }
    }

    /// §4.2: a server that cannot search or page is searched and paged
    /// here, and capped at 5,000 with a note.
    #[test]
    fn a_list_is_searched_and_paged_here_and_capped() {
        let all: Vec<Summary> = (0..10).map(row).collect();
        let q = |start, limit, search: &str| ListQuery {
            start,
            limit,
            search: search.into(),
            mailbox: String::new(),
        };
        let p = local_page(all.clone(), &q(4, 3, ""));
        assert_eq!(
            p.messages.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
            ["4", "5", "6"]
        );
        assert_eq!((p.matched, p.total, p.capped), (10, 10, false));
        let p = local_page(all.clone(), &q(0, 50, "ADA message"));
        assert_eq!(p.matched, 5, "every word, without case");
        let p = local_page(all, &q(0, 50, "nothing-here"));
        assert_eq!(p.matched, 0);
        let many: Vec<Summary> = (0..5_010).map(row).collect();
        let p = local_page(many, &q(0, 50, ""));
        assert_eq!((p.total, p.capped), (5_000, true));
    }

    /// P2 of the screen check: a server with a read flag listed here
    /// (Inbucket) gives its unread count, of what matches and of all.
    #[test]
    fn a_list_with_read_flags_counts_its_unread() {
        let mut all: Vec<Summary> = (0..6).map(row).collect();
        for (i, s) in all.iter_mut().enumerate() {
            s.read = Some(i >= 4);
        }
        let p = local_page(
            all.clone(),
            &ListQuery {
                start: 0,
                limit: 2,
                search: String::new(),
                mailbox: String::new(),
            },
        );
        assert_eq!((p.unread, p.total_unread), (Some(4), Some(4)));
        let p = local_page(
            all,
            &ListQuery {
                start: 0,
                limit: 50,
                search: "ada".into(),
                mailbox: String::new(),
            },
        );
        assert_eq!((p.unread, p.total_unread), (Some(2), Some(4)));
        let p = local_page((0..3).map(row).collect(), &ListQuery::default());
        assert_eq!(p.unread, None, "no read flag, no count");
    }

    #[test]
    fn an_address_is_read_from_its_angle_brackets() {
        let a = address("<noreply@bench.test> size=384");
        assert_eq!(
            (a.name.as_str(), a.address.as_str()),
            ("", "noreply@bench.test")
        );
        let a = address("\"HyperStack Bench\" <noreply@bench.test>");
        assert_eq!(a.name, "HyperStack Bench");
        assert_eq!(address("ada@bench.test").address, "ada@bench.test");
    }
}
