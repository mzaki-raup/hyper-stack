//! Inbucket, through its `/api/v1` as inbucket/inbucket 3.2 answers it
//! (`docs/tools/email.md` §4.1, §8.3): a mailbox's messages only, all at
//! once (`/api/v1/mailbox/{name}`) - the tab pages and searches them here -
//! and no list of mailboxes, so the connection names the ones to watch
//! (§5). A message is read from its source (`…/{id}/source`) through the
//! one MIME decoder (§4.4); its `seen` flag is set with `PATCH` and never
//! cleared here; `/serve/mailbox/{name}/{id}/html` renders it and
//! `/serve/status` says the version. An Inbucket older than 3.0 has no
//! `posix-millis` and one older than 2.0 no `seen`: the row then takes the
//! `date`, and has no read flag.
//!
//! A message's id is `{mailbox}/{id}` here: Inbucket's ids are per
//! mailbox, and every later call needs both.

use async_trait::async_trait;
use chrono::{DateTime, TimeZone, Utc};
use hs_core::service_http::{Http, seg};
use serde_json::Value;

use super::common::{self, Source};
use super::{
    ListQuery, Listing, MailError, MailProvider, Message, Product, Result, ServerInfo, Summary,
};

pub struct Inbucket {
    http: Http,
    source: Source,
    /// The mailboxes named on the connection.
    named: Vec<String>,
}

/// `{mailbox}/{id}` into its two halves.
pub fn split(id: &str) -> Result<(&str, &str)> {
    id.split_once('/')
        .filter(|(m, i)| !m.is_empty() && !i.is_empty())
        .ok_or_else(|| MailError::Other("this message's id names no mailbox".into()))
}

/// One item of a mailbox's list.
pub fn parse_item(v: &Value) -> Summary {
    let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let received = v
        .get("posix-millis")
        .and_then(Value::as_i64)
        .and_then(|ms| Utc.timestamp_millis_opt(ms).single())
        .or_else(|| {
            DateTime::parse_from_rfc3339(&s("date"))
                .ok()
                .map(|d| d.with_timezone(&Utc))
        });
    Summary {
        id: format!("{}/{}", s("mailbox"), s("id")),
        from: common::address(&s("from")),
        to: v
            .get("to")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(common::address)
                    .collect()
            })
            .unwrap_or_default(),
        subject: s("subject"),
        received,
        size: v.get("size").and_then(Value::as_u64).unwrap_or(0),
        read: v.get("seen").and_then(Value::as_bool),
        ..Default::default()
    }
}

impl Inbucket {
    pub fn new(http: Http, named: Vec<String>) -> Inbucket {
        Inbucket {
            http,
            source: Source::default(),
            named,
        }
    }

    /// The mailbox a query is for: its own, else the first named.
    fn mailbox(&self, q: &ListQuery) -> Result<String> {
        let m = q.mailbox.trim();
        if !m.is_empty() {
            return Ok(m.to_string());
        }
        self.named.first().cloned().ok_or_else(|| {
            MailError::Other("name the mailboxes to watch in Settings → Email".into())
        })
    }

    async fn all(&self, mailbox: &str) -> Result<Vec<Summary>> {
        let v = common::json(&self.http, &format!("/api/v1/mailbox/{}", seg(mailbox))).await?;
        let Some(items) = v.as_array() else {
            return Err(MailError::NotAList);
        };
        let mut all: Vec<Summary> = items.iter().map(parse_item).collect();
        all.sort_by_key(|s| std::cmp::Reverse(s.received));
        Ok(all)
    }

    async fn source(&self, id: &str) -> Result<std::sync::Arc<Vec<u8>>> {
        if let Some(b) = self.source.get(id) {
            return Ok(b);
        }
        let (mailbox, mid) = split(id)?;
        let b = common::bytes(
            &self.http,
            reqwest::Method::GET,
            &format!("/api/v1/mailbox/{}/{}/source", seg(mailbox), seg(mid)),
        )
        .await?;
        Ok(self.source.put(id, b))
    }
}

#[async_trait]
impl MailProvider for Inbucket {
    fn product(&self) -> Product {
        Product::Inbucket
    }

    async fn info(&self) -> Result<ServerInfo> {
        let (status, body) =
            common::send(&self.http, reqwest::Method::GET, "/serve/status").await?;
        if matches!(status, 401 | 403) {
            return Err(MailError::from_status(status, ""));
        }
        let version = serde_json::from_slice::<Value>(&body)
            .ok()
            .filter(|_| (200..300).contains(&status))
            .and_then(|v| v.get("version").and_then(Value::as_str).map(String::from))
            .map(|v| v.trim_start_matches('v').to_string())
            .unwrap_or_default();
        Ok(ServerInfo {
            product: Product::Inbucket.name().to_string(),
            version,
            messages: None,
            unread: None,
        })
    }

    async fn list(&self, q: &ListQuery) -> Result<Listing> {
        let mailbox = self.mailbox(q)?;
        let mut page = common::local_page(self.all(&mailbox).await?, q);
        page.mailbox = mailbox;
        Ok(page)
    }

    async fn message(&self, id: &str) -> Result<Message> {
        let raw = self.source(id).await?;
        Ok(crate::mime::decode(id, &raw).0)
    }

    async fn headers(&self, id: &str) -> Result<Vec<(String, String)>> {
        let raw = self.source(id).await?;
        Ok(crate::mime::decode(id, &raw).1)
    }

    async fn raw(&self, id: &str) -> Result<Vec<u8>> {
        Ok(self.source(id).await?.to_vec())
    }

    async fn part(&self, id: &str, part_id: &str) -> Result<Vec<u8>> {
        let raw = self.source(id).await?;
        crate::mime::part(&raw, part_id).ok_or(MailError::Status {
            code: 404,
            said: String::new(),
        })
    }

    fn rendered_url(&self, id: &str) -> Option<String> {
        let (mailbox, mid) = split(id).ok()?;
        Some(format!(
            "{}/serve/mailbox/{}/{}/html",
            self.http.base,
            seg(mailbox),
            seg(mid)
        ))
    }

    async fn delete(&self, ids: &[String]) -> Result<()> {
        for id in ids {
            let (mailbox, mid) = split(id)?;
            common::bytes(
                &self.http,
                reqwest::Method::DELETE,
                &format!("/api/v1/mailbox/{}/{}", seg(mailbox), seg(mid)),
            )
            .await?;
        }
        Ok(())
    }

    /// Inbucket purges one mailbox at a time: the one on screen.
    async fn delete_all(&self, mailbox: &str) -> Result<()> {
        let mailbox = if mailbox.trim().is_empty() {
            self.named.first().cloned().unwrap_or_default()
        } else {
            mailbox.trim().to_string()
        };
        if mailbox.is_empty() {
            return Ok(());
        }
        common::bytes(
            &self.http,
            reqwest::Method::DELETE,
            &format!("/api/v1/mailbox/{}", seg(&mailbox)),
        )
        .await
        .map(|_| ())
    }

    async fn mark(&self, ids: &[String], read: bool) -> Result<()> {
        if !read {
            return Err(MailError::Other(
                "this server can mark a message read but never unread".into(),
            ));
        }
        for id in ids {
            let (mailbox, mid) = split(id)?;
            common::write_json(
                &self.http,
                reqwest::Method::PATCH,
                &format!("/api/v1/mailbox/{}/{}", seg(mailbox), seg(mid)),
                &serde_json::json!({ "seen": true }),
            )
            .await?;
        }
        Ok(())
    }

    async fn mailboxes(&self) -> Result<Vec<String>> {
        Ok(self.named.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_item_maps_into_a_row_with_its_mailbox_in_the_id() {
        let s = parse_item(&serde_json::json!({
            "mailbox": "ada", "id": "20261204T141827-0001",
            "from": "HyperStack Bench <noreply@bench.test>", "to": ["<ada@bench.test>"],
            "subject": "Your weekly report (HTML)", "date": "2026-12-04T14:18:27.680436277Z",
            "posix-millis": 1796393907680i64, "size": 1556, "seen": false
        }));
        assert_eq!(s.id, "ada/20261204T141827-0001");
        assert_eq!(s.from.name, "HyperStack Bench");
        assert_eq!(s.to[0].address, "ada@bench.test");
        assert_eq!((s.size, s.read), (1556, Some(false)));
        assert_eq!(split(&s.id).ok(), Some(("ada", "20261204T141827-0001")));
    }

    /// §8.3: before 3.0 there is no `posix-millis`, before 2.0 no `seen`.
    #[test]
    fn an_older_inbucket_is_read_by_its_date_and_has_no_read_flag() {
        let s = parse_item(&serde_json::json!({
            "mailbox": "ada", "id": "1", "subject": "x",
            "date": "2026-12-04T14:18:27Z"
        }));
        assert!(s.received.is_some());
        assert_eq!(s.read, None);
        assert!(split("no-mailbox").is_err());
    }
}
