//! The Elasticsearch side of the Logs activity (docs/tools/elk.md §5): the
//! saved `elasticsearch` connection resolved into hs_core::elastic's
//! client, the search a source reads with, a hit turned into a record, and
//! the three reads - the first one, a Follow poll and a Load Older page.
//! The engine drives them and owns the window; nothing here knows a tab.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use chrono::DateTime;
use hs_core::Services;
use hs_core::elastic::kibana::{DiscoverTime, Kibana, KibanaConfig, Saved, data_view_for};
use hs_core::elastic::{
    Elastic, ElasticConfig, ElasticFields, Hit, Page, PitApi, SIGN_IN_IN_ADDRESS,
};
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

/// The most `from` + `size` a search may ask for: Elasticsearch's default
/// `index.max_result_window`. Paging inside one millisecond stops there.
pub const RESULT_WINDOW: usize = 10_000;

/// How far before the newest line each Follow interval reads again, in
/// milliseconds. A document becomes searchable some time after its own
/// timestamp; one that is up to this late is still shown.
pub const LAG_MS: i64 = 30_000;

/// How many documents one page of a Follow interval asks for. History
/// Lines sizes the first read and Load Older, not this.
pub const POLL_PAGE: usize = 500;

/// How many pages one Follow interval or one Load Older reads at most, so
/// neither runs on for as long as the index is written to: an interval
/// brings 10,000 documents at most, and the next goes on from there.
pub const MAX_PAGES: usize = 20;

/// How many documents Follow remembers, to drop them when the lag window
/// brings them again. Past this the window is shortened, not the memory
/// grown.
pub const MAX_SEEN: usize = 100_000;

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
        .map_err(|e| auth_sentence(services, &e))
}

/// Why an Elasticsearch profile could not be resolved, in the reader's
/// language (review of 2026-12-04: an undefined variable was shown in the
/// client's English). What the vault itself said is shown as it said it.
pub fn auth_sentence(services: &Services, e: &AuthError) -> String {
    use hs_core::elastic::{ADDRESS_SCHEME, ENTER_API_KEY, ENTER_TOKEN, ENTER_USERNAME};
    match e {
        AuthError::VaultLocked => services.t("logs-vault-locked"),
        AuthError::MissingVariables(v) => services
            .i18n
            .t_args("logs-missing-vars", &[("names", &v.join(", "))]),
        AuthError::Secret(why) => match why.as_str() {
            SIGN_IN_IN_ADDRESS => services.t("conn-elastic-url-sign-in"),
            ENTER_USERNAME => services.t("logs-elastic-enter-user"),
            ENTER_TOKEN => services.t("logs-elastic-enter-token"),
            ENTER_API_KEY => services.t("logs-elastic-enter-api-key"),
            ADDRESS_SCHEME => services.t("logs-elastic-scheme"),
            other => hs_core::fmt::sentence(other),
        },
    }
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
    /// No index of the pattern has this time field. The server is not
    /// asked to fail for it (an index of a pattern may well lack the
    /// field), so an empty first read asks the mapping instead.
    NoTimeField(String),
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
            Failure::NoTimeField(field) => services.i18n.t_args(
                "logs-elastic-no-time-field",
                &[("pattern", index), ("field", field)],
            ),
            Failure::Said(e) => e.clone(),
        }
    }
}

/// The query a source's text stands for, read as the Search tab's quick
/// bar reads it (`hs_core::elastic::user_query`): a Lucene query string,
/// nothing, a Query DSL object, or a whole search body pasted from
/// elsewhere, which is read as its query - the source sets its own size,
/// sort and time range.
pub fn user_query(text: &str) -> Result<Value, Failure> {
    hs_core::elastic::user_query(text).map_err(Failure::QueryNotJson)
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
    /// Within this one millisecond.
    At(i64),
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
        let mut range = Map::new();
        match bound {
            Bound::From(at) => range.insert("gte".to_string(), json!(at)),
            Bound::Before(at) => range.insert("lt".to_string(), json!(at)),
            Bound::At(at) => {
                range.insert("gte".to_string(), json!(at));
                range.insert("lt".to_string(), json!(at + 1))
            }
        };
        // Epoch milliseconds whatever format the field was mapped with.
        range.insert("format".to_string(), json!("epoch_millis"));
        object("range", object(&self.time_field, Value::Object(range)))
    }

    /// A search body: the query within the bound, sorted by the time
    /// field, `size` documents. The total is not counted; no read needs it.
    ///
    /// The sort names the field's type for an index that does not map it
    /// (`unmapped_type`). Without that, such an index fails its shard on
    /// every search of a pattern it is part of - `logs-*` with one index
    /// of another shape - and the answer is partial for ever, though
    /// nothing is missing: an index without the field has no document the
    /// time range could match.
    pub fn body(&self, bound: Bound, newest_first: bool, size: usize) -> Value {
        let order = if newest_first { "desc" } else { "asc" };
        let by_time = json!({ "order": order, "unmapped_type": "date" });
        json!({
            "size": size,
            "track_total_hits": false,
            "sort": [object(&self.time_field, by_time)],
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

/// What a read says beside its records: an answer that is only part of
/// what matches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Partial {
    /// Some shards failed while the rest answered; the first one's reason
    /// (empty when the server gave none).
    Shards(String),
    /// The search ran out of time before every shard had answered.
    TimedOut,
}

impl Partial {
    fn of(page: &Page) -> Option<Partial> {
        if page.failed_shards > 0 || page.shard_failure.is_some() {
            Some(Partial::Shards(
                page.shard_failure.clone().unwrap_or_default(),
            ))
        } else if page.timed_out {
            Some(Partial::TimedOut)
        } else {
            None
        }
    }

    /// The note the status line shows, in the tab's language.
    pub fn sentence(&self, services: &Services) -> String {
        match self {
            Partial::Shards(why) if why.is_empty() => services.t("logs-elastic-partial-unsaid"),
            Partial::Shards(why) => services
                .i18n
                .t_args("logs-elastic-partial", &[("reason", why)]),
            Partial::TimedOut => services.t("logs-elastic-timed-out"),
        }
    }
}

/// An answer the reads can use: a pattern that matched no index is a
/// failure, though the server does not call it one. A partial answer is
/// not - what came is the log - but it is said ([`Partial`]).
fn checked(page: Page) -> Result<Page, Failure> {
    if page.shards == 0 {
        return Err(Failure::NoIndex);
    }
    Ok(page)
}

/// A hit's time in epoch milliseconds, as the server sorted it.
fn hit_millis(hit: &Hit) -> i64 {
    hit.sort.first().map(sort_millis).unwrap_or(0)
}

/// Where a read in time order continues.
///
/// Sorted by time alone, two documents of one millisecond have no order
/// the next request could name, so a page that ends inside a millisecond
/// is continued *inside* it, by count (`from`), and only then past it.
/// That reaches every document of a crowded millisecond - a whole second
/// of them, where times are kept to the second - as long as they fit the
/// server's result window. Inside a point in time Elasticsearch adds a
/// tiebreaker to every hit's sort, and `search_after` continues exactly.
#[derive(Debug, Clone, PartialEq)]
enum Cursor {
    /// From a time bound: the start of a read, or past a millisecond that
    /// is done.
    Bound(Bound),
    /// Inside the millisecond `at`, past its first `from` documents.
    Inside { at: i64, from: usize },
    /// After a hit, by its whole sort: a time and the server's tiebreaker.
    After { bound: Bound, sort: Vec<Value> },
}

/// One page of a read in time order, and where the read goes on.
struct Step {
    hits: Vec<Hit>,
    /// `None` when the read reached its end.
    next: Option<Cursor>,
    partial: Option<Partial>,
    /// A millisecond held more documents than the result window reaches,
    /// and the rest of it was passed over.
    passed_over: bool,
    /// The point in time's id for the next page, when the server gave one.
    pit_id: Option<String>,
}

/// Read one page at `cursor`: `size` documents at most, newest first or
/// oldest first, inside the point in time `pit` when there is one.
async fn step(
    client: &Elastic,
    search: &Search,
    pit: Option<&str>,
    cursor: &Cursor,
    newest_first: bool,
    size: usize,
) -> Result<Step, Failure> {
    // Past a millisecond, in the read's direction.
    let past = |at: i64| {
        Cursor::Bound(if newest_first {
            Bound::Before(at)
        } else {
            Bound::From(at + 1)
        })
    };
    let (body, want) = match cursor {
        Cursor::Bound(bound) => (search.body(*bound, newest_first, size), size),
        Cursor::After { bound, sort } => {
            let mut body = search.body(*bound, newest_first, size);
            body["search_after"] = Value::Array(sort.clone());
            (body, size)
        }
        Cursor::Inside { at, from } => {
            let want = size.min(RESULT_WINDOW.saturating_sub(*from));
            if want == 0 {
                return Ok(Step {
                    hits: Vec::new(),
                    next: Some(past(*at)),
                    partial: None,
                    passed_over: true,
                    pit_id: None,
                });
            }
            let mut body = search.body(Bound::At(*at), newest_first, want);
            body["from"] = json!(from);
            (body, want)
        }
    };
    let page = match pit {
        Some(id) => client.search_pit(id, body).await?,
        None => client.search(&search.index, &body).await?,
    };
    let page = checked(page)?;
    let partial = Partial::of(&page);
    let next = if page.hits.len() < want {
        match cursor {
            // That millisecond is done; the read goes on past it.
            Cursor::Inside { at, .. } => Some(past(*at)),
            _ => None,
        }
    } else {
        match (cursor, page.hits.last()) {
            (Cursor::Inside { at, from }, _) => Some(Cursor::Inside {
                at: *at,
                from: from + page.hits.len(),
            }),
            (Cursor::Bound(bound) | Cursor::After { bound, .. }, Some(last))
                if last.sort.len() > 1 =>
            {
                Some(Cursor::After {
                    bound: *bound,
                    sort: last.sort.clone(),
                })
            }
            (_, Some(last)) => {
                // The page ends inside this millisecond, having taken
                // this many of its documents.
                let at = hit_millis(last);
                let taken = page
                    .hits
                    .iter()
                    .rev()
                    .take_while(|h| hit_millis(h) == at)
                    .count();
                (at > 0).then_some(Cursor::Inside { at, from: taken })
            }
            (_, None) => None,
        }
    };
    Ok(Step {
        hits: page.hits,
        next,
        partial,
        passed_over: false,
        pit_id: page.pit_id,
    })
}

/// Whether any index of a mapping answer maps `field` (a dotted path).
/// An answer that names no index says nothing either way.
fn maps_field(mapping: &Value, field: &str) -> bool {
    let Some(indices) = mapping.as_object().filter(|m| !m.is_empty()) else {
        return true;
    };
    indices.values().any(|index| {
        let mut properties = index.pointer("/mappings/properties");
        let mut parts = field.split('.').peekable();
        while let Some(part) = parts.next() {
            let Some(node) = properties.and_then(|p| p.get(part)) else {
                return false;
            };
            if parts.peek().is_none() {
                return true;
            }
            properties = node.get("properties").or_else(|| node.get("fields"));
        }
        false
    })
}

/// What one read brought.
#[derive(Debug, Default, PartialEq)]
pub struct Read {
    /// The records not read before, oldest first.
    pub records: Vec<Record>,
    /// The read did not reach its end: there is more to ask for at once.
    pub more: bool,
    /// The answer was only part of what matches.
    pub partial: Option<Partial>,
    /// Documents of a millisecond too crowded to reach were passed over.
    pub passed_over: bool,
    /// The window Follow re-reads was shortened to bound what it remembers.
    pub shortened: bool,
}

/// What a followed source remembers between reads.
///
/// Follow does not read "after the newest line": a document becomes
/// searchable some time after its own timestamp - shards refresh a second
/// apart, shippers batch, several hosts ship at once - so one that is
/// older than the newest line held can still appear. Each interval
/// therefore reads again from [`LAG_MS`] before the newest line (or
/// before now, when a line is dated in the future), and drops what it
/// already read by `_index` and `_id`.
#[derive(Debug, Default)]
pub struct Tail {
    /// Where the first read's window started, in epoch milliseconds.
    pub first_from: i64,
    /// The newest time read by a read that was whole, in epoch
    /// milliseconds; 0 before any. A partial answer does not move it.
    pub newest: i64,
    /// The lowest time Follow reads from: the oldest line of a first
    /// read that was cut at History Lines (what is older is Load Older's),
    /// raised when the documents remembered pass [`MAX_SEEN`].
    floor: i64,
    /// The documents read at or after the time the next interval starts
    /// from, by `_index` and `_id`, with their times: all a re-read of
    /// the lag window can bring again.
    seen: HashMap<(String, String), i64>,
    /// Where the read under way continues; `None` between two reads.
    cursor: Option<Cursor>,
    /// The newest time any read has seen - `newest` takes it when a read
    /// ends whole - and whether a page of the read under way was partial.
    reading_newest: i64,
    reading_partial: bool,
}

impl Tail {
    /// Where an interval's read starts: [`LAG_MS`] before the newest line
    /// read - before now, should that line be dated in the future - and
    /// never below the floor.
    fn since(&self, now: i64) -> i64 {
        let lagged = if self.newest > 0 {
            self.newest.min(now) - LAG_MS
        } else {
            self.first_from
        };
        lagged.max(self.floor)
    }

    /// How many documents are remembered for the dedupe.
    pub fn remembered(&self) -> usize {
        self.seen.len()
    }

    /// The records of a page's hits that were not read before, in the
    /// page's order.
    fn take(&mut self, hits: &[Hit], time_field: &str) -> Vec<Record> {
        let mut out = Vec::with_capacity(hits.len());
        for hit in hits {
            let key = (hit.index.clone(), hit.id.clone());
            if self.seen.contains_key(&key) {
                continue;
            }
            let (record, at) = record_of(hit, time_field);
            self.seen.insert(key, at);
            self.reading_newest = self.reading_newest.max(at);
            out.push(record);
        }
        out
    }

    /// Keep what is remembered within [`MAX_SEEN`]: when it is passed, the
    /// floor is raised to the time above which that many documents are
    /// left, and what is below it is forgotten - and no longer re-read.
    /// `true` when the floor moved.
    fn bound_seen(&mut self) -> bool {
        if self.seen.len() <= MAX_SEEN {
            return false;
        }
        let mut times: Vec<i64> = self.seen.values().copied().collect();
        times.sort_unstable();
        // Everything after this time is at most MAX_SEEN documents.
        let cut = times[times.len() - MAX_SEEN - 1];
        self.floor = self.floor.max(cut + 1);
        let floor = self.floor;
        self.seen.retain(|_, at| *at >= floor);
        true
    }

    /// A read reached its end: the newest time moves, unless the read was
    /// partial, and what the next read cannot bring again is forgotten.
    fn finish(&mut self, now: i64) {
        if !self.reading_partial {
            self.newest = self.newest.max(self.reading_newest);
        }
        self.reading_partial = false;
        let since = self.since(now);
        // A document dated after now is kept: it is above any `since`.
        self.seen.retain(|_, at| *at >= since);
    }

    /// The first read: the newest History Lines of the 24 hours before
    /// `now` (epoch milliseconds), oldest first.
    pub async fn first(
        client: &Elastic,
        search: &Search,
        now: i64,
    ) -> Result<(Tail, Read), Failure> {
        let first_from = now - FIRST_WINDOW_MS;
        let mut tail = Tail {
            first_from,
            floor: first_from,
            ..Default::default()
        };
        let body = search.body(Bound::From(first_from), true, search.size);
        let page = checked(client.search(&search.index, &body).await?)?;
        if page.hits.is_empty() {
            // Nothing in the window. A shard with nothing in the range is
            // skipped before the query is parsed, so a query the server
            // cannot parse reads the same (BUG-0135): ask it alone, cheaply,
            // and its refusal is the read's.
            let probe = json!({
                "size": 0,
                "track_total_hits": false,
                "terminate_after": 1,
                "query": search.query,
            });
            checked(client.search(&search.index, &probe).await?)?;
            // A time field no index of the pattern
            // has reads the same, since an index without it is not an
            // error (see `Search::body`): ask, and say so. A mapping that
            // cannot be read leaves the window simply empty.
            if let Ok(mapping) = client.mapping(&search.index).await
                && !maps_field(&mapping, &search.time_field)
            {
                return Err(Failure::NoTimeField(search.time_field.clone()));
            }
        }
        let partial = Partial::of(&page);
        tail.reading_partial = partial.is_some();
        let mut records = tail.take(&page.hits, &search.time_field);
        records.reverse();
        // Cut at History Lines: the oldest line's millisecond and what is
        // before it are Load Older's to bring, not Follow's.
        if page.hits.len() >= search.size
            && let Some(oldest) = page.hits.last().map(hit_millis).filter(|at| *at > 0)
        {
            tail.floor = oldest + 1;
        }
        let shortened = tail.bound_seen();
        tail.finish(now);
        Ok((
            tail,
            Read {
                records,
                more: false,
                partial,
                passed_over: false,
                shortened,
            },
        ))
    }

    /// One page of an interval's read: the documents from [`LAG_MS`]
    /// before the newest line, oldest first, [`POLL_PAGE`] at a time,
    /// less the ones already read. `more` says the read is not at its
    /// end; the next call goes on from where this one stopped, in this
    /// interval or the next.
    pub async fn poll(
        &mut self,
        client: &Elastic,
        search: &Search,
        now: i64,
    ) -> Result<Read, Failure> {
        let cursor = match self.cursor.take() {
            Some(cursor) => cursor,
            None => {
                self.reading_partial = false;
                Cursor::Bound(Bound::From(self.since(now)))
            }
        };
        let step = match step(client, search, None, &cursor, false, POLL_PAGE).await {
            Ok(step) => step,
            Err(e) => {
                // The read is taken up again where it failed.
                self.cursor = Some(cursor);
                return Err(e);
            }
        };
        self.reading_partial |= step.partial.is_some();
        let records = self.take(&step.hits, &search.time_field);
        let shortened = self.bound_seen();
        let more = step.next.is_some();
        self.cursor = step.next;
        if !more {
            self.finish(now);
        }
        Ok(Read {
            records,
            more,
            partial: step.partial,
            passed_over: step.passed_over,
            shortened,
        })
    }
}

/// A point in time that is closed when the read that opened it ends -
/// also when that read is dropped part-way because its tab stopped.
struct Pit {
    client: Arc<Elastic>,
    api: PitApi,
    id: Option<String>,
}

impl Pit {
    async fn close(mut self) {
        if let Some(id) = self.id.take() {
            // One that already expired is closed; nothing to say either way.
            let _ = self.client.close_pit_as(self.api, &id).await;
        }
    }
}

impl Drop for Pit {
    fn drop(&mut self) {
        let Some(id) = self.id.take() else {
            return;
        };
        let (client, api) = (self.client.clone(), self.api);
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                let _ = client.close_pit_as(api, &id).await;
            });
        }
    }
}

/// Open a point in time for a Load Older, without asking the cluster's
/// root which product this is: a key that may search an index may not
/// read `GET /`. `known` is what an earlier Load Older of this tab found;
/// with nothing known, each product's spelling is tried, and a server
/// that refuses both has none.
async fn open_pit(
    client: &Arc<Elastic>,
    index: &str,
    known: Option<Option<PitApi>>,
) -> Result<Option<Pit>, Failure> {
    let spellings: &[PitApi] = match &known {
        Some(None) => &[],
        Some(Some(api)) => std::slice::from_ref(api),
        None => &[PitApi::Elasticsearch, PitApi::OpenSearch],
    };
    for api in spellings {
        if let Some(id) = client.open_pit_as(*api, index).await? {
            return Ok(Some(Pit {
                client: client.clone(),
                api: *api,
                id: Some(id),
            }));
        }
    }
    Ok(None)
}

/// Where a Load Older reads back from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OlderFrom {
    /// The oldest millisecond the window holds: the documents of it that
    /// are held are passed by count, the rest of it is read, then what is
    /// before it.
    Oldest(i64),
    /// Strictly before this time: the window holds nothing.
    Before(i64),
}

/// What a Load Older brought.
#[derive(Debug, Default, PartialEq)]
pub struct Older {
    /// Up to History Lines records older than what is held, oldest first.
    pub records: Vec<Record>,
    pub partial: Option<Partial>,
    pub passed_over: bool,
    /// Which point-in-time API the server turned out to have, if any:
    /// the tab keeps it, so the next Load Older does not try again.
    pub pit: Option<PitApi>,
}

/// The page before what a window holds: up to History Lines documents,
/// less the ones in `held` (the documents held at the oldest millisecond).
///
/// Inside a point in time where the server has one, so the page is not
/// skewed by documents indexed meanwhile. It never ends on a page that
/// was full and brought nothing new: the read goes on - inside the
/// oldest millisecond first, then below it - until it has History Lines
/// or reaches the index's start.
pub async fn older(
    client: &Arc<Elastic>,
    search: &Search,
    from: OlderFrom,
    held: &HashSet<(String, String)>,
    known_pit: Option<Option<PitApi>>,
) -> Result<Older, Failure> {
    let mut pit = open_pit(client, &search.index, known_pit).await?;
    let mut out = Older {
        pit: pit.as_ref().map(|p| p.api),
        ..Default::default()
    };
    let mut cursor = match from {
        OlderFrom::Oldest(at) => Cursor::Inside {
            at,
            from: held.len(),
        },
        OlderFrom::Before(at) => Cursor::Bound(Bound::Before(at)),
    };
    for _ in 0..MAX_PAGES {
        let want = search.size - out.records.len();
        let id = pit.as_ref().and_then(|p| p.id.as_deref());
        let step = match step(client, search, id, &cursor, true, want).await {
            Ok(step) => step,
            // Nothing matches any more: nothing older, not a failure.
            Err(Failure::NoIndex) => break,
            Err(e) => {
                if let Some(pit) = pit {
                    pit.close().await;
                }
                return Err(e);
            }
        };
        // The server may hand back another id for the same point in time.
        if let (Some(pit), Some(id)) = (pit.as_mut(), step.pit_id) {
            pit.id = Some(id);
        }
        out.partial = out.partial.or(step.partial);
        out.passed_over |= step.passed_over;
        for hit in &step.hits {
            if !held.contains(&(hit.index.clone(), hit.id.clone())) {
                out.records.push(record_of(hit, &search.time_field).0);
            }
        }
        match step.next {
            Some(next) if out.records.len() < search.size => cursor = next,
            _ => break,
        }
    }
    if let Some(pit) = pit {
        pit.close().await;
    }
    out.records.reverse();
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

/// Where Open in Kibana stands for a source (docs/tools/elk.md §7): the
/// Kibana URL is read when the source starts, and Kibana's data views
/// with it, so a click only builds an address.
#[derive(Debug, Clone, PartialEq)]
pub enum KibanaLink {
    /// The connection names no Kibana URL.
    NoUrl,
    /// It names one that cannot be used: a variable the environment does
    /// not define, a sign-in in it, a locked vault.
    Unusable(String),
    /// Kibana is being asked for its data views.
    Reading,
    /// Kibana's base and what it answered. A refusal leaves the link
    /// usable: Discover then opens on its default data view.
    Ready {
        base: String,
        saved: Result<Saved, String>,
        /// The data view the source's pattern opens on, by its name; none
        /// when Kibana keeps none for it.
        view: Option<String>,
    },
}

/// The connection's Kibana, reached with the cluster's credential and TLS
/// settings; `None` when it names no Kibana URL. Read on the calling
/// thread, as [`config`] is.
pub fn kibana_config(services: &Services, conn_id: &str) -> Result<Option<KibanaConfig>, String> {
    let Some(profile) = services.connections.read().by_id(conn_id).cloned() else {
        return Err(services.t("logs-no-profile"));
    };
    let fields = ElasticFields::from_table(&profile.fields);
    if fields.kibana_url.trim().is_empty() {
        return Ok(None);
    }
    let envs = services.environments.read().clone();
    let env_id = profile.environment.clone();
    let lookup = move |v: &str| envs.substitute(v, env_id.as_deref(), &[]);
    let base = fields
        .kibana_url(&lookup)
        .map_err(|e| auth_sentence(services, &e))?;
    let cluster = config(services, conn_id)?;
    Ok(Some(KibanaConfig::for_cluster(&cluster, &base)))
}

/// Ask Kibana for its saved objects, on the runtime, and pick the data
/// view of `pattern`.
pub async fn read_kibana(cfg: KibanaConfig, pattern: String) -> KibanaLink {
    let base = cfg.url.clone();
    let saved = match Kibana::new(cfg) {
        Ok(kibana) => kibana.saved_objects().await,
        Err(e) => Err(e),
    };
    let view = saved
        .as_ref()
        .ok()
        .and_then(|s| data_view_for(&s.views, &pattern))
        .map(|v| v.title.clone());
    KibanaLink::Ready { base, saved, view }
}

/// The time range Discover opens on: what the source has read. Before its
/// first read has answered, the 24 hours that read asks for; then from
/// where that read started - or from the oldest line held, once Load
/// Older went further back - to where it ended or to the newest line
/// held, whichever is later (lines Follow brought before it was turned
/// off), or until now while the tab follows.
pub fn discover_time(
    first_from: Option<i64>,
    oldest_held: Option<i64>,
    newest_held: Option<i64>,
    follow: bool,
) -> DiscoverTime {
    let Some(first_from) = first_from else {
        return DiscoverTime::Relative {
            from: "now-24h".into(),
            to: "now".into(),
        };
    };
    let from = oldest_held.map_or(first_from, |o| o.min(first_from));
    if follow {
        DiscoverTime::Since(from)
    } else {
        let first_to = first_from + FIRST_WINDOW_MS;
        DiscoverTime::Absolute {
            from_ms: from,
            to_ms: newest_held.map_or(first_to, |n| n.max(first_to)),
        }
    }
}

/// The names the Add Source form's Index Pattern offers: the open
/// indices that are not hidden - by a leading dot or by the server's
/// `index.hidden` setting.
pub fn index_choices(indices: Vec<hs_core::elastic::Index>) -> Vec<String> {
    indices
        .into_iter()
        .filter(|i| !i.hidden() && i.status == "open")
        .map(|i| i.name)
        .collect()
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

    /// A search body copied from Kibana's Inspect has more beside its
    /// query; it is read as a body, and its query is what is used. A
    /// clause is still a clause, also one with a `query` key further in.
    #[test]
    fn a_pasted_search_body_is_read_as_its_query() {
        let inspect = r#"{
            "track_total_hits": false, "size": 500, "version": true,
            "sort": [{ "@timestamp": { "order": "desc" } }],
            "aggs": { "2": { "date_histogram": { "field": "@timestamp", "fixed_interval": "30s" } } },
            "_source": false, "fields": [{ "field": "*" }], "highlight": { "fields": { "*": {} } },
            "query": { "bool": { "filter": [{ "match_phrase": { "level": "ERROR" } }] } }
        }"#;
        assert_eq!(
            user_query(inspect),
            Ok(json!({ "bool": { "filter": [{ "match_phrase": { "level": "ERROR" } }] } }))
        );
        // A clause whose own body has a `query` key is not a search body.
        for clause in [
            json!({ "match": { "message": { "query": "refund issued", "operator": "and" } } }),
            json!({ "bool": { "must": [{ "query_string": { "query": "level:error" } }] } }),
            json!({ "nested": { "path": "items", "query": { "term": { "items.sku": "HS-1" } } } }),
        ] {
            assert_eq!(user_query(&clause.to_string()), Ok(clause));
        }
        // A `query` beside something that is no part of a search body is
        // left as it was typed, for the server to refuse in its words.
        let odd = json!({ "query": { "match_all": {} }, "term": { "level": "ERROR" } });
        assert_eq!(user_query(&odd.to_string()), Ok(odd));
        // A `query` that is not an object is no search body either.
        let text = json!({ "query": "level:error" });
        assert_eq!(user_query(&text.to_string()), Ok(text));
    }

    /// The first read's body, and the others' bounds: newest first from
    /// a time on, oldest first for a poll, before a time for Load Older,
    /// one millisecond for a crowded one; always the source's query
    /// inside a filter with the range, and a sort an index without the
    /// field does not fail.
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
                "sort": [{ "@timestamp": { "order": "desc", "unmapped_type": "date" } }],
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
        assert_eq!(
            poll.pointer("/sort/0/@timestamp/order"),
            Some(&json!("asc"))
        );
        let crowded = s.body(Bound::At(4_000), true, 10);
        assert_eq!(
            crowded.pointer("/query/bool/filter/1/range/@timestamp"),
            Some(&json!({ "gte": 4_000, "lt": 4_001, "format": "epoch_millis" }))
        );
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

    fn doc(index: &str, id: &str, at: i64) -> Hit {
        Hit {
            index: index.into(),
            id: id.into(),
            score: None,
            source: json!({ "message": "same line" }),
            sort: vec![json!(at)],
        }
    }

    /// A time in November 2026, in epoch milliseconds.
    const T: i64 = 1_794_000_000_000;

    /// Follow reads again from LAG before the newest line: a document
    /// that became searchable late is inside that window. One read twice
    /// is dropped by `_index` and `_id`, and what the next window cannot
    /// bring again is forgotten.
    #[test]
    fn follow_reads_a_lag_window_again_and_drops_what_it_has_read() {
        let mut tail = Tail {
            first_from: T - FIRST_WINDOW_MS,
            floor: T - FIRST_WINDOW_MS,
            ..Default::default()
        };
        let now = T + 100_000;
        let first = tail.take(
            &[
                doc("a", "1", T),
                doc("a", "2", T + 50_000),
                doc("a", "3", T + 50_000),
            ],
            "@timestamp",
        );
        tail.finish(now);
        assert_eq!(first.len(), 3);
        assert_eq!(tail.newest, T + 50_000);
        assert_eq!(tail.since(now), T + 50_000 - LAG_MS);
        assert_eq!(tail.remembered(), 2, "the first is below the window");
        // The window again: what was read is dropped; the same id in
        // another index, and a document three seconds older than the
        // newest line that was not there before, are new.
        let again = tail.take(
            &[
                doc("a", "late", T + 47_000),
                doc("a", "2", T + 50_000),
                doc("a", "3", T + 50_000),
                doc("b", "2", T + 50_000),
                doc("a", "4", T + 51_000),
            ],
            "@timestamp",
        );
        tail.finish(now);
        assert_eq!(again.len(), 3);
        assert_eq!(
            again
                .iter()
                .filter_map(|r| r.field("_id"))
                .collect::<Vec<_>>(),
            ["late", "2", "4"]
        );
        assert_eq!(tail.newest, T + 51_000);
        assert!(
            tail.take(&[doc("a", "late", T + 47_000)], "@timestamp")
                .is_empty()
        );
    }

    /// A document dated in the future is shown once and does not carry
    /// the window past now: lines with present times still arrive.
    #[test]
    fn a_future_dated_document_does_not_move_the_window_past_now() {
        let mut tail = Tail::default();
        let now = T;
        let ahead = T + 3_600_000;
        assert_eq!(
            tail.take(&[doc("a", "fast-clock", ahead)], "@timestamp")
                .len(),
            1
        );
        tail.finish(now);
        assert_eq!(tail.newest, ahead);
        assert_eq!(tail.since(now), now - LAG_MS, "not an hour ahead");
        // It is still remembered, however far the clock moves on.
        tail.finish(now + 600_000);
        assert!(
            tail.take(&[doc("a", "fast-clock", ahead)], "@timestamp")
                .is_empty()
        );
        assert_eq!(
            tail.take(&[doc("a", "present", now + 600_001)], "@timestamp")
                .len(),
            1
        );
    }

    /// A partial answer does not move the newest time: the next read
    /// starts where this one did, so what a failed shard held is read
    /// when it answers again.
    #[test]
    fn a_partial_read_does_not_move_the_newest_time() {
        let mut tail = Tail::default();
        tail.take(&[doc("a", "1", T)], "@timestamp");
        tail.finish(T + 1_000);
        assert_eq!(tail.newest, T);
        tail.reading_partial = true;
        tail.take(&[doc("a", "2", T + 60_000)], "@timestamp");
        tail.finish(T + 61_000);
        assert_eq!(tail.newest, T, "not moved");
        assert_eq!(tail.since(T + 61_000), T - LAG_MS);
        assert_eq!(tail.remembered(), 2, "what did arrive is not shown twice");
        // The next whole read moves it.
        tail.take(&[doc("a", "3", T + 61_000)], "@timestamp");
        tail.finish(T + 62_000);
        assert_eq!(tail.newest, T + 61_000);
    }

    /// What Follow remembers is bounded: past the cap the window's floor
    /// is raised, and what is below it is forgotten and no longer read.
    #[test]
    fn what_follow_remembers_stays_bounded() {
        let mut tail = Tail::default();
        let now = T + 10_000;
        // More documents inside one lag window than the cap, a
        // millisecond apart in runs of twenty.
        let extra = 5_000;
        let hits: Vec<Hit> = (0..MAX_SEEN + extra)
            .map(|i| doc("a", &i.to_string(), T + (i / 20) as i64))
            .collect();
        for page in hits.chunks(POLL_PAGE) {
            tail.take(page, "@timestamp");
            tail.bound_seen();
            assert!(tail.remembered() <= MAX_SEEN);
        }
        tail.finish(now);
        assert!(tail.remembered() <= MAX_SEEN);
        assert!(tail.remembered() > MAX_SEEN - 20, "only what had to go");
        assert!(tail.floor > T, "the window was shortened");
        assert_eq!(tail.since(now), tail.floor);
        // Many intervals on, with a steady trickle, it has not grown.
        let mut at = T + 10_000;
        for round in 0..200 {
            at += 5_000;
            tail.take(&[doc("a", &format!("r{round}"), at)], "@timestamp");
            tail.bound_seen();
            tail.finish(at + 1);
        }
        assert!(tail.remembered() <= 7, "{}", tail.remembered());
    }

    #[test]
    fn a_mapping_says_whether_any_index_has_the_time_field() {
        let mapping = json!({
            "logs-a": { "mappings": { "properties": {
                "@timestamp": { "type": "date" },
                "event": { "properties": { "created": { "type": "date" } } }
            } } },
            "logs-b": { "mappings": { "properties": { "message": { "type": "text" } } } }
        });
        assert!(maps_field(&mapping, "@timestamp"));
        assert!(maps_field(&mapping, "event.created"));
        assert!(!maps_field(&mapping, "event.ingested"));
        assert!(!maps_field(&mapping, "no_such_time"));
        // No index named: nothing is known, and nothing is claimed.
        assert!(maps_field(&json!({}), "@timestamp"));
    }

    /// A partial answer is told from a whole one.
    #[test]
    fn an_answer_that_is_only_part_of_what_matches_is_told() {
        use hs_core::elastic::parse_page;
        let failed = parse_page(&json!({
            "_shards": { "total": 3, "successful": 2, "failed": 1, "failures": [
                { "shard": 0, "index": "logs-b", "reason": {
                    "type": "node_not_connected_exception", "reason": "node [n2] is not connected" } }
            ] },
            "hits": { "hits": [] }
        }));
        assert_eq!(
            Partial::of(&failed),
            Some(Partial::Shards("node [n2] is not connected".into()))
        );
        let slow = parse_page(&json!({
            "timed_out": true,
            "_shards": { "total": 3, "successful": 3, "failed": 0 },
            "hits": { "hits": [] }
        }));
        assert_eq!(Partial::of(&slow), Some(Partial::TimedOut));
        let whole = parse_page(&json!({
            "timed_out": false,
            "_shards": { "total": 3, "successful": 3, "failed": 0 },
            "hits": { "hits": [] }
        }));
        assert_eq!(Partial::of(&whole), None);
    }

    /// Discover opens on what the tab has read: the first read's 24 hours
    /// before it answered, then from its start or the oldest line Load
    /// Older brought, to its end or - following - until now.
    #[test]
    fn discover_opens_on_the_range_the_tab_has_read() {
        assert_eq!(
            discover_time(None, None, None, true),
            DiscoverTime::Relative {
                from: "now-24h".into(),
                to: "now".into()
            }
        );
        let first = 1_794_009_600_000; // 2026-11-07T00:00:00Z
        assert_eq!(
            discover_time(Some(first), None, None, false),
            DiscoverTime::Absolute {
                from_ms: first,
                to_ms: first + FIRST_WINDOW_MS
            }
        );
        // A line held from inside the first read's window does not narrow
        // it; Load Older's older lines widen it.
        assert_eq!(
            discover_time(Some(first), Some(first + 5_000), Some(first + 9_000), false),
            DiscoverTime::Absolute {
                from_ms: first,
                to_ms: first + FIRST_WINDOW_MS
            }
        );
        let older = first - 3 * FIRST_WINDOW_MS;
        assert_eq!(
            discover_time(Some(first), Some(older), None, false),
            DiscoverTime::Absolute {
                from_ms: older,
                to_ms: first + FIRST_WINDOW_MS
            }
        );
        assert_eq!(
            discover_time(Some(first), Some(older), None, true),
            DiscoverTime::Since(older)
        );
        // Follow brought lines after the first read, then was turned off:
        // the range runs to the newest of them, not to where that read
        // ended.
        let followed = first + FIRST_WINDOW_MS + 3_600_000;
        assert_eq!(
            discover_time(Some(first), Some(first), Some(followed), false),
            DiscoverTime::Absolute {
                from_ms: first,
                to_ms: followed
            }
        );
    }

    /// The Index Pattern's list leaves out hidden indices - a dot name and
    /// one the server hides by `index.hidden` - and closed ones.
    #[test]
    fn the_index_pattern_list_leaves_hidden_and_closed_indices_out() {
        let index = |name: &str, status: &str, hidden: bool| hs_core::elastic::Index {
            name: name.into(),
            status: status.into(),
            hidden_setting: hidden,
            ..Default::default()
        };
        assert_eq!(
            index_choices(vec![
                index("hs-logs", "open", false),
                index(".kibana_1", "open", false),
                index("top_queries-2026.12.04", "open", true),
                index("archive-2025", "close", false),
            ]),
            ["hs-logs"]
        );
    }
}
