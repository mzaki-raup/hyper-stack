//! Mailpit, through its `/api/v1` (`docs/tools/email.md` §4.1, §8.3):
//! `info` for the version and the counts, `messages` for a page, `search`
//! for a query in Mailpit's own syntax, passed through as typed. The
//! shapes are those of Mailpit's OpenAPI document (`AppInformation`,
//! `MessagesSummary`, `MessageSummary`, `Address`), read 2026-12-04; the
//! provider relies on the endpoints, not on the document's address, which
//! moved in 1.34.1.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use hs_core::service_http::{Http, seg};
use serde_json::Value;

use super::{
    Address, ListQuery, Listing, MailError, MailProvider, Product, Result, ServerInfo, Summary,
};

pub struct Mailpit {
    http: Http,
}

impl Mailpit {
    pub fn new(http: Http) -> Mailpit {
        Mailpit { http }
    }

    /// A GET, sent raw so that a failure becomes a [`MailError`] and never
    /// carries the URL: the status and the body, as text.
    async fn get(&self, path: &str) -> Result<(u16, String)> {
        let resp = self
            .http
            .request(reqwest::Method::GET, path)
            .send()
            .await
            .map_err(|e| MailError::from_transport(&e))?;
        let status = resp.status().as_u16();
        let body = resp
            .text()
            .await
            .map_err(|e| MailError::from_transport(&e))?;
        Ok((status, body))
    }
}

/// The path of a page of the list: `messages` without a search, `search`
/// with one. The query's text is percent-encoded whole, so `from:` and
/// quotes reach Mailpit as typed.
pub fn list_path(q: &ListQuery) -> String {
    let search = q.search.trim();
    if search.is_empty() {
        format!("/api/v1/messages?start={}&limit={}", q.start, q.limit)
    } else {
        format!(
            "/api/v1/search?query={}&start={}&limit={}",
            seg(search),
            q.start,
            q.limit
        )
    }
}

/// `AppInformation` into the shared facts. A missing or odd `Version` is a
/// version fact: the version is left empty.
pub fn parse_info(v: &Value) -> ServerInfo {
    ServerInfo {
        product: Product::Mailpit.name().to_string(),
        version: v
            .get("Version")
            .and_then(Value::as_str)
            .map(|s| s.trim().trim_start_matches('v').to_string())
            .unwrap_or_default(),
        messages: v.get("Messages").and_then(Value::as_u64),
        unread: v.get("Unread").and_then(Value::as_u64),
    }
}

fn address(v: &Value) -> Address {
    let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    Address {
        name: s("Name"),
        address: s("Address"),
    }
}

fn addresses(v: Option<&Value>) -> Vec<Address> {
    v.and_then(Value::as_array)
        .map(|a| a.iter().map(address).collect())
        .unwrap_or_default()
}

/// One `MessageSummary`.
pub fn parse_summary(v: &Value) -> Summary {
    let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    Summary {
        id: s("ID"),
        message_id: s("MessageID"),
        from: v.get("From").map(address).unwrap_or_default(),
        to: addresses(v.get("To")),
        cc: addresses(v.get("Cc")),
        bcc: addresses(v.get("Bcc")),
        subject: s("Subject"),
        received: DateTime::parse_from_rfc3339(&s("Created"))
            .ok()
            .map(|d| d.with_timezone(&Utc)),
        size: v.get("Size").and_then(Value::as_u64).unwrap_or(0),
        attachments: v
            .get("Attachments")
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
            .unwrap_or(0),
        read: Some(v.get("Read").and_then(Value::as_bool).unwrap_or(false)),
        tags: v
            .get("Tags")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|t| t.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default(),
    }
}

/// `MessagesSummary` into a page. `messages_count` and `messages_unread`
/// count what matches the query; a server that does not send them is read
/// by its mailbox totals.
pub fn parse_listing(v: &Value) -> Listing {
    let n = |k: &str| v.get(k).and_then(Value::as_u64);
    let total = n("total").unwrap_or(0);
    Listing {
        messages: v
            .get("messages")
            .and_then(Value::as_array)
            .map(|a| a.iter().map(parse_summary).collect())
            .unwrap_or_default(),
        start: n("start").unwrap_or(0),
        matched: n("messages_count").unwrap_or(total),
        unread: n("messages_unread").or_else(|| n("unread")),
        total,
        total_unread: n("unread"),
    }
}

#[async_trait]
impl MailProvider for Mailpit {
    fn product(&self) -> Product {
        Product::Mailpit
    }

    async fn info(&self) -> Result<ServerInfo> {
        // A 404 here is a version fact where a 401 is a failure.
        let (status, body) = self.get("/api/v1/info").await?;
        if matches!(status, 401 | 403) {
            return Err(MailError::from_status(status, &body));
        }
        let parsed = (200..300)
            .contains(&status)
            .then(|| serde_json::from_str::<Value>(&body).ok())
            .flatten();
        Ok(match parsed {
            Some(v) => parse_info(&v),
            None => ServerInfo {
                product: Product::Mailpit.name().to_string(),
                ..Default::default()
            },
        })
    }

    async fn list(&self, q: &ListQuery) -> Result<Listing> {
        let (status, body) = self.get(&list_path(q)).await?;
        if !(200..300).contains(&status) {
            return Err(MailError::from_status(status, &body));
        }
        match serde_json::from_str::<Value>(&body) {
            Ok(v) if v.is_object() && v.get("messages").is_some() => Ok(parse_listing(&v)),
            _ => Err(MailError::NotAList),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_search_goes_whole_and_encoded() {
        let q = ListQuery {
            start: 50,
            limit: 50,
            search: r#" from:app@shop.test subject:"Reset pw" "#.into(),
        };
        assert_eq!(
            list_path(&q),
            "/api/v1/search?query=from%3Aapp%40shop.test%20subject%3A%22Reset%20pw%22&start=50&limit=50"
        );
        let q = ListQuery {
            search: "  ".into(),
            ..q
        };
        assert_eq!(list_path(&q), "/api/v1/messages?start=50&limit=50");
    }

    #[test]
    fn the_version_loses_its_v_and_an_odd_answer_is_no_version() {
        let i = parse_info(&serde_json::json!({
            "Version": "v1.34.1", "Messages": 42, "Unread": 1
        }));
        assert_eq!(i.version, "1.34.1");
        assert_eq!(i.messages, Some(42));
        assert_eq!(i.unread, Some(1));
        let i = parse_info(&serde_json::json!({"something": "else"}));
        assert_eq!(i.product, "Mailpit");
        assert_eq!(i.version, "");
        assert_eq!(i.messages, None);
    }

    #[test]
    fn an_older_server_without_the_query_counts_is_read_by_its_totals() {
        let l = parse_listing(&serde_json::json!({
            "total": 7, "unread": 2, "start": 0, "messages": []
        }));
        assert_eq!(l.matched, 7);
        assert_eq!(l.unread, Some(2));
    }

    #[test]
    fn null_addresses_and_a_bad_date_do_not_fail_the_row() {
        let s = parse_summary(&serde_json::json!({
            "ID": "x", "From": null, "To": null, "Created": "yesterday",
            "Read": true, "Size": 10, "Attachments": 0
        }));
        assert_eq!(s.id, "x");
        assert_eq!(s.from, Address::default());
        assert!(s.to.is_empty());
        assert_eq!(s.received, None);
        assert_eq!(s.read, Some(true));
    }
}
