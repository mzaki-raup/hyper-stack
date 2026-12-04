//! MailCatcher, through its unversioned API (`docs/tools/email.md` §4.1,
//! §8.3), as sj26/mailcatcher 0.11 answers it: `GET /messages` lists every
//! message, oldest first, with no paging and no search - the tab pages and
//! searches it here, newest first, capped at 5,000 (§4.2). A message is
//! read from its source (`/messages/{id}.source`) through the one MIME
//! decoder (§4.4); `/messages/{id}.html` is the server's own rendering.
//! No read flag, no version over the API.

use async_trait::async_trait;
use chrono::{NaiveDateTime, TimeZone, Utc};
use hs_core::service_http::{Http, seg};
use serde_json::Value;

use super::common::{self, Source};
use super::{
    ListQuery, Listing, MailError, MailProvider, Message, Product, Result, ServerInfo, Summary,
};

pub struct MailCatcher {
    http: Http,
    source: Source,
}

impl MailCatcher {
    pub fn new(http: Http) -> MailCatcher {
        MailCatcher {
            http,
            source: Source::default(),
        }
    }

    async fn all(&self) -> Result<Vec<Summary>> {
        let v = common::json(&self.http, "/messages").await?;
        let Some(items) = v.as_array() else {
            return Err(MailError::NotAList);
        };
        // Oldest first on the wire; newest first on screen.
        Ok(items.iter().rev().map(parse_item).collect())
    }

    async fn source(&self, id: &str) -> Result<std::sync::Arc<Vec<u8>>> {
        if let Some(b) = self.source.get(id) {
            return Ok(b);
        }
        let b = common::bytes(
            &self.http,
            reqwest::Method::GET,
            &format!("/messages/{}.source", seg(id)),
        )
        .await?;
        Ok(self.source.put(id, b))
    }
}

/// One item of `/messages`: the sender keeps its SMTP parameters
/// (`<a@b> size=384`), the time is UTC without a zone, the size a string.
pub fn parse_item(v: &Value) -> Summary {
    let s = |k: &str| match v.get(k) {
        Some(Value::String(x)) => x.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    };
    Summary {
        id: s("id"),
        from: common::address(&s("sender")),
        to: v
            .get("recipients")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(common::address)
                    .collect()
            })
            .unwrap_or_default(),
        subject: s("subject"),
        received: NaiveDateTime::parse_from_str(&s("created_at"), "%Y-%m-%d %H:%M:%S")
            .ok()
            .map(|t| Utc.from_utc_datetime(&t)),
        size: s("size").parse().unwrap_or(0),
        ..Default::default()
    }
}

#[async_trait]
impl MailProvider for MailCatcher {
    fn product(&self) -> Product {
        Product::MailCatcher
    }

    async fn info(&self) -> Result<ServerInfo> {
        let all = self.all().await?;
        Ok(ServerInfo {
            product: Product::MailCatcher.name().to_string(),
            version: String::new(),
            messages: Some(all.len() as u64),
            unread: None,
        })
    }

    async fn list(&self, q: &ListQuery) -> Result<Listing> {
        Ok(common::local_page(self.all().await?, q))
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
        Some(format!("{}/messages/{}.html", self.http.base, seg(id)))
    }

    async fn delete(&self, ids: &[String]) -> Result<()> {
        for id in ids {
            common::bytes(
                &self.http,
                reqwest::Method::DELETE,
                &format!("/messages/{}", seg(id)),
            )
            .await?;
        }
        Ok(())
    }

    async fn delete_all(&self, _mailbox: &str) -> Result<()> {
        common::bytes(&self.http, reqwest::Method::DELETE, "/messages")
            .await
            .map(|_| ())
    }

    async fn mark(&self, _ids: &[String], _read: bool) -> Result<()> {
        // No read flag (§4.1): the verbs are disabled before they get here.
        Err(MailError::Other("this server keeps no read flag".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_item_maps_into_a_row() {
        let s = parse_item(&serde_json::json!({
            "id": 5, "sender": "<noreply@bench.test> size=396",
            "recipients": ["<ada@bench.test>", "<barbara@bench.test>"],
            "subject": "Team meeting on Friday", "size": "396",
            "created_at": "2026-12-04 14:18:23"
        }));
        assert_eq!(s.id, "5");
        assert_eq!(s.from.address, "noreply@bench.test");
        assert_eq!(s.to.len(), 2);
        assert_eq!(s.size, 396);
        assert_eq!(s.read, None, "no read flag");
        assert_eq!(
            s.received.map(|t| t.to_rfc3339()),
            Some("2026-12-04T14:18:23+00:00".into())
        );
    }
}
