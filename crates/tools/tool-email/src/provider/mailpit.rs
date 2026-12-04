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
    Address, Attachment, ListQuery, Listing, MailError, MailProvider, Message, Product, Result,
    ServerInfo, Summary,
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
        let (status, bytes) = self.get_bytes(path).await?;
        Ok((status, String::from_utf8_lossy(&bytes).into_owned()))
    }

    async fn get_bytes(&self, path: &str) -> Result<(u16, Vec<u8>)> {
        let resp = self
            .http
            .request(reqwest::Method::GET, path)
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

    /// A 2xx answer's body as JSON, or the failure.
    async fn json(&self, path: &str) -> Result<Value> {
        let (status, body) = self.get(path).await?;
        if !(200..300).contains(&status) {
            return Err(MailError::from_status(status, &body));
        }
        serde_json::from_str(&body).map_err(|_| MailError::NotAList)
    }

    /// A 2xx answer's bytes, or the failure.
    async fn bytes(&self, path: &str) -> Result<Vec<u8>> {
        let (status, body) = self.get_bytes(path).await?;
        if !(200..300).contains(&status) {
            return Err(MailError::from_status(
                status,
                &String::from_utf8_lossy(&body),
            ));
        }
        Ok(body)
    }
}

/// `/api/v1/message/{id}` and the rest: the id percent-encoded.
fn message_path(id: &str, rest: &str) -> String {
    format!("/api/v1/message/{}{rest}", seg(id))
}

fn attachment(v: &Value, inline: bool) -> Attachment {
    let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    Attachment {
        part_id: s("PartID"),
        file_name: s("FileName"),
        content_type: s("ContentType"),
        content_id: s("ContentID"),
        size: v.get("Size").and_then(Value::as_u64).unwrap_or(0),
        inline,
    }
}

/// One `Message`: its addresses, its text and HTML, and its parts - the
/// inline ones first, then the attached. Mailpit lists an image of a
/// `multipart/related` body under `Attachments` when its part says no
/// `Content-Disposition: inline`; one the HTML names by `cid:` is shown in
/// the body all the same, so it counts as inline.
pub fn parse_message(v: &Value) -> Message {
    let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let parts = |k: &str, inline: bool| -> Vec<Attachment> {
        v.get(k)
            .and_then(Value::as_array)
            .map(|a| a.iter().map(|x| attachment(x, inline)).collect())
            .unwrap_or_default()
    };
    let html = s("HTML");
    let mut attachments = parts("Inline", true);
    attachments.extend(parts("Attachments", false).into_iter().map(|mut a| {
        if !a.content_id.is_empty() && html.contains(&format!("cid:{}", a.content_id)) {
            a.inline = true;
        }
        a
    }));
    Message {
        id: s("ID"),
        message_id: s("MessageID"),
        from: v.get("From").map(address).unwrap_or_default(),
        to: addresses(v.get("To")),
        cc: addresses(v.get("Cc")),
        bcc: addresses(v.get("Bcc")),
        reply_to: addresses(v.get("ReplyTo")),
        subject: s("Subject"),
        date: DateTime::parse_from_rfc3339(&s("Date"))
            .ok()
            .map(|d| d.with_timezone(&Utc)),
        size: v.get("Size").and_then(Value::as_u64).unwrap_or(0),
        tags: v
            .get("Tags")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|t| t.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default(),
        text: s("Text"),
        html,
        attachments,
        undecoded: None,
    }
}

/// The headers object (a name to its values, names in alphabetical order)
/// as rows of name and value.
pub fn parse_headers(v: &Value) -> Vec<(String, String)> {
    let Some(map) = v.as_object() else {
        return Vec::new();
    };
    let mut rows = Vec::with_capacity(map.len());
    for (name, values) in map {
        match values {
            Value::Array(a) => {
                for x in a {
                    rows.push((name.clone(), x.as_str().unwrap_or("").to_string()));
                }
            }
            Value::String(x) => rows.push((name.clone(), x.clone())),
            _ => {}
        }
    }
    rows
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
        capped: false,
        mailbox: String::new(),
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

    async fn message(&self, id: &str) -> Result<Message> {
        let v = self.json(&message_path(id, "")).await?;
        if v.get("ID").is_none() {
            return Err(MailError::NotAList);
        }
        Ok(parse_message(&v))
    }

    async fn headers(&self, id: &str) -> Result<Vec<(String, String)>> {
        Ok(parse_headers(
            &self.json(&message_path(id, "/headers")).await?,
        ))
    }

    async fn raw(&self, id: &str) -> Result<Vec<u8>> {
        self.bytes(&message_path(id, "/raw")).await
    }

    async fn part(&self, id: &str, part_id: &str) -> Result<Vec<u8>> {
        self.bytes(&message_path(id, &format!("/part/{}", seg(part_id))))
            .await
    }

    fn rendered_url(&self, id: &str) -> Option<String> {
        Some(format!("{}/view/{}.html", self.http.base, seg(id)))
    }

    async fn delete(&self, ids: &[String]) -> Result<()> {
        // Mailpit reads no IDs as "every message": never send an empty list.
        if ids.is_empty() {
            return Ok(());
        }
        self.write(reqwest::Method::DELETE, serde_json::json!({ "IDs": ids }))
            .await
    }

    async fn delete_all(&self, _mailbox: &str) -> Result<()> {
        self.write(reqwest::Method::DELETE, serde_json::json!({}))
            .await
    }

    async fn mark(&self, ids: &[String], read: bool) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        self.write(
            reqwest::Method::PUT,
            serde_json::json!({ "IDs": ids, "Read": read }),
        )
        .await
    }
}

impl Mailpit {
    /// A write to `/api/v1/messages` (`DeleteMessagesRequest`,
    /// `SetReadStatusRequest`): the body as JSON, a 2xx answer is done.
    async fn write(&self, method: reqwest::Method, body: Value) -> Result<()> {
        let resp = self
            .http
            .request(method, "/api/v1/messages")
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
            mailbox: String::new(),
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

    /// Seen on the bench's Mailpit 1.34.1: the weekly report's chart, named
    /// in the HTML by `cid:`, came under `Attachments`.
    #[test]
    fn an_image_the_html_names_by_cid_is_inline() {
        let m = parse_message(&serde_json::json!({
            "ID": "r",
            "HTML": "<img src=\"cid:chart@bench.test\">",
            "Inline": [],
            "Attachments": [
                {"PartID": "2.2", "FileName": "chart.png", "ContentType": "image/png",
                 "ContentID": "chart@bench.test", "Size": 70},
                {"PartID": "3", "FileName": "figures.csv", "ContentType": "text/csv",
                 "ContentID": "", "Size": 24}
            ]
        }));
        assert!(m.attachments[0].inline);
        assert!(!m.attachments[1].inline);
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
