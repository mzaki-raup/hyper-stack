//! The Elasticsearch side of the Logs activity (docs/tools/elk.md §5): the
//! saved `elasticsearch` connection resolved into hs_core::elastic's
//! client, the search a source reads with, a hit turned into a record, and
//! the three reads - the first one, a Follow poll and a Load Older page.
//! The engine drives them and owns the window; nothing here knows a tab.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use chrono::DateTime;
use hs_core::Services;
use hs_core::elastic::{Elastic, ElasticConfig, ElasticFields, Hit, Page, SIGN_IN_IN_ADDRESS};
use hs_core::service_auth::AuthError;
use serde_json::{Map, Value, json};

use crate::parse::{self, Record};

/// The most History Lines one read asks for: Elasticsearch's default
/// `index.max_result_window`, the most one search returns. Deliberately
/// not the Grafana source's 5,000.
pub const MAX_LINES: u32 = 10_000;

/// What the first read covers, as the Grafana source's does.
pub const FIRST_WINDOW_MS: i64 = 24 * 60 * 60 * 1000;

/// The time field of a source that names none.
pub const DEFAULT_TIME_FIELD: &str = "@timestamp";

/// How many pages one Follow poll or one Load Older reads at most, so
/// neither runs on for as long as the index is written to.
pub const MAX_PAGES: usize = 20;

/// The fields a hit's text is taken from, in order.
const TEXT_FIELDS: [&str; 4] = ["message", "log", "msg", "event.original"];

/// The fields a hit's level is taken from, in order.
const LEVEL_FIELDS: [&str; 3] = ["log.level", "level", "severity"];

/// A saved `elasticsearch` profile resolved for the client. The profile,
/// the environment's variables and the vault are read here, on the
/// calling thread, so a locked vault is a sentence rather than a task
/// that never answers.
///
/// The client itself is built from this on the runtime
/// (`Elastic::new`): building it reads the profile's CA file, and a file
/// on a share that does not answer must not hold the window.
pub fn config(services: &Services, conn_id: &str) -> Result<ElasticConfig, String> {
    let Some(profile) = services.connections.read().by_id(conn_id).cloned() else {
        return Err(services.t("logs-no-profile"));
    };
    let envs = services.environments.read().clone();
    let env_id = profile.environment.clone();
    let lookup = move |v: &str| envs.substitute(v, env_id.as_deref(), &[]);
    ElasticFields::from_table(&profile.fields)
        .resolve(services.secrets.as_ref(), &lookup)
        .map_err(|e| match e {
            AuthError::VaultLocked => services.t("logs-vault-locked"),
            AuthError::Secret(why) if why == SIGN_IN_IN_ADDRESS => {
                services.t("conn-elastic-url-sign-in")
            }
            other => other.to_string(),
        })
}

/// The profile's Default Index Pattern, which the Add Source form starts
/// its Index Pattern with; empty when the profile names none.
pub fn default_index(services: &Services, conn_id: &str) -> String {
    services
        .connections
        .read()
        .by_id(conn_id)
        .map(|p| {
            ElasticFields::from_table(&p.fields)
                .index_pattern
                .trim()
                .to_string()
        })
        .unwrap_or_default()
}

/// Why a read failed. Our own conditions are named, so the tab words them
/// in its own language; the server's sentence is kept as it said it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// The pattern matches no index. The server answers that with no
    /// shards and no error, which would read as an empty log.
    NoIndex,
    /// The query starts with `{` and is not a JSON object.
    QueryNotJson(String),
    Said(String),
}

impl From<String> for Failure {
    fn from(e: String) -> Self {
        Failure::Said(e)
    }
}

impl Failure {
    /// The sentence the tab shows. It starts with words, never with the
    /// pattern or an address.
    pub fn sentence(&self, services: &Services, index: &str) -> String {
        match self {
            Failure::NoIndex => services
                .i18n
                .t_args("logs-elastic-no-index", &[("pattern", index)]),
            Failure::QueryNotJson(e) => services
                .i18n
                .t_args("logs-elastic-query-not-json", &[("error", e)]),
            Failure::Said(e) => e.clone(),
        }
    }
}

/// The query a source's text stands for: a Lucene query string, sent as
/// `query_string`; nothing, which matches everything; or, when it starts
/// with `{`, a Query DSL object sent as it is. A whole search body pasted
/// from elsewhere (`{"query": {...}}`) is read as its query.
pub fn user_query(text: &str) -> Result<Value, Failure> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(json!({ "match_all": {} }));
    }
    if !text.starts_with('{') {
        return Ok(json!({ "query_string": { "query": text } }));
    }
    let mut object = serde_json::from_str::<Map<String, Value>>(text)
        .map_err(|e| Failure::QueryNotJson(e.to_string()))?;
    if object.len() == 1 && matches!(object.get("query"), Some(Value::Object(_))) {
        return Ok(object.remove("query").unwrap_or_default());
    }
    Ok(Value::Object(object))
}

/// One key and its value as a JSON object: a field's name is data, not a
/// key the code knows.
fn object(key: &str, value: Value) -> Value {
    let mut map = Map::new();
    map.insert(key.to_string(), value);
    Value::Object(map)
}

/// Which side of a time a search reads, in epoch milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bound {
    /// At this time or after it.
    From(i64),
    /// Before this time.
    Before(i64),
}

/// What a source reads with: where, what, by which time field and how
/// many documents a page.
#[derive(Debug, Clone, PartialEq)]
pub struct Search {
    /// A name, a pattern or a data stream.
    pub index: String,
    /// The Query DSL object the source's text stands for.
    pub query: Value,
    pub time_field: String,
    /// History Lines, 1 to [`MAX_LINES`].
    pub size: usize,
}

impl Search {
    pub fn new(index: &str, query: &str, time_field: &str, lines: u32) -> Result<Search, Failure> {
        let time_field = time_field.trim();
        Ok(Search {
            index: index.trim().to_string(),
            query: user_query(query)?,
            time_field: if time_field.is_empty() {
                DEFAULT_TIME_FIELD.to_string()
            } else {
                time_field.to_string()
            },
            size: lines.clamp(1, MAX_LINES) as usize,
        })
    }

    /// A time bound on the time field, as a `range` query.
    fn range(&self, bound: Bound) -> Value {
        let (op, at) = match bound {
            Bound::From(at) => ("gte", at),
            Bound::Before(at) => ("lt", at),
        };
        let mut range = Map::new();
        range.insert(op.to_string(), json!(at));
        // Epoch milliseconds whatever format the field was mapped with.
        range.insert("format".to_string(), json!("epoch_millis"));
        object("range", object(&self.time_field, Value::Object(range)))
    }

    /// A search body: the query within the bound, sorted by the time
    /// field, `size` documents. The total is not counted; no read needs it.
    pub fn body(&self, bound: Bound, newest_first: bool, size: usize) -> Value {
        let order = if newest_first { "desc" } else { "asc" };
        json!({
            "size": size,
            "track_total_hits": false,
            "sort": [object(&self.time_field, json!({ "order": order }))],
            "query": { "bool": { "filter": [self.query, self.range(bound)] } },
        })
    }
}

/// A source's field by its dotted path.
fn field<'a>(fields: &'a [(String, String)], name: &str) -> Option<&'a str> {
    fields
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.as_str())
}

/// A `_source` flattened to dotted paths: an object's keys are joined to
/// its own, a text is itself, and anything else (a number, an array) is
/// its JSON. A null says nothing and is left out.
fn flatten(path: &str, value: &Value, out: &mut Vec<(String, String)>) {
    match value {
        Value::Object(map) => {
            for (k, v) in map {
                flatten(&format!("{path}.{k}"), v, out);
            }
        }
        Value::Null => {}
        Value::String(s) => out.push((path.to_string(), s.clone())),
        other => out.push((path.to_string(), other.to_string())),
    }
}

/// A hit's first sort value as epoch milliseconds; 0 for none. The server
/// sorts a `date` as milliseconds and a `date_nanos` as nanoseconds, and
/// never as seconds: a number is nanoseconds only when it is too large to
/// be milliseconds of any year a log has. A document without the field
/// sorts at the far end, below zero.
fn sort_millis(value: &Value) -> i64 {
    match value.as_i64() {
        Some(n) if n > 1_000_000_000_000_000 => n / 1_000_000,
        Some(n) if n > 0 => n,
        _ => 0,
    }
}

/// One hit as a record, and its time in epoch milliseconds (0 for none).
///
/// The text is the `message` field where there is one (else `log`, `msg`,
/// `event.original`, else the `_source` on one line); the time is the time
/// field as the server sorted by it; the fields are the `_source`
/// flattened, plus `_index` and `_id`; the level is `log.level`, `level`
/// or `severity` where present, else what the text itself says.
pub fn record_of(hit: &Hit, time_field: &str) -> (Record, i64) {
    let mut fields = Vec::new();
    if let Value::Object(source) = &hit.source {
        for (k, v) in source {
            flatten(k, v, &mut fields);
        }
    }
    let text = TEXT_FIELDS
        .iter()
        .find_map(|k| field(&fields, k).filter(|v| !v.trim().is_empty()))
        .map(str::to_string)
        .unwrap_or_else(|| hit.source.to_string());
    let mut rec = parse::parse(parse::Format::Auto, 0, &text);
    // A hit that was not sorted still has the field in its source.
    let sorted = hit.sort.first().map(sort_millis).unwrap_or(0);
    let at = if sorted > 0 {
        sorted
    } else {
        field(&fields, time_field)
            .and_then(parse::parse_timestamp)
            .map(|t| t.timestamp_millis())
            .unwrap_or(0)
    };
    if at > 0 {
        rec.ts = DateTime::from_timestamp_millis(at);
    }
    if let Some(level) = LEVEL_FIELDS
        .iter()
        .find_map(|k| field(&fields, k).and_then(parse::Level::parse))
    {
        rec.level = Some(level);
    }
    fields.push(("_index".to_string(), hit.index.clone()));
    fields.push(("_id".to_string(), hit.id.clone()));
    rec.fields = fields;
    (rec, at)
}

/// What tells two documents apart: a document always has both.
pub fn key_of(record: &Record) -> Option<(String, String)> {
    Some((
        record.field("_index")?.to_string(),
        record.field("_id")?.to_string(),
    ))
}

/// The date fields of a mapping answer (`GET /<index>/_mapping`), by
/// their dotted paths, across every index the pattern matched.
pub fn date_fields(mapping: &Value) -> Vec<String> {
    fn collect(prefix: &str, properties: &Value, out: &mut Vec<String>) {
        let Some(map) = properties.as_object() else {
            return;
        };
        for (name, field) in map {
            let path = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}.{name}")
            };
            if matches!(
                field.get("type").and_then(Value::as_str),
                Some("date" | "date_nanos")
            ) {
                out.push(path.clone());
            }
            if let Some(inner) = field.get("properties") {
                collect(&path, inner, out);
            }
        }
    }
    let mut out = Vec::new();
    for index in mapping.as_object().into_iter().flat_map(Map::values) {
        if let Some(properties) = index.pointer("/mappings/properties") {
            collect("", properties, &mut out);
        }
    }
    out.sort();
    out.dedup();
    out
}

/// An answer the reads can use: a pattern that matched no index is a
/// failure, though the server does not call it one.
///
/// Shards that failed while others answered are not: in a pattern such as
/// `logs-*` an index without the time field fails its shard, and the
/// others' documents are still the log. When every shard fails the server
/// refuses the search, and that is its own sentence.
fn checked(page: Page) -> Result<Page, Failure> {
    if page.shards == 0 {
        return Err(Failure::NoIndex);
    }
    Ok(page)
}

/// What a followed source remembers between reads.
#[derive(Debug, Default)]
pub struct Tail {
    /// Where the first read's window started, in epoch milliseconds.
    pub first_from: i64,
    /// The newest time read, in epoch milliseconds; 0 before any.
    pub newest: i64,
    /// The documents read at the newest millisecond and the one before
    /// it, by `_index` and `_id`: all the next poll's overlap can bring
    /// again, so the set stays as small as a burst.
    seen: HashMap<(String, String), i64>,
    /// Where the next poll starts instead of the overlap, after a page
    /// that held nothing new (see [`Tail::poll`]).
    skip: Option<Vec<Value>>,
}

impl Tail {
    /// The records of a page's hits that were not read before, in the
    /// page's order; the newest time moves forward.
    fn take(&mut self, hits: &[Hit], time_field: &str) -> Vec<Record> {
        let mut out = Vec::with_capacity(hits.len());
        for hit in hits {
            let key = (hit.index.clone(), hit.id.clone());
            if self.seen.contains_key(&key) {
                continue;
            }
            let (record, at) = record_of(hit, time_field);
            self.seen.insert(key, at);
            self.newest = self.newest.max(at);
            out.push(record);
        }
        let overlap = self.newest - 1;
        self.seen.retain(|_, at| *at >= overlap);
        out
    }

    /// The first read: the newest History Lines of the 24 hours before
    /// `now` (epoch milliseconds), oldest first.
    pub async fn first(
        client: &Elastic,
        search: &Search,
        now: i64,
    ) -> Result<(Tail, Vec<Record>), Failure> {
        let mut tail = Tail {
            first_from: now - FIRST_WINDOW_MS,
            ..Default::default()
        };
        let body = search.body(Bound::From(tail.first_from), true, search.size);
        let page = checked(client.search(&search.index, &body).await?)?;
        let mut records = tail.take(&page.hits, &search.time_field);
        records.reverse();
        Ok((tail, records))
    }

    /// One page of what arrived since: the documents from a millisecond
    /// before the newest one read, oldest first, less the ones already
    /// read. `true` when the page was full, so there may be more to ask
    /// for at once.
    ///
    /// The overlap means a burst within one millisecond is neither missed
    /// nor shown twice. Should more documents share that millisecond than
    /// a page holds, the page comes back full of documents already read;
    /// the next page then starts after it, rather than being that page
    /// again for ever.
    pub async fn poll(
        &mut self,
        client: &Elastic,
        search: &Search,
    ) -> Result<(Vec<Record>, bool), Failure> {
        let since = if self.newest > 0 {
            self.newest - 1
        } else {
            self.first_from
        };
        let mut body = search.body(Bound::From(since), false, search.size);
        if let Some(after) = self.skip.take() {
            body["search_after"] = Value::Array(after);
        }
        let page = checked(client.search(&search.index, &body).await?)?;
        let full = page.hits.len() >= search.size;
        let records = self.take(&page.hits, &search.time_field);
        if full && records.is_empty() {
            self.skip = page.hits.last().map(|h| h.sort.clone());
        }
        Ok((records, full))
    }
}

/// A point in time that is closed when the read that opened it ends -
/// also when that read is dropped part-way because its tab stopped.
struct Pit {
    client: Arc<Elastic>,
    id: Option<String>,
}

impl Pit {
    async fn close(mut self) {
        if let Some(id) = self.id.take() {
            // One that already expired is closed; nothing to say either way.
            let _ = self.client.close_pit(&id).await;
        }
    }
}

impl Drop for Pit {
    fn drop(&mut self) {
        let Some(id) = self.id.take() else {
            return;
        };
        let client = self.client.clone();
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                let _ = client.close_pit(&id).await;
            });
        }
    }
}

/// The page before `before` (epoch milliseconds), oldest first: up to
/// History Lines documents older than that, less the ones in `held`.
///
/// Inside a point in time where the server has one, so the page is not
/// skewed by documents indexed meanwhile; when the first search brings
/// documents already held, the next continues after its last hit
/// (`search_after`) until the page is full. A server without a point in
/// time is asked once, by time alone.
pub async fn older(
    client: &Arc<Elastic>,
    search: &Search,
    before: i64,
    held: &HashSet<(String, String)>,
) -> Result<Vec<Record>, Failure> {
    let mut pit = Pit {
        client: client.clone(),
        id: client.open_pit(&search.index).await?,
    };
    let mut out: Vec<Record> = Vec::new();
    let mut after: Option<Vec<Value>> = None;
    for _ in 0..MAX_PAGES {
        let want = search.size - out.len();
        let mut body = search.body(Bound::Before(before), true, want);
        if let Some(after) = after.take() {
            body["search_after"] = Value::Array(after);
        }
        let page = match &pit.id {
            Some(id) => client.search_pit(id, body).await?,
            None => client.search(&search.index, &body).await?,
        };
        // The server may hand back another id for the same point in time.
        if page.pit_id.is_some() {
            pit.id = page.pit_id.clone();
        }
        let page = match checked(page) {
            Ok(page) => page,
            // Nothing matches any more: nothing older, not a failure.
            Err(Failure::NoIndex) => break,
            Err(e) => {
                pit.close().await;
                return Err(e);
            }
        };
        for hit in &page.hits {
            if !held.contains(&(hit.index.clone(), hit.id.clone())) {
                out.push(record_of(hit, &search.time_field).0);
            }
        }
        let last = page.hits.last().map(|h| h.sort.clone());
        if page.hits.len() < want || out.len() >= search.size || pit.id.is_none() {
            break;
        }
        after = last;
    }
    pit.close().await;
    out.reverse();
    Ok(out)
}

/// What Test Connection says of a source: how many documents the query
/// matches, and how many of them the first read's window holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Count {
    pub total: u64,
    /// The server stopped counting: `total` is a lower bound.
    pub at_least: bool,
    /// Those in the 24 hours before now.
    pub recent: u64,
}

/// Run the source's query once, counting and reading nothing.
pub async fn count(client: &Elastic, search: &Search, now: i64) -> Result<Count, Failure> {
    let recent = search.range(Bound::From(now - FIRST_WINDOW_MS));
    let body = json!({
        "size": 0,
        "track_total_hits": true,
        "query": search.query,
        "aggs": { "recent": { "filter": recent } },
    });
    let page = checked(client.search(&search.index, &body).await?)?;
    Ok(Count {
        total: page.total,
        at_least: page.total_is_lower_bound,
        recent: page
            .aggregations
            .pointer("/recent/doc_count")
            .and_then(Value::as_u64)
            .unwrap_or(0),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(source: Value, sort: Value) -> Hit {
        Hit {
            index: "hs-logs".into(),
            id: "log-0001".into(),
            score: None,
            source,
            sort: sort.as_array().cloned().unwrap_or_default(),
        }
    }

    /// A hit of the bench's `hs-logs`: the message is the text, the time
    /// is the sort value, the level is the `level` field, and the source
    /// is the fields with `_index` and `_id` after them.
    #[test]
    fn a_hit_becomes_a_record_with_its_time_level_and_fields() {
        let h = hit(
            json!({ "@timestamp": "2026-11-06T23:43:42Z", "app": "payments", "level": "WARN",
                    "message": "payment 1011 authorised", "host": "payments-3" }),
            json!([1794008622000i64]),
        );
        let (r, at) = record_of(&h, "@timestamp");
        assert_eq!(r.raw, "payment 1011 authorised");
        assert_eq!(at, 1_794_008_622_000);
        assert_eq!(r.ts.map(|t| t.timestamp_millis()), Some(at));
        assert_eq!(r.level, Some(parse::Level::Warn));
        assert_eq!(r.field("app"), Some("payments"));
        assert_eq!(r.field("@timestamp"), Some("2026-11-06T23:43:42Z"));
        assert_eq!(
            &r.fields[r.fields.len() - 2..],
            [
                ("_index".to_string(), "hs-logs".to_string()),
                ("_id".to_string(), "log-0001".to_string())
            ]
        );
        assert_eq!(key_of(&r), Some(("hs-logs".into(), "log-0001".into())));
    }

    /// The text falls back from `message` to `log`, `msg`,
    /// `event.original` and at last the whole source on one line.
    #[test]
    fn the_text_is_the_first_of_the_message_fields_that_is_there() {
        let text = |source: Value| record_of(&hit(source, json!([])), "@timestamp").0.raw;
        assert_eq!(text(json!({ "message": "m", "log": "l", "msg": "x" })), "m");
        assert_eq!(
            text(json!({ "message": "  ", "log": "l", "msg": "x" })),
            "l"
        );
        assert_eq!(
            text(json!({ "msg": "x", "event": { "original": "o" } })),
            "x"
        );
        assert_eq!(text(json!({ "event": { "original": "o" } })), "o");
        // ECS keeps an object under `log`: it is not the text.
        assert_eq!(
            text(json!({ "log": { "level": "info" }, "event": { "original": "o" } })),
            "o"
        );
        assert_eq!(
            text(json!({ "status": 500, "path": "/pay" })),
            r#"{"path":"/pay","status":500}"#
        );
    }

    /// `log.level`, then `level`, then `severity`; without any, the text's
    /// own word, as for any log line.
    #[test]
    fn the_level_is_the_level_field_else_what_the_text_says() {
        let level = |source: Value| record_of(&hit(source, json!([])), "@timestamp").0.level;
        assert_eq!(
            level(json!({ "log": { "level": "error" }, "level": "info", "message": "x" })),
            Some(parse::Level::Error)
        );
        assert_eq!(
            level(json!({ "level": "debug", "severity": "fatal", "message": "x" })),
            Some(parse::Level::Debug)
        );
        assert_eq!(
            level(json!({ "severity": "WARNING", "message": "x" })),
            Some(parse::Level::Warn)
        );
        assert_eq!(
            level(json!({ "message": "ERROR order 12 failed" })),
            Some(parse::Level::Error)
        );
        assert_eq!(level(json!({ "message": "order 12 created" })), None);
    }

    /// A nested source is flattened to dotted paths; an array and a
    /// number are their JSON; a null is left out.
    #[test]
    fn a_nested_source_is_flattened_to_dotted_paths() {
        let h = hit(
            json!({
                "message": "pod started",
                "host": { "name": "node-1", "ip": ["10.0.0.5", "fe80::1"] },
                "kubernetes": { "pod": { "name": "web-0", "uid": null }, "labels": { "app": "web" } },
                "http": { "response": { "status_code": 200 } },
                "tags": [],
            }),
            json!([]),
        );
        let (r, _) = record_of(&h, "@timestamp");
        assert_eq!(r.field("host.name"), Some("node-1"));
        assert_eq!(r.field("host.ip"), Some(r#"["10.0.0.5","fe80::1"]"#));
        assert_eq!(r.field("kubernetes.pod.name"), Some("web-0"));
        assert_eq!(r.field("kubernetes.labels.app"), Some("web"));
        assert_eq!(r.field("http.response.status_code"), Some("200"));
        assert_eq!(r.field("kubernetes.pod.uid"), None);
        assert_eq!(r.field("kubernetes"), None, "an object is its leaves");
    }

    /// A date sorts as milliseconds and a date_nanos as nanoseconds; a hit
    /// with no sort value is dated by the field in its source, and one
    /// with neither has no time.
    #[test]
    fn a_hits_time_is_read_however_the_server_gives_it() {
        let at = |source: Value, sort: Value| record_of(&hit(source, sort), "event.created").1;
        assert_eq!(at(json!({}), json!([1794008622000i64])), 1_794_008_622_000);
        assert_eq!(
            at(json!({}), json!([1794008622000123456i64])),
            1_794_008_622_000
        );
        assert_eq!(
            at(
                json!({ "event": { "created": "2026-11-06T23:43:42Z" } }),
                json!([])
            ),
            1_794_008_622_000
        );
        // A document without the field sorts at the far end.
        assert_eq!(at(json!({}), json!([i64::MIN])), 0);
        let (r, _) = record_of(&hit(json!({ "message": "x" }), json!([])), "@timestamp");
        assert_eq!(r.ts, None);
    }

    #[test]
    fn a_query_is_a_lucene_string_nothing_or_query_dsl() {
        assert_eq!(user_query("  "), Ok(json!({ "match_all": {} })));
        assert_eq!(
            user_query("level:error AND service:orders"),
            Ok(json!({ "query_string": { "query": "level:error AND service:orders" } }))
        );
        // A text that starts with a brace is sent as it is.
        assert_eq!(
            user_query(r#" {"term": {"level": "ERROR"}} "#),
            Ok(json!({ "term": { "level": "ERROR" } }))
        );
        // A whole body pasted from elsewhere is read as its query.
        assert_eq!(
            user_query(r#"{"query": {"match": {"message": "refund"}}}"#),
            Ok(json!({ "match": { "message": "refund" } }))
        );
        assert!(matches!(
            user_query(r#"{"term": "#),
            Err(Failure::QueryNotJson(_))
        ));
    }

    /// The first read's body, and the two others' bounds: newest first
    /// from a time on, oldest first for a poll, before a time for Load
    /// Older; always the source's query inside a filter with the range.
    #[test]
    fn a_search_body_is_the_query_within_its_time_bound() {
        let s = Search::new(" hs-logs ", "level:ERROR", " ", 50_000).expect("search");
        assert_eq!(s.index, "hs-logs");
        assert_eq!(s.time_field, "@timestamp");
        assert_eq!(s.size, 10_000, "History Lines stop at the result window");
        assert_eq!(Search::new("x", "", "ts", 0).expect("search").size, 1);
        assert_eq!(
            s.body(Bound::From(1_000), true, s.size),
            json!({
                "size": 10_000,
                "track_total_hits": false,
                "sort": [{ "@timestamp": { "order": "desc" } }],
                "query": { "bool": { "filter": [
                    { "query_string": { "query": "level:ERROR" } },
                    { "range": { "@timestamp": { "gte": 1_000, "format": "epoch_millis" } } }
                ] } }
            })
        );
        let older = s.body(Bound::Before(2_000), true, 25);
        assert_eq!(older["size"], json!(25));
        assert_eq!(
            older.pointer("/query/bool/filter/1/range/@timestamp"),
            Some(&json!({ "lt": 2_000, "format": "epoch_millis" }))
        );
        let poll = s.body(Bound::From(3_000), false, 10);
        assert_eq!(poll["sort"], json!([{ "@timestamp": { "order": "asc" } }]));
    }

    #[test]
    fn the_date_fields_of_a_mapping_are_listed_by_their_paths() {
        let mapping = json!({
            "logs-2026.11": { "mappings": { "properties": {
                "@timestamp": { "type": "date" },
                "message": { "type": "text", "fields": { "keyword": { "type": "keyword" } } },
                "event": { "properties": {
                    "created": { "type": "date_nanos" },
                    "kind": { "type": "keyword" } } }
            } } },
            "logs-2026.12": { "mappings": { "properties": {
                "@timestamp": { "type": "date" },
                "ingested": { "type": "date" }
            } } },
            "empty": { "mappings": {} }
        });
        assert_eq!(
            date_fields(&mapping),
            ["@timestamp", "event.created", "ingested"]
        );
        assert!(date_fields(&json!({})).is_empty());
    }

    /// The overlap brings the newest millisecond's documents again: they
    /// are dropped by `_index` and `_id`, and the set that remembers them
    /// keeps only what the next overlap can bring.
    #[test]
    fn a_document_read_twice_is_dropped_by_index_and_id() {
        let doc = |index: &str, id: &str, at: i64| Hit {
            index: index.into(),
            id: id.into(),
            score: None,
            source: json!({ "message": "same line" }),
            sort: vec![json!(at)],
        };
        let mut tail = Tail::default();
        let first = tail.take(
            &[
                doc("a", "1", 1_000),
                doc("a", "2", 5_000),
                doc("a", "3", 5_000),
            ],
            "@timestamp",
        );
        assert_eq!(first.len(), 3);
        assert_eq!(tail.newest, 5_000);
        assert_eq!(tail.seen.len(), 2, "only the newest millisecond's are kept");
        // The same line in another document, and the same id in another
        // index, are documents of their own.
        let again = tail.take(
            &[
                doc("a", "2", 5_000),
                doc("a", "3", 5_000),
                doc("a", "4", 5_000),
                doc("b", "2", 5_000),
                doc("a", "5", 5_001),
            ],
            "@timestamp",
        );
        assert_eq!(again.len(), 3);
        assert_eq!(tail.newest, 5_001);
    }
}
