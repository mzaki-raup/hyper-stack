//! MailHog, as mailhog/mailhog 1.0.1 answers it (`docs/tools/email.md`
//! §4.1, §8.3): its v2 list pages (`/api/v2/messages?start=&limit=`) and
//! searches by sender, recipient or content (`/api/v2/search?kind=`) where
//! the server has v2; an older one's v1 list is paged and searched here.
//! A message comes as its undecoded source (`Raw.Data`), which the one
//! MIME decoder reads (§4.4). No read flag, no version over the API, no
//! rendered-HTML address.

use std::sync::OnceLock;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use hs_core::service_http::{Http, seg};
use serde_json::Value;

use super::common::{self, Source};
use super::{
    ListQuery, Listing, MailError, MailProvider, Message, Product, Result, ServerInfo, Summary,
};

pub struct MailHog {
    http: Http,
    source: Source,
    /// Whether the server has the v2 API, once asked.
    v2: OnceLock<bool>,
}

/// The search field's text as MailHog's v2 search takes it: `from:` and
/// `to:` pick the kind, anything else is searched as content.
pub fn search_kind(text: &str) -> (&'static str, String) {
    let t = text.trim();
    for (prefix, kind) in [("from:", "from"), ("to:", "to")] {
        if t.len() >= prefix.len() && t[..prefix.len()].eq_ignore_ascii_case(prefix) {
            return (kind, t[prefix.len()..].trim().to_string());
        }
    }
    ("containing", t.to_string())
}

/// One message of either list: its id, its time, and its source decoded
/// for the row.
pub fn parse_item(v: &Value) -> Summary {
    let id = v
        .get("ID")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let received = v
        .get("Created")
        .and_then(Value::as_str)
        .and_then(|t| DateTime::parse_from_rfc3339(t).ok())
        .map(|d| d.with_timezone(&Utc));
    let raw = v.pointer("/Raw/Data").and_then(Value::as_str).unwrap_or("");
    let mut s = crate::mime::summary(&id, raw.as_bytes(), received);
    if let Some(size) = v.pointer("/Content/Size").and_then(Value::as_u64) {
        s.size = size;
    }
    s
}

impl MailHog {
    pub fn new(http: Http) -> MailHog {
        MailHog {
            http,
            source: Source::default(),
            v2: OnceLock::new(),
        }
    }

    /// Whether the server answers v2, asked once.
    async fn v2(&self) -> Result<bool> {
        if let Some(v) = self.v2.get() {
            return Ok(*v);
        }
        let (status, _) =
            common::send(&self.http, reqwest::Method::GET, "/api/v2/messages?limit=1").await?;
        if matches!(status, 401 | 403) {
            return Err(MailError::from_status(status, ""));
        }
        let has = (200..300).contains(&status);
        Ok(*self.v2.get_or_init(|| has))
    }

    async fn v2_page(&self, path: &str) -> Result<(u64, Vec<Summary>)> {
        let v = common::json(&self.http, path).await?;
        let Some(items) = v.get("items").and_then(Value::as_array) else {
            return Err(MailError::NotAList);
        };
        let total = v.get("total").and_then(Value::as_u64).unwrap_or(0);
        Ok((total, items.iter().map(parse_item).collect()))
    }

    async fn source(&self, id: &str) -> Result<std::sync::Arc<Vec<u8>>> {
        if let Some(b) = self.source.get(id) {
            return Ok(b);
        }
        let v = common::json(&self.http, &format!("/api/v1/messages/{}", seg(id))).await?;
        let raw = v
            .pointer("/Raw/Data")
            .and_then(Value::as_str)
            .ok_or(MailError::NotAList)?;
        Ok(self.source.put(id, raw.as_bytes().to_vec()))
    }
}

#[async_trait]
impl MailProvider for MailHog {
    fn product(&self) -> Product {
        Product::MailHog
    }

    async fn info(&self) -> Result<ServerInfo> {
        let messages = if self.v2().await? {
            self.v2_page("/api/v2/messages?limit=1").await?.0
        } else {
            common::json(&self.http, "/api/v1/messages")
                .await?
                .as_array()
                .map_or(0, |a| a.len() as u64)
        };
        Ok(ServerInfo {
            product: Product::MailHog.name().to_string(),
            version: String::new(),
            messages: Some(messages),
            unread: None,
        })
    }

    async fn list(&self, q: &ListQuery) -> Result<Listing> {
        if !self.v2().await? {
            let v = common::json(&self.http, "/api/v1/messages").await?;
            let Some(items) = v.as_array() else {
                return Err(MailError::NotAList);
            };
            let mut all: Vec<Summary> = items.iter().map(parse_item).collect();
            all.sort_by_key(|a| std::cmp::Reverse(a.received));
            return Ok(common::local_page(all, q));
        }
        let search = q.search.trim();
        let (matched, messages) = if search.is_empty() {
            self.v2_page(&format!(
                "/api/v2/messages?start={}&limit={}",
                q.start, q.limit
            ))
            .await?
        } else {
            let (kind, query) = search_kind(search);
            self.v2_page(&format!(
                "/api/v2/search?kind={kind}&query={}&start={}&limit={}",
                seg(&query),
                q.start,
                q.limit
            ))
            .await?
        };
        let total = if search.is_empty() {
            matched
        } else {
            self.v2_page("/api/v2/messages?limit=1").await?.0
        };
        Ok(Listing {
            messages,
            start: q.start,
            matched,
            unread: None,
            total,
            total_unread: None,
            capped: false,
            mailbox: String::new(),
        })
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

    fn rendered_url(&self, _id: &str) -> Option<String> {
        None
    }

    async fn delete(&self, ids: &[String]) -> Result<()> {
        for id in ids {
            common::bytes(
                &self.http,
                reqwest::Method::DELETE,
                &format!("/api/v1/messages/{}", seg(id)),
            )
            .await?;
        }
        Ok(())
    }

    async fn delete_all(&self, _mailbox: &str) -> Result<()> {
        common::bytes(&self.http, reqwest::Method::DELETE, "/api/v1/messages")
            .await
            .map(|_| ())
    }

    async fn mark(&self, _ids: &[String], _read: bool) -> Result<()> {
        Err(MailError::Other("this server keeps no read flag".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_search_field_picks_mailhogs_kind() {
        assert_eq!(search_kind("from:noreply"), ("from", "noreply".into()));
        assert_eq!(
            search_kind("TO: barbara@bench.test"),
            ("to", "barbara@bench.test".into())
        );
        assert_eq!(search_kind("invoice"), ("containing", "invoice".into()));
    }

    #[test]
    fn an_item_is_read_from_its_source() {
        let s = parse_item(&serde_json::json!({
            "ID": "abc=@mailhog.example",
            "Created": "2026-12-04T14:18:24.123456789Z",
            "Content": {"Size": 396},
            "Raw": {"Data": "From: noreply@bench.test\r\nTo: ada@bench.test\r\nCc: barbara@bench.test\r\nSubject: =?utf-8?q?Team_meeting_on_Friday?=\r\n\r\nSee you.\r\n"}
        }));
        assert_eq!(s.id, "abc=@mailhog.example");
        assert_eq!(s.subject, "Team meeting on Friday");
        assert_eq!(s.cc[0].address, "barbara@bench.test");
        assert_eq!(s.size, 396);
        assert_eq!(s.read, None);
        assert!(s.received.is_some());
    }
}
