//! smtp4dev, through its `/api` as rnwood/smtp4dev 3.16 answers it
//! (`docs/tools/email.md` §4.1, §8.3): mailboxes listed by the server
//! (`/api/Mailboxes`), a mailbox's messages paged by page number and
//! searched by terms (`/api/Messages?mailboxName=&page=&pageSize=&
//! searchTerms=`), a read flag it sets but never clears (`markRead`), and
//! its version at `/api/Version`. A message is read from its whole source
//! (`/api/Messages/{id}/raw` - `/source` is only the body) through the one
//! MIME decoder (§4.4).
//! Its HTML endpoint answers `text/plain`, so there is no rendered address.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use hs_core::service_http::{Http, seg};
use serde_json::Value;

use super::common::{self, Source};
use super::{
    ListQuery, Listing, MailError, MailProvider, Message, Product, Result, ServerInfo, Summary,
};

/// The mailbox a server starts with.
pub const DEFAULT_MAILBOX: &str = "Default";

pub struct Smtp4dev {
    http: Http,
    source: Source,
}

/// One item of `results`.
pub fn parse_item(v: &Value) -> Summary {
    let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    Summary {
        id: s("id"),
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
        received: DateTime::parse_from_rfc3339(&s("receivedDate"))
            .ok()
            .map(|d| d.with_timezone(&Utc)),
        attachments: v
            .get("attachmentCount")
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
            .unwrap_or(0),
        read: v.get("isUnread").and_then(Value::as_bool).map(|u| !u),
        ..Default::default()
    }
}

/// The unread count of rows that all carry smtp4dev's flag.
pub fn unread_of(rows: &[Summary]) -> Option<u64> {
    Some(rows.iter().filter(|s| s.read == Some(false)).count() as u64)
}

/// The most rows read to count a mailbox's unread mail: past it the
/// status line gives no unread count rather than a wrong one.
const COUNT_CAP: u64 = super::common::LOCAL_CAP as u64;

/// The page smtp4dev numbers from 1, for an offset that is a multiple of
/// the page size (the list only asks for those).
pub fn page_number(start: u64, limit: u64) -> u64 {
    start / limit.max(1) + 1
}

impl Smtp4dev {
    pub fn new(http: Http) -> Smtp4dev {
        Smtp4dev {
            http,
            source: Source::default(),
        }
    }

    fn mailbox(q: &ListQuery) -> &str {
        if q.mailbox.trim().is_empty() {
            DEFAULT_MAILBOX
        } else {
            q.mailbox.trim()
        }
    }

    async fn page(
        &self,
        mailbox: &str,
        start: u64,
        limit: u64,
        search: &str,
    ) -> Result<(u64, Vec<Summary>)> {
        let mut path = format!(
            "/api/Messages?mailboxName={}&page={}&pageSize={}",
            seg(mailbox),
            page_number(start, limit),
            limit.max(1)
        );
        if !search.is_empty() {
            path.push_str(&format!("&searchTerms={}", seg(search)));
        }
        let v = common::json(&self.http, &path).await?;
        let Some(items) = v.get("results").and_then(Value::as_array) else {
            return Err(MailError::NotAList);
        };
        let rows = v.get("rowCount").and_then(Value::as_u64).unwrap_or(0);
        Ok((rows, items.iter().map(parse_item).collect()))
    }

    async fn source(&self, id: &str) -> Result<std::sync::Arc<Vec<u8>>> {
        if let Some(b) = self.source.get(id) {
            return Ok(b);
        }
        let b = common::bytes(
            &self.http,
            reqwest::Method::GET,
            &format!("/api/Messages/{}/raw", seg(id)),
        )
        .await?;
        Ok(self.source.put(id, b))
    }
}

#[async_trait]
impl MailProvider for Smtp4dev {
    fn product(&self) -> Product {
        Product::Smtp4dev
    }

    async fn info(&self) -> Result<ServerInfo> {
        let (status, body) = common::send(&self.http, reqwest::Method::GET, "/api/Version").await?;
        if matches!(status, 401 | 403) {
            return Err(MailError::from_status(status, ""));
        }
        // A missing or odd answer is a version fact, not an error (§4.1).
        let version = serde_json::from_slice::<Value>(&body)
            .ok()
            .filter(|_| (200..300).contains(&status))
            .and_then(|v| v.get("version").and_then(Value::as_str).map(String::from))
            .map(|v| v.trim_end_matches(".0").to_string())
            .unwrap_or_default();
        Ok(ServerInfo {
            product: Product::Smtp4dev.name().to_string(),
            version,
            messages: None,
            unread: None,
        })
    }

    async fn list(&self, q: &ListQuery) -> Result<Listing> {
        let mailbox = Self::mailbox(q).to_string();
        let search = q.search.trim();
        let (matched, messages) = self.page(&mailbox, q.start, q.limit, search).await?;
        let total = if search.is_empty() {
            matched
        } else {
            self.page(&mailbox, 0, 1, "").await?.0
        };
        // smtp4dev gives no unread count: the mailbox's rows (and the
        // search's) are read once more to count it, up to 5,000.
        let total_unread = if total == 0 {
            Some(0)
        } else if total <= COUNT_CAP {
            unread_of(&self.page(&mailbox, 0, total, "").await?.1)
        } else {
            None
        };
        let unread = if search.is_empty() {
            total_unread
        } else if matched <= COUNT_CAP {
            unread_of(&self.page(&mailbox, 0, matched.max(1), search).await?.1)
        } else {
            None
        };
        Ok(Listing {
            messages,
            start: q.start,
            matched,
            unread,
            total,
            total_unread,
            capped: false,
            mailbox,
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
                &format!("/api/Messages/{}", seg(id)),
            )
            .await?;
        }
        Ok(())
    }

    async fn delete_all(&self, mailbox: &str) -> Result<()> {
        let mailbox = if mailbox.trim().is_empty() {
            DEFAULT_MAILBOX
        } else {
            mailbox.trim()
        };
        common::bytes(
            &self.http,
            reqwest::Method::DELETE,
            &format!("/api/Messages/*?mailboxName={}", seg(mailbox)),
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
            common::bytes(
                &self.http,
                reqwest::Method::POST,
                &format!("/api/Messages/{}/markRead", seg(id)),
            )
            .await?;
        }
        Ok(())
    }

    async fn mailboxes(&self) -> Result<Vec<String>> {
        let v = common::json(&self.http, "/api/Mailboxes").await?;
        Ok(v.as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|m| m.get("name").and_then(Value::as_str).map(String::from))
                    .collect()
            })
            .unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_item_maps_into_a_row() {
        let s = parse_item(&serde_json::json!({
            "id": "c3e8", "from": "noreply@bench.test",
            "to": ["ada@bench.test", "barbara@bench.test"],
            "receivedDate": "2026-12-04T14:18:26.5087683Z",
            "subject": "Team meeting on Friday", "attachmentCount": 1, "isUnread": true
        }));
        assert_eq!(s.id, "c3e8");
        assert_eq!(s.to.len(), 2);
        assert_eq!((s.attachments, s.read), (1, Some(false)));
        assert!(s.received.is_some());
    }

    /// P2 of the screen check: the unread count of a mailbox's rows.
    #[test]
    fn unread_is_counted_over_the_rows() {
        let rows: Vec<Summary> = [Some(false), Some(true), Some(false)]
            .into_iter()
            .map(|read| Summary {
                read,
                ..Default::default()
            })
            .collect();
        assert_eq!(unread_of(&rows), Some(2));
        assert_eq!(unread_of(&[]), Some(0));
    }

    #[test]
    fn pages_are_numbered_from_one() {
        assert_eq!(page_number(0, 50), 1);
        assert_eq!(page_number(50, 50), 2);
        assert_eq!(page_number(0, 0), 1);
    }
}
