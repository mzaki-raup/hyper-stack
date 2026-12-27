//! The DynamoDB driver (nosql.md, *DynamoDB*, FEAT-0215): its JSON protocol
//! over HTTP, signed by the signer S3 uses (ADR-008b), not the AWS SDK.

mod plan;
mod value;

use std::collections::HashMap;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use futures_util::StreamExt;
use hs_core::objstore::s3::amz_now;
use hs_core::objstore::sigv4::{self, Credentials};
use serde_json::{Map, Value, json};

use self::plan::{Plan, Table};
use crate::store::{
    BulkSummary, ContainerInfo, ContainerKind, ContainerRef, DocStore, Document, Error,
    FindSummary, How, IndexInfo, KeyColumns, PutMode, Query, Result, Scope, StoreKind,
    parse_object,
};

/// The code of a refusal the tab turns into a question.
pub const LARGE_SCAN: &str = "large_scan";
/// A Scan of a table over this many bytes is asked about first.
const LARGE: u64 = 10 * 1024 * 1024;
/// Tables described at a time.
const AT_ONCE: usize = 8;

#[derive(Debug, Clone)]
pub struct ConnectConfig {
    pub region: String,
    /// `http://127.0.0.1:8000` for DynamoDB Local; empty for AWS.
    pub endpoint: String,
    pub credentials: Credentials,
    pub read_only: bool,
    pub connect_timeout: Duration,
}

impl ConnectConfig {
    fn url(&self) -> String {
        match self.endpoint.trim().trim_end_matches('/') {
            "" => format!("https://dynamodb.{}.amazonaws.com", self.region),
            e => e.to_string(),
        }
    }
}

pub struct DynamoStore {
    http: reqwest::Client,
    cfg: ConnectConfig,
    url: String,
    host: String,
    tables: HashMap<String, Table>,
    /// The tables whose Scan was agreed to, while this session lasts.
    agreed: std::collections::HashSet<String>,
}

/// The headers of a signed call.
fn headers(
    cfg: &ConnectConfig,
    host: &str,
    action: &str,
    date: &str,
    body: &str,
) -> Vec<(String, String)> {
    let mut h = vec![
        (
            "content-type".to_string(),
            "application/x-amz-json-1.0".to_string(),
        ),
        ("host".into(), host.into()),
        ("x-amz-date".into(), date.into()),
        ("x-amz-target".into(), format!("DynamoDB_20120810.{action}")),
    ];
    if let Some(t) = &cfg.credentials.session_token {
        h.push(("x-amz-security-token".into(), t.clone()));
    }
    let auth = sigv4::authorization(
        &cfg.credentials,
        &cfg.region,
        "dynamodb",
        date,
        &sigv4::Request {
            method: "POST",
            path: "/",
            query: &[],
            headers: &h,
            payload_hash: &sigv4::sha256_hex(body.as_bytes()),
        },
    );
    h.push(("authorization".into(), auth));
    h
}

/// What the server says of a refused call: the type after its namespace.
fn refusal(status: reqwest::StatusCode, text: &str) -> Error {
    let v: Value = serde_json::from_str(text).unwrap_or_default();
    let code = v["__type"].as_str().and_then(|t| t.rsplit('#').next());
    let message = v["message"].as_str().or_else(|| v["Message"].as_str());
    Error {
        code: Some(code.map_or_else(|| status.as_u16().to_string(), str::to_string)),
        message: message.map_or_else(|| format!("the server answered {status}"), str::to_string),
    }
}

/// Why no answer came, without reqwest's own sentence, which is the address.
fn unreachable(e: &reqwest::Error) -> String {
    let mut why: &dyn std::error::Error = e;
    while let Some(s) = why.source() {
        why = s;
    }
    format!("the server did not answer: {why}")
}

fn units(answer: &Value) -> f64 {
    answer["ConsumedCapacity"]["CapacityUnits"]
        .as_f64()
        .unwrap_or(0.0)
}

fn object(v: Value) -> Map<String, Value> {
    match v {
        Value::Object(o) => o,
        _ => Map::new(),
    }
}

/// The item as it is shown: its key first, the rest by name, since the
/// server keeps no order.
fn document(t: &Table, item: &Value) -> Document {
    let mut from = value::plain_item(item);
    let mut out = Map::new();
    for k in t.key.names() {
        if let Some(v) = from.shift_remove(k) {
            out.insert(k.into(), v);
        }
    }
    let mut rest: Vec<_> = from.into_iter().collect();
    rest.sort_by(|a, b| a.0.cmp(&b.0));
    out.extend(rest);
    as_document(t, out)
}

fn as_document(t: &Table, item: Map<String, Value>) -> Document {
    let id = t
        .key
        .names()
        .filter_map(|k| item.get(k))
        .map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_string))
        .collect::<Vec<_>>()
        .join(" / ");
    let json = Value::Object(item);
    // What a save compares with, since the server has no revision.
    let read = json.to_string();
    Document::new(json, id, Some(read))
}

/// Ask for some attributes only. The key comes along, to write the item back
/// by, and so does the key of the index that is read, to page by.
fn projection(
    body: &mut Map<String, Value>,
    t: &Table,
    index: Option<&str>,
    text: &str,
) -> Result<()> {
    let wanted = parse_object(text, "projection")?;
    if wanted.is_empty() {
        return Ok(());
    }
    if wanted
        .values()
        .any(|v| !matches!(v.as_i64(), Some(1)) && v != &json!(true))
    {
        return Err(Error::msg("a projection names what to show, each with 1"));
    }
    let mut names = object(body.remove("ExpressionAttributeNames").unwrap_or_default());
    let mut keys = keys_of(t, index);
    keys.retain(|k| !wanted.contains_key(*k));
    let mut list = Vec::new();
    for (i, k) in keys
        .into_iter()
        .chain(wanted.keys().map(String::as_str))
        .enumerate()
    {
        // A path's parts each have a name; a part is used once per place.
        let path: Vec<String> = k
            .split('.')
            .enumerate()
            .map(|(j, part)| {
                if let Some((have, _)) = names.iter().find(|(_, v)| *v == part) {
                    return have.clone();
                }
                let n = format!("#p{i}_{j}");
                names.insert(n.clone(), part.into());
                n
            })
            .collect();
        list.push(path.join("."));
    }
    body.insert("ExpressionAttributeNames".into(), names.into());
    body.insert("ProjectionExpression".into(), list.join(", ").into());
    body.remove("Select");
    Ok(())
}

impl DynamoStore {
    pub async fn connect(cfg: &ConnectConfig) -> Result<DynamoStore> {
        let url = cfg.url();
        let parsed = reqwest::Url::parse(&url)
            .map_err(|_| Error::msg("an endpoint starts with http:// or https://"))?;
        let host = parsed
            .host_str()
            .ok_or_else(|| Error::msg("this connection's endpoint has no host"))?;
        let host = parsed
            .port()
            .map_or_else(|| host.to_string(), |p| format!("{host}:{p}"));
        let http = reqwest::Client::builder()
            .connect_timeout(cfg.connect_timeout)
            .build()
            .map_err(|e| Error::msg(e.to_string()))?;
        let store = DynamoStore {
            http,
            cfg: cfg.clone(),
            url,
            host,
            tables: HashMap::new(),
            agreed: Default::default(),
        };
        store.call("ListTables", json!({"Limit": 1})).await?;
        Ok(store)
    }

    /// One signed call; one that was throttled is sent again.
    pub async fn call(&self, action: &str, body: impl Into<Value>) -> Result<Value> {
        let body = body.into().to_string();
        let mut wait = Duration::from_millis(200);
        loop {
            let date = amz_now();
            let mut r = self.http.post(&self.url);
            for (k, v) in headers(&self.cfg, &self.host, action, &date, &body) {
                if k != "host" {
                    r = r.header(k, v);
                }
            }
            let resp = r
                .body(body.clone())
                .send()
                .await
                .map_err(|e| Error::msg(unreachable(&e)))?;
            let status = resp.status();
            let text = resp.text().await.map_err(|e| Error::msg(e.to_string()))?;
            if status.is_success() {
                return serde_json::from_str(&text)
                    .map_err(|_| Error::msg("the server's answer is not DynamoDB's"));
            }
            let e = refusal(status, &text);
            // One that was throttled did nothing, so it can be sent again.
            let throttled = matches!(
                e.code.as_deref(),
                Some("ProvisionedThroughputExceededException" | "ThrottlingException")
            );
            if !throttled || wait > Duration::from_secs(3) {
                return Err(e);
            }
            tokio::time::sleep(wait).await;
            wait *= 2;
        }
    }

    async fn table(&mut self, name: &str) -> Result<Table> {
        if let Some(t) = self.tables.get(name) {
            return Ok(t.clone());
        }
        let answer = self
            .call("DescribeTable", json!({ "TableName": name }))
            .await?;
        let t = plan::table(&answer);
        self.tables.insert(name.into(), t.clone());
        Ok(t)
    }

    fn planned(t: &Table, q: &Query) -> Result<Plan> {
        let mut p = plan::plan(
            t,
            &parse_object(&q.filter, "filter")?,
            &parse_object(&q.sort, "sort")?,
        )?;
        if !p.partial {
            projection(&mut p.body, t, p.index.as_deref(), &q.projection)?;
        }
        Ok(p)
    }

    /// Refuse a Scan of a large table until it was agreed to.
    fn ask(&self, t: &Table, p: &Plan) -> Result<()> {
        if p.action != "Scan" || t.bytes <= LARGE || self.agreed.contains(&t.name) {
            return Ok(());
        }
        Err(Error::coded(LARGE_SCAN, "this reads the whole table"))
    }

    /// The whole items of a page read from an index that holds a part.
    async fn whole(&self, t: &Table, items: Vec<Value>, q: &Query) -> Result<(Vec<Value>, f64)> {
        let mut spent = 0.0;
        let mut have: HashMap<String, Value> = HashMap::new();
        let key_text = |item: &Value| -> String {
            t.key
                .names()
                .map(|k| item[k].to_string())
                .collect::<Vec<_>>()
                .join("\n")
        };
        for part in items.chunks(100) {
            let keys: Vec<Value> = part
                .iter()
                .map(|i| {
                    t.key
                        .names()
                        .map(|k| (k.to_string(), i[k].clone()))
                        .collect()
                })
                .collect();
            let mut ask = Map::from_iter([("Keys".to_string(), json!(keys))]);
            projection(&mut ask, t, None, &q.projection)?;
            let mut left = json!({ t.name.as_str(): ask });
            // The server may answer a part and give the rest back.
            let mut wait = Duration::from_millis(100);
            while left.as_object().is_some_and(|o| !o.is_empty()) {
                let a = self
                    .call(
                        "BatchGetItem",
                        json!({"RequestItems": left, "ReturnConsumedCapacity": "TOTAL"}),
                    )
                    .await?;
                spent += a["ConsumedCapacity"][0]["CapacityUnits"]
                    .as_f64()
                    .unwrap_or(0.0);
                for i in a["Responses"][&t.name].as_array().into_iter().flatten() {
                    have.insert(key_text(i), i.clone());
                }
                left = a["UnprocessedKeys"].clone();
                if left.as_object().is_some_and(|o| !o.is_empty()) {
                    tokio::time::sleep(wait).await;
                    wait = (wait * 2).min(Duration::from_secs(5));
                }
            }
        }
        // One deleted since the index was read is not there any more.
        let whole = items
            .iter()
            .filter_map(|i| have.remove(&key_text(i)))
            .collect();
        Ok((whole, spent))
    }

    fn writable(&self) -> Result<()> {
        if self.cfg.read_only {
            return Err(Error::msg("this connection is read-only"));
        }
        Ok(())
    }
}

/// The attributes of the table's key and of an index's, each once.
fn keys_of<'a>(t: &'a Table, index: Option<&str>) -> Vec<&'a str> {
    let mut keys: Vec<&str> = t.key.names().collect();
    let index = index.and_then(|n| t.indexes.iter().find(|i| i.name == n));
    for k in index.into_iter().flat_map(|i| i.key.names()) {
        if !keys.contains(&k) {
            keys.push(k);
        }
    }
    keys
}

/// Where a page that was cut short ended: its last item's keys.
fn ended_at(t: &Table, index: Option<&str>, item: &Value) -> Value {
    keys_of(t, index)
        .into_iter()
        .map(|k| (k.to_string(), item[k].clone()))
        .collect()
}

fn condition(e: Error, words: &str) -> Error {
    match e.code.as_deref() {
        Some("ConditionalCheckFailedException") => Error::msg(words),
        _ => e,
    }
}

#[async_trait]
impl DocStore for DynamoStore {
    fn kind(&self) -> StoreKind {
        StoreKind::Dynamo
    }

    /// The API's: the service has no other.
    fn version(&self) -> &str {
        "2012-08-10"
    }

    async fn databases(&mut self) -> Result<Vec<String>> {
        Ok(vec![self.cfg.region.clone()])
    }

    async fn containers(&mut self, _scope: &Scope) -> Result<Vec<ContainerInfo>> {
        let mut names: Vec<String> = Vec::new();
        let mut from = Value::Null;
        loop {
            let mut body = Map::new();
            if !from.is_null() {
                body.insert("ExclusiveStartTableName".into(), from);
            }
            let a = self.call("ListTables", body).await?;
            let list = a["TableNames"].as_array().into_iter().flatten();
            names.extend(list.filter_map(|n| n.as_str().map(str::to_string)));
            from = a["LastEvaluatedTableName"].clone();
            if from.is_null() {
                break;
            }
        }
        let this = &*self;
        let found: Vec<(String, Result<Value>)> = futures_util::stream::iter(names)
            .map(|n| async move {
                let a = this.call("DescribeTable", json!({ "TableName": n })).await;
                (n, a)
            })
            .buffered(AT_ONCE)
            .collect()
            .await;
        self.tables.clear();
        Ok(found
            .into_iter()
            .map(|(name, a)| {
                // A table one may list but not describe is still listed.
                let t = a.as_ref().ok().map(plan::table);
                let of = |k: &str| a.as_ref().ok().and_then(|a| a["Table"][k].as_u64());
                let info = ContainerInfo {
                    name: name.clone(),
                    kind: ContainerKind::Table,
                    count: of("ItemCount"),
                    size_bytes: of("TableSizeBytes"),
                    keys: t.as_ref().map(|t| KeyColumns {
                        partition: vec![t.key.hash.clone()],
                        clustering: t.key.range.clone().into_iter().collect(),
                    }),
                };
                if let Some(t) = t {
                    self.tables.insert(name, t);
                }
                info
            })
            .collect())
    }

    async fn find(&mut self, c: &ContainerRef, q: &Query) -> Result<(Vec<Document>, FindSummary)> {
        let started = Instant::now();
        let t = self.table(&c.name).await?;
        let mut p = Self::planned(&t, q)?;
        let limit = usize::try_from(q.limit).unwrap_or(0).max(1);
        // A filter is applied after the read, so a page of it may take the
        // whole table; without one a page reads what it shows, and ends with
        // the first answer that has items, which is 1 MB at most: opening a
        // table of large items is no scan of it.
        let filtered = p.body.contains_key("FilterExpression");
        if filtered {
            self.ask(&t, &p)?;
        } else {
            p.body.insert("Limit".into(), json!(limit));
        }
        let mut next = match &q.page {
            Some(bytes) => serde_json::from_slice(bytes)
                .map_err(|_| Error::msg("the page's place cannot be read"))?,
            None => Value::Null,
        };
        let (mut items, mut spent) = (Vec::new(), 0.0);
        loop {
            if !next.is_null() {
                p.body.insert("ExclusiveStartKey".into(), next);
            }
            let mut a = self.call(p.action, p.body.clone()).await?;
            spent += units(&a);
            next = a["LastEvaluatedKey"].take();
            if let Value::Array(list) = a["Items"].take() {
                items.extend(list);
            }
            if items.len() > limit {
                items.truncate(limit);
                next = ended_at(&t, p.index.as_deref(), &items[limit - 1]);
            }
            if next.is_null() || items.len() >= limit || (!filtered && !items.is_empty()) {
                break;
            }
        }
        if p.partial {
            let (whole, more) = self.whole(&t, items, q).await?;
            items = whole;
            spent += more;
        }
        let docs: Vec<Document> = items.iter().map(|i| document(&t, i)).collect();
        let summary = FindSummary {
            returned: docs.len(),
            elapsed: started.elapsed(),
            more: !next.is_null(),
            next_page: (!next.is_null()).then(|| next.to_string().into_bytes()),
            columns: t.key.names().map(str::to_string).collect(),
            keys: t.key.names().map(str::to_string).collect(),
            how: Some(How {
                scan: p.action == "Scan",
                index: p.index,
                units: spent,
            }),
        };
        Ok((docs, summary))
    }

    async fn read_batch(
        &mut self,
        c: &ContainerRef,
        q: &Query,
        from: Option<Value>,
        size: usize,
    ) -> Result<(Vec<Document>, Option<Value>)> {
        let t = self.table(&c.name).await?;
        let mut p = Self::planned(&t, q)?;
        p.body.insert("Limit".into(), json!(size));
        if let Some(from) = from {
            p.body.insert("ExclusiveStartKey".into(), from);
        }
        let mut a = self.call(p.action, p.body).await?;
        let mut items = match a["Items"].take() {
            Value::Array(list) => list,
            _ => Vec::new(),
        };
        if p.partial {
            items = self.whole(&t, items, q).await?.0;
        }
        let next = a["LastEvaluatedKey"].take();
        let docs = items.iter().map(|i| document(&t, i)).collect();
        Ok((docs, (!next.is_null()).then_some(next)))
    }

    async fn count(&mut self, c: &ContainerRef, filter: &str) -> Result<u64> {
        let t = self.table(&c.name).await?;
        let mut p = plan::plan(&t, &parse_object(filter, "filter")?, &Map::new())?;
        self.ask(&t, &p)?;
        p.body.insert("Select".into(), "COUNT".into());
        let mut n = 0;
        loop {
            let mut a = self.call(p.action, p.body.clone()).await?;
            n += a["Count"].as_u64().unwrap_or(0);
            let next = a["LastEvaluatedKey"].take();
            if next.is_null() {
                return Ok(n);
            }
            p.body.insert("ExclusiveStartKey".into(), next);
        }
    }

    async fn put(&mut self, c: &ContainerRef, doc: &Document, mode: PutMode) -> Result<Document> {
        self.writable()?;
        let t = self.table(&c.name).await?;
        let item = doc
            .json
            .as_object()
            .ok_or_else(|| Error::msg("an item is a JSON object"))?;
        match mode {
            PutMode::Insert => {
                plan::key_of(&t, item)?;
                let body = json!({
                    "TableName": t.name, "Item": value::typed_item(item)?,
                    "ConditionExpression": "attribute_not_exists(#k)",
                    "ExpressionAttributeNames": {"#k": t.key.hash},
                });
                self.call("PutItem", body)
                    .await
                    .map_err(|e| condition(e, "an item with this key is there already"))?;
            }
            PutMode::Replace { rev } => {
                let read = rev.ok_or_else(|| Error::msg("the item as it was read is missing"))?;
                let read = parse_object(&read, "item")?;
                if let Some(body) = plan::update(&t, &read, item)? {
                    self.call("UpdateItem", body).await.map_err(|e| {
                        condition(
                            e,
                            "the item has changed or gone since it was read; run the query again",
                        )
                    })?;
                }
            }
        }
        Ok(as_document(&t, item.clone()))
    }

    async fn delete(&mut self, c: &ContainerRef, doc: &Document) -> Result<()> {
        self.writable()?;
        let t = self.table(&c.name).await?;
        // The item as it was read, whatever was typed over it since.
        let read = parse_object(doc.rev.as_deref().unwrap_or_default(), "item")?;
        let body = json!({
            "TableName": t.name, "Key": plan::key_of(&t, &read)?,
            "ConditionExpression": "attribute_exists(#k)",
            "ExpressionAttributeNames": {"#k": t.key.hash},
        });
        self.call("DeleteItem", body)
            .await
            .map(|_| ())
            .map_err(|e| condition(e, "the item is gone already"))
    }

    async fn delete_many(
        &mut self,
        _c: &ContainerRef,
        _filter: &str,
        _dry_run: bool,
    ) -> Result<BulkSummary> {
        Err(Error::msg("DynamoDB deletes one item at a time"))
    }

    async fn indexes(&mut self, c: &ContainerRef) -> Result<Vec<IndexInfo>> {
        // Read again: one may have been made since.
        self.tables.remove(&c.name);
        let t = self.table(&c.name).await?;
        let line = |name: &str, key: &plan::Key, what: String| IndexInfo {
            name: name.into(),
            definition: format!("{} ({what})", key.names().collect::<Vec<_>>().join(", ")),
            unique: None,
            handle: None,
        };
        let mut out = vec![line("primary key", &t.key, "table".into())];
        out.extend(t.indexes.iter().map(|i| {
            let kind = if i.global { "global" } else { "local" };
            line(&i.name, &i.key, format!("{kind}, {}", i.projection))
        }));
        Ok(out)
    }

    fn agree_to_scan(&mut self, c: &ContainerRef) {
        self.agreed.insert(c.name.clone());
    }

    fn scan_bytes(&self, c: &ContainerRef) -> u64 {
        self.tables.get(&c.name).map_or(0, |t| t.bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> ConnectConfig {
        ConnectConfig {
            region: "us-east-1".into(),
            endpoint: String::new(),
            credentials: Credentials {
                access_key: "AKID".into(),
                secret_key: "SECRET".into(),
                session_token: Some("TOKEN".into()),
            },
            read_only: false,
            connect_timeout: Duration::from_secs(1),
        }
    }

    #[test]
    fn the_call_is_signed_for_its_action_and_region() {
        assert_eq!(cfg().url(), "https://dynamodb.us-east-1.amazonaws.com");
        let h = headers(&cfg(), "h", "ListTables", "20261227T000000Z", "{}");
        let of = |k: &str| h.iter().find(|(n, _)| n == k).unwrap().1.clone();
        assert_eq!(of("x-amz-target"), "DynamoDB_20120810.ListTables");
        let auth = of("authorization");
        assert!(
            auth.contains("AKID/20261227/us-east-1/dynamodb/aws4_request"),
            "{auth}"
        );
        assert!(
            auth.contains(
                "SignedHeaders=content-type;host;x-amz-date;x-amz-security-token;x-amz-target"
            ),
            "{auth}"
        );
        assert!(!format!("{:?}", cfg()).contains("SECRET"));
    }

    #[test]
    fn a_refusal_is_the_servers_words() {
        let e = refusal(
            reqwest::StatusCode::BAD_REQUEST,
            r#"{"__type":"com.amazonaws.dynamodb.v20120810#ResourceNotFoundException","Message":"no table"}"#,
        );
        assert_eq!(
            (e.code.as_deref(), e.message.as_str()),
            (Some("ResourceNotFoundException"), "no table")
        );
    }
}
