//! Kibana beside an Elasticsearch cluster (docs/tools/elk.md §7): the
//! address of Discover for an index pattern, a query and a time range,
//! and Kibana's saved objects - dashboards, saved searches and data
//! views - read through its saved-objects API.
//!
//! An address built here never carries a credential: Kibana asks for its
//! own sign-in in the Browser. The saved objects are read with the
//! profile's credential, sent as the cluster's is.
//!
//! OpenSearch Dashboards is told apart and not guessed at: its Discover
//! address and its saved objects are not built yet (§11).

use std::time::Duration;

use reqwest::{Method, StatusCode};
use serde_json::Value;

use super::{
    ElasticConfig, SIGN_IN_IN_ADDRESS, has_sign_in, transport_sentence, user_query, wire_auth,
};
use crate::service_auth::{Auth, TokenAs};
use crate::service_http::{Http, Result, Tls, s, seg, status_error};

/// How long Kibana is waited for.
pub const KIBANA_TIMEOUT: Duration = Duration::from_secs(15);

/// How many saved objects one read asks for; more than that are left out.
pub const SAVED_OBJECTS_PAGE: usize = 1000;

/// The largest answer that is read.
const MAX_ANSWER: usize = 16 * 1024 * 1024;

/// Kibana as a profile reaches it.
#[derive(Debug, Clone)]
pub struct KibanaConfig {
    /// Kibana's base with its space path, without a trailing slash.
    pub url: String,
    pub auth: Auth,
    pub tls: Tls,
    pub timeout: Duration,
}

impl KibanaConfig {
    /// Kibana beside a cluster: its base (from `ElasticFields::kibana_url`),
    /// reached with the cluster's credential and TLS settings - Verify TLS
    /// and the CA file serve both.
    pub fn for_cluster(cluster: &ElasticConfig, base: &str) -> KibanaConfig {
        KibanaConfig {
            url: base.trim().trim_end_matches('/').to_string(),
            auth: cluster.auth.clone(),
            tls: cluster.tls.clone(),
            timeout: KIBANA_TIMEOUT,
        }
    }
}

/// Which product is at the Kibana URL.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Dashboards {
    #[default]
    Kibana,
    /// OpenSearch Dashboards: told apart, not supported yet.
    OpenSearch,
}

/// The kinds of saved object the Search tab lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SavedKind {
    Dashboard,
    Search,
    DataView,
}

/// One saved object of Kibana.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedObject {
    pub kind: SavedKind,
    pub id: String,
    /// The name it is listed by.
    pub title: String,
    /// A data view's index pattern (`hs-logs`, `logs-*`); empty for the
    /// other kinds.
    pub pattern: String,
}

/// What a read of the saved objects answered.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Saved {
    pub product: Dashboards,
    /// Dashboards, then saved searches, then data views, each by name.
    /// Empty for OpenSearch Dashboards, which is not read.
    pub objects: Vec<SavedObject>,
    /// How many Kibana has of the three kinds: more than `objects` holds
    /// when there are more than one read asks for.
    pub total: u64,
    /// The data views, read on their own: on a Kibana with more than a
    /// page of dashboards and searches they may all fall past the list's
    /// page, and Open in Kibana looks a pattern's data view up here.
    pub views: Vec<SavedObject>,
    /// Kibana has more data views than one read brings: a pattern's data
    /// view may be among those not read.
    pub views_full: bool,
}

/// One `_find` read's answer: Kibana's JSON, or OpenSearch Dashboards
/// recognised by its header.
enum Found {
    Kibana(Value),
    OpenSearch,
}

/// The saved-objects client.
pub struct Kibana {
    http: Http,
}

impl Kibana {
    /// Build the client. This opens the profile's CA file: call it on the
    /// runtime, as `Elastic::new` is.
    pub fn new(cfg: KibanaConfig) -> Result<Kibana> {
        // The base is checked here too - no sign-in, no app route - so no
        // caller can build a client that would send either.
        let url = kibana_base(&cfg.url)?;
        let http = Http::with_tls(
            &url,
            wire_auth(&cfg.auth),
            TokenAs::Bearer,
            cfg.timeout,
            &cfg.tls,
        )?
        .with_header("Accept", "application/json");
        Ok(Kibana { http })
    }

    /// Kibana's base, without a trailing slash.
    pub fn base(&self) -> &str {
        &self.http.base
    }

    /// The dashboards, saved searches and data views of the space the
    /// base names: `GET <base>/api/saved_objects/_find`, the list and -
    /// in a read of their own, so a page full of dashboards cannot push
    /// them out - the data views. A refusal is a sentence; OpenSearch
    /// Dashboards is named and not read.
    ///
    /// Neither read is sorted by the server: Kibana 8.15 refuses
    /// `sort_field=title` ("Fielddata is disabled"), so the objects are put
    /// in order here.
    pub async fn saved_objects(&self) -> Result<Saved> {
        let (list, views) = tokio::join!(
            self.find("type=dashboard&type=search&type=index-pattern"),
            self.find("type=index-pattern"),
        );
        let (list, views) = match (list?, views?) {
            (Found::Kibana(list), Found::Kibana(views)) => (list, views),
            _ => {
                return Ok(Saved {
                    product: Dashboards::OpenSearch,
                    ..Default::default()
                });
            }
        };
        let views_total = views.get("total").and_then(Value::as_u64).unwrap_or(0);
        let views = parse_saved_objects(&views);
        Ok(Saved {
            product: Dashboards::Kibana,
            objects: parse_saved_objects(&list),
            total: list.get("total").and_then(Value::as_u64).unwrap_or(0),
            views_full: views_total > views.len() as u64,
            views,
        })
    }

    /// One `_find` read of the types `types` names, a page of
    /// [`SAVED_OBJECTS_PAGE`].
    async fn find(&self, types: &str) -> Result<Found> {
        let path = format!(
            "/api/saved_objects/_find?{types}&fields=title&fields=name&per_page={SAVED_OBJECTS_PAGE}"
        );
        let mut resp = self
            .http
            .request(Method::GET, &path)
            .send()
            .await
            .map_err(|e| transport_sentence(&e))?;
        let status = resp.status();
        // OpenSearch Dashboards names itself in every answer's headers,
        // where Kibana sends `kbn-name`.
        if resp.headers().contains_key("osd-name") {
            return Ok(Found::OpenSearch);
        }
        let mut body: Vec<u8> = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(|e| transport_sentence(&e))? {
            if body.len() + chunk.len() > MAX_ANSWER {
                if status.is_success() {
                    return Err("Kibana's answer is larger than 16 MiB".into());
                }
                break;
            }
            body.extend_from_slice(&chunk);
        }
        let text = String::from_utf8_lossy(&body);
        if !status.is_success() {
            return Err(refusal_sentence(status, &text));
        }
        let not_kibana = || "this address answered, but not as Kibana does: check the Kibana URL";
        let v: Value = serde_json::from_str(&text).map_err(|_| not_kibana().to_string())?;
        if v.get("saved_objects").is_none() {
            return Err(not_kibana().into());
        }
        Ok(Found::Kibana(v))
    }
}

/// A refusal of Kibana's in words. A refused credential and a missing
/// privilege are said plainly: Kibana's own `message` for them is the
/// cluster's exception passed on, several lines long. Otherwise its
/// message's first line, else the status as `service_http` says it.
pub fn refusal_sentence(status: StatusCode, body: &str) -> String {
    match status {
        StatusCode::UNAUTHORIZED => {
            return "Kibana refused this connection's credential (401)".into();
        }
        StatusCode::FORBIDDEN => {
            return "Kibana does not let this connection's credential read saved objects (403)"
                .into();
        }
        _ => {}
    }
    let said = serde_json::from_str::<Value>(body)
        .ok()
        .map(|v| s(&v, "message"))
        .and_then(|m| m.lines().next().map(|l| l.trim().to_string()))
        .filter(|m| !m.is_empty());
    match said {
        Some(m) => format!("Kibana answered {}: {m}", status.as_u16()),
        None => status_error(status, body),
    }
}

/// The objects of a `_find` answer: dashboards, then saved searches, then
/// data views, each by name. A data view is listed by its name where it
/// has one and by its pattern where it has not.
pub fn parse_saved_objects(v: &Value) -> Vec<SavedObject> {
    let mut out: Vec<SavedObject> = v
        .get("saved_objects")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(|o| {
            let kind = match s(o, "type").as_str() {
                "dashboard" => SavedKind::Dashboard,
                "search" => SavedKind::Search,
                "index-pattern" => SavedKind::DataView,
                _ => return None,
            };
            let id = s(o, "id");
            let attributes = o.get("attributes").cloned().unwrap_or(Value::Null);
            let (title, name) = (s(&attributes, "title"), s(&attributes, "name"));
            if id.is_empty() {
                return None;
            }
            Some(match kind {
                SavedKind::DataView => SavedObject {
                    kind,
                    id,
                    title: if name.is_empty() { title.clone() } else { name },
                    pattern: title,
                },
                _ => SavedObject {
                    kind,
                    title: if title.is_empty() { id.clone() } else { title },
                    id,
                    pattern: String::new(),
                },
            })
        })
        .collect();
    out.sort_by(|a, b| (a.kind, &a.title, &a.id).cmp(&(b.kind, &b.title, &b.id)));
    out
}

/// One part of a pattern as a glob: the name itself, or `*` for any run
/// of characters.
fn glob(pattern: &str, name: &str) -> bool {
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or("");
    let Some(mut rest) = name.strip_prefix(first) else {
        return false;
    };
    let mut parts: Vec<&str> = parts.collect();
    let Some(last) = parts.pop() else {
        // No `*` at all: the whole name.
        return rest.is_empty();
    };
    for part in parts {
        match rest.find(part) {
            Some(at) => rest = &rest[at + part.len()..],
            None => return false,
        }
    }
    rest.ends_with(last)
}

/// Whether an index name is one a pattern names: the name itself, a
/// pattern with `*`, or one of a comma-separated list of either - less
/// what a `-` part excludes (`logs-*,-logs-old` does not name
/// `logs-old`).
pub fn pattern_matches(pattern: &str, name: &str) -> bool {
    let parts = || pattern.split(',').map(str::trim).filter(|p| !p.is_empty());
    let included = parts()
        .filter(|p| !p.starts_with('-'))
        .any(|p| glob(p, name));
    let excluded = parts()
        .filter_map(|p| p.strip_prefix('-'))
        .any(|p| glob(p, name));
    included && !excluded
}

/// How closely a data view's pattern names one index: the longest literal
/// start of a part that names it, then the fewest wildcards. `hs-*` is
/// closer to `hs-logs` than `*` is.
fn closeness(pattern: &str, name: &str) -> (usize, std::cmp::Reverse<usize>) {
    let prefix = pattern
        .split(',')
        .map(str::trim)
        .filter(|p| !p.is_empty() && !p.starts_with('-') && glob(p, name))
        .map(|p| p.find('*').unwrap_or(p.len()))
        .max()
        .unwrap_or(0);
    (prefix, std::cmp::Reverse(pattern.matches('*').count()))
}

/// The data view Discover should open for an index pattern: the one whose
/// own pattern is that very text, else - for a plain index name - the
/// closest of those that name it (`hs-*` over `*` for `hs-logs`; one that
/// excludes it does not name it), by title where two are as close. None
/// when Kibana has no such data view; Discover then opens on its default
/// one.
pub fn data_view_for<'a>(objects: &'a [SavedObject], pattern: &str) -> Option<&'a SavedObject> {
    let pattern = pattern.trim();
    if pattern.is_empty() {
        return None;
    }
    let views = || objects.iter().filter(|o| o.kind == SavedKind::DataView);
    if let Some(exact) = views().find(|o| o.pattern.trim() == pattern) {
        return Some(exact);
    }
    if pattern.contains(['*', ',']) {
        return None;
    }
    views()
        .filter(|o| pattern_matches(&o.pattern, pattern))
        .max_by(|a, b| {
            closeness(&a.pattern, pattern)
                .cmp(&closeness(&b.pattern, pattern))
                // Of two as close, the first by title wins.
                .then_with(|| b.title.cmp(&a.title))
        })
}

/// The time range a Discover address opens on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiscoverTime {
    /// Kibana's own default (the last fifteen minutes).
    Default,
    /// Kibana's date math at both ends: `now-24h` to `now`.
    Relative { from: String, to: String },
    /// Two moments, in milliseconds since the epoch.
    Absolute { from_ms: i64, to_ms: i64 },
    /// From a moment until now, whenever the address is opened.
    Since(i64),
}

/// What a Discover address says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Discover<'a> {
    /// The id of the data view to open; none for Kibana's default.
    pub data_view: Option<&'a str>,
    /// The query as the Logs source and the quick bar read it: a Lucene
    /// query string, nothing, or a Query DSL clause (`{…}`).
    pub query: &'a str,
    pub time: DiscoverTime,
}

/// The routes of Kibana's own pages: a Kibana URL copied from the
/// address bar ends in one of them, and the base is what comes before.
const APP_ROUTES: [&str; 4] = ["app", "login", "status", "logout"];

/// Kibana's base as a link or a read is built on it: trimmed, `http` or
/// `https`, and no sign-in - an address that would carry a user name or a
/// password is refused, not cleaned. One pasted from the address bar is
/// cut back to the base: no fragment or query (`#/`, `?…`), and no route
/// of Kibana's own pages (`/app/home`, `/login`), so that
/// `https://k/s/team/app/home#/` is `https://k/s/team`. The space path
/// stays.
pub fn kibana_base(url: &str) -> Result<String> {
    let url = url.trim();
    if url.is_empty() {
        return Err("this connection has no Kibana URL".into());
    }
    if has_sign_in(url) {
        return Err(SIGN_IN_IN_ADDRESS.into());
    }
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err("the Kibana URL must start with http:// or https://".into());
    }
    let url = &url[..url.find(['#', '?']).unwrap_or(url.len())];
    let after_scheme = url.find("://").map_or(0, |i| i + 3);
    let path_at = url[after_scheme..]
        .find('/')
        .map_or(url.len(), |i| after_scheme + i);
    let (origin, path) = url.split_at(path_at);
    let mut kept: Vec<&str> = Vec::new();
    for segment in path.split('/').filter(|p| !p.is_empty()) {
        if APP_ROUTES.contains(&segment) {
            break;
        }
        kept.push(segment);
    }
    Ok(if kept.is_empty() {
        origin.to_string()
    } else {
        format!("{origin}/{}", kept.join("/"))
    })
}

/// A string as Rison writes it: in single quotes, with `!` before a quote
/// and before a `!`.
fn rison_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('\'');
    for c in text.chars() {
        if matches!(c, '\'' | '!') {
            out.push('!');
        }
        out.push(c);
    }
    out.push('\'');
    out
}

/// An object's key as Rison writes it: bare when it is a plain word.
fn rison_key(key: &str) -> String {
    let plain = !key.is_empty()
        && !key.starts_with(|c: char| c.is_ascii_digit() || c == '-')
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'));
    if plain {
        key.to_string()
    } else {
        rison_string(key)
    }
}

/// A JSON value in Rison, the notation Kibana keeps its state in. An
/// object's keys are written in sorted order whatever order the map keeps
/// (`serde_json`'s `preserve_order` feature would change it), so the same
/// query is always the same address.
fn rison(v: &Value) -> String {
    match v {
        Value::Null => "!n".into(),
        Value::Bool(true) => "!t".into(),
        Value::Bool(false) => "!f".into(),
        Value::Number(n) => n.to_string(),
        Value::String(text) => rison_string(text),
        Value::Array(items) => format!(
            "!({})",
            items.iter().map(rison).collect::<Vec<_>>().join(",")
        ),
        Value::Object(map) => {
            let mut entries: Vec<(&String, &Value)> = map.iter().collect();
            entries.sort_by(|a, b| a.0.cmp(b.0));
            format!(
                "({})",
                entries
                    .iter()
                    .map(|(k, v)| format!("{}:{}", rison_key(k), rison(v)))
                    .collect::<Vec<_>>()
                    .join(",")
            )
        }
    }
}

/// Rison as it sits in an address's fragment: what Rison itself is
/// written with is left as it is, everything else is percent-encoded -
/// a space, a double quote, `&`, `#`, `+`, `%`, `=` and every byte past
/// ASCII among them.
fn in_fragment(rison: &str) -> String {
    let mut out = String::with_capacity(rison.len());
    for b in rison.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' => out.push(b as char),
            b'-' | b'_' | b'.' | b'~' | b'!' | b'*' | b'\'' | b'(' | b')' | b':' | b',' | b'@'
            | b'$' | b'/' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// A moment as Kibana writes an absolute time.
fn moment(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .unwrap_or_default()
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

/// One end of a relative range: bare when it is plain date math
/// (`now-24h`), quoted otherwise (`now/d`).
fn date_math(text: &str) -> String {
    let text = text.trim();
    let plain = !text.is_empty() && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    if plain {
        text.to_string()
    } else {
        rison_string(text)
    }
}

/// The address of Discover on `base` (Kibana's base, with its space path
/// where it has one) for a data view, a query and a time range.
///
/// A Lucene query string goes into Discover's query bar; a Query DSL
/// clause, which the bar cannot hold, goes in as a filter. The error is
/// why no address can be built: a base that is not one, or that carries
/// a sign-in, or a query that starts as JSON and is not.
pub fn discover_url(base: &str, discover: &Discover<'_>) -> Result<String> {
    let base = kibana_base(base)?;
    let clause = user_query(discover.query)
        .map_err(|e| format!("the query starts as JSON but is not valid JSON: {e}"))?;
    let mut app: Vec<String> = Vec::new();
    if let Some(id) = discover.data_view.filter(|id| !id.trim().is_empty()) {
        let id = rison_string(id);
        // Kibana 8.14 and later read `dataSource`; the ones before it
        // read `index`. Each ignores the other's key.
        app.push(format!("dataSource:(dataViewId:{id},type:dataView)"));
        app.push(format!("index:{id}"));
    }
    let lucene = clause
        .as_object()
        .filter(|o| o.len() == 1)
        .and_then(|o| o.get("query_string"))
        .and_then(Value::as_object)
        .filter(|qs| qs.len() == 1)
        .and_then(|qs| qs.get("query"))
        .and_then(Value::as_str);
    let everything = clause.as_object().is_some_and(|o| {
        o.len() == 1
            && o.get("match_all")
                .and_then(Value::as_object)
                .is_some_and(|m| m.is_empty())
    });
    match lucene {
        Some(text) => app.push(format!(
            "query:(language:lucene,query:{})",
            rison_string(text)
        )),
        None if everything => {}
        None => app.push(format!(
            "filters:!((meta:(alias:!n,disabled:!f,negate:!f,type:custom),query:{}))",
            rison(&clause)
        )),
    }
    let time = match &discover.time {
        DiscoverTime::Default => None,
        DiscoverTime::Relative { from, to } => {
            Some(format!("from:{},to:{}", date_math(from), date_math(to)))
        }
        DiscoverTime::Absolute { from_ms, to_ms } => Some(format!(
            "from:{},to:{}",
            rison_string(&moment(*from_ms)),
            rison_string(&moment(*to_ms))
        )),
        DiscoverTime::Since(from_ms) => {
            Some(format!("from:{},to:now", rison_string(&moment(*from_ms))))
        }
    };
    let mut parts: Vec<String> = Vec::new();
    if let Some(time) = time {
        parts.push(format!("_g={}", in_fragment(&format!("(time:({time}))"))));
    }
    if !app.is_empty() {
        parts.push(format!(
            "_a={}",
            in_fragment(&format!("({})", app.join(",")))
        ));
    }
    Ok(if parts.is_empty() {
        format!("{base}/app/discover#/")
    } else {
        format!("{base}/app/discover#/?{}", parts.join("&"))
    })
}

/// The address a saved object opens at: a dashboard in Dashboards, a
/// saved search in Discover, a data view as Discover on it.
pub fn saved_object_url(base: &str, object: &SavedObject) -> Result<String> {
    let root = kibana_base(base)?;
    match object.kind {
        SavedKind::Dashboard => Ok(format!("{root}/app/dashboards#/view/{}", seg(&object.id))),
        SavedKind::Search => Ok(format!("{root}/app/discover#/view/{}", seg(&object.id))),
        SavedKind::DataView => discover_url(
            base,
            &Discover {
                data_view: Some(&object.id),
                query: "",
                time: DiscoverTime::Default,
            },
        ),
    }
}

/// The Discover address for what a tab shows: an index pattern, a query
/// and a time range, opened on the data view Kibana keeps for that
/// pattern (among `objects`, a [`Kibana::saved_objects`] answer) - or on
/// Kibana's default data view where it keeps none. The data view used
/// comes back with the address, so the caller can say which it was.
pub fn discover_for<'a>(
    base: &str,
    objects: &'a [SavedObject],
    pattern: &str,
    query: &str,
    time: DiscoverTime,
) -> Result<(String, Option<&'a SavedObject>)> {
    let view = data_view_for(objects, pattern);
    let url = discover_url(
        base,
        &Discover {
            data_view: view.map(|v| v.id.as_str()),
            query,
            time,
        },
    )?;
    Ok((url, view))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn discover<'a>(query: &'a str, time: DiscoverTime) -> Discover<'a> {
        Discover {
            data_view: Some("eb7f55dc-945e-4fe3-8405-82687953be34"),
            query,
            time,
        }
    }

    const VIEW: &str = "dataSource:(dataViewId:'eb7f55dc-945e-4fe3-8405-82687953be34',type:dataView),\
                        index:'eb7f55dc-945e-4fe3-8405-82687953be34'";

    #[test]
    fn a_discover_address_carries_the_data_view_the_query_and_the_range() {
        // Lucene, with quotes of both kinds, in the query bar; a relative
        // range.
        let url = discover_url(
            "http://127.0.0.1:5601",
            &discover(
                r#"message:"it's late" AND level:ERROR"#,
                DiscoverTime::Relative {
                    from: "now-24h".into(),
                    to: "now".into(),
                },
            ),
        )
        .expect("an address");
        assert_eq!(
            url,
            format!(
                "http://127.0.0.1:5601/app/discover#/?_g=(time:(from:now-24h,to:now))&_a=({VIEW},\
                 query:(language:lucene,query:'message:%22it!'s%20late%22%20AND%20level:ERROR'))"
            )
        );

        // An absolute range, and one that runs until now.
        let url = discover_url(
            "http://kibana:5601/",
            &Discover {
                data_view: None,
                query: "",
                time: DiscoverTime::Absolute {
                    from_ms: 1_793_491_200_000,
                    to_ms: 1_794_009_599_999,
                },
            },
        )
        .expect("an address");
        assert_eq!(
            url,
            "http://kibana:5601/app/discover#/?_g=(time:(from:'2026-11-01T00:00:00.000Z',\
             to:'2026-11-06T23:59:59.999Z'))"
        );
        let url = discover_url(
            "http://kibana:5601",
            &Discover {
                data_view: None,
                query: " ",
                time: DiscoverTime::Since(0),
            },
        )
        .expect("an address");
        assert_eq!(
            url,
            "http://kibana:5601/app/discover#/?_g=(time:(from:'1970-01-01T00:00:00.000Z',to:now))"
        );
        // Date math that is more than a word is quoted.
        let url = discover_url(
            "http://kibana:5601",
            &Discover {
                data_view: None,
                query: "",
                time: DiscoverTime::Relative {
                    from: "now/d".into(),
                    to: "now".into(),
                },
            },
        )
        .expect("an address");
        assert!(url.ends_with("_g=(time:(from:'now/d',to:now))"), "{url}");
        // Nothing to say: Discover as Kibana opens it.
        let bare = Discover {
            data_view: None,
            query: "",
            time: DiscoverTime::Default,
        };
        assert_eq!(
            discover_url("https://kibana.example.com", &bare).unwrap(),
            "https://kibana.example.com/app/discover#/"
        );
    }

    #[test]
    fn the_base_keeps_its_path_and_its_space() {
        let bare = Discover {
            data_view: None,
            query: "status:paid",
            time: DiscoverTime::Default,
        };
        for (base, start) in [
            ("https://host/kibana", "https://host/kibana/app/discover#/?"),
            (
                "https://host/kibana/",
                "https://host/kibana/app/discover#/?",
            ),
            (
                "https://kibana.example.com/s/team",
                "https://kibana.example.com/s/team/app/discover#/?",
            ),
            (
                " https://host/base/s/ops/ ",
                "https://host/base/s/ops/app/discover#/?",
            ),
        ] {
            let url = discover_url(base, &bare).expect(base);
            assert!(url.starts_with(start), "{base}: {url}");
            assert!(
                url.ends_with("_a=(query:(language:lucene,query:'status:paid'))"),
                "{url}"
            );
        }
    }

    /// A Query DSL clause cannot go in the query bar: it is a filter. The
    /// body pasted whole is read as its query, as everywhere else.
    #[test]
    fn a_query_dsl_clause_is_a_filter() {
        let url = discover_url(
            "http://k:5601",
            &discover(
                r#"{"bool": {"must": [{"term": {"status": "paid"}}, {"range": {"total": {"gte": 50.5}}}], "boost": 1, "x y": null, "on": true}}"#,
                DiscoverTime::Default,
            ),
        )
        .expect("an address");
        assert_eq!(
            url,
            format!(
                "http://k:5601/app/discover#/?_a=({VIEW},filters:!((meta:(alias:!n,disabled:!f,\
                 negate:!f,type:custom),query:(bool:(boost:1,must:!((term:(status:'paid')),\
                 (range:(total:(gte:50.5)))),on:!t,'x%20y':!n)))))"
            )
        );
        // A `query_string` written as Query DSL is still what the bar holds.
        let url = discover_url(
            "http://k:5601",
            &discover(
                r#"{"query_string": {"query": "a:b"}}"#,
                DiscoverTime::Default,
            ),
        )
        .unwrap();
        assert!(
            url.ends_with("query:(language:lucene,query:'a:b'))"),
            "{url}"
        );
        // `match_all` is no query at all.
        let url = discover_url(
            "http://k:5601",
            &discover(
                r#"{"size": 50, "query": {"match_all": {}}}"#,
                DiscoverTime::Default,
            ),
        )
        .unwrap();
        assert_eq!(url, format!("http://k:5601/app/discover#/?_a=({VIEW})"));
        // A query that is not JSON after all is a reason, not an address.
        let refusal = discover_url(
            "http://k:5601",
            &discover("{\"term\": ", DiscoverTime::Default),
        )
        .unwrap_err();
        assert!(refusal.starts_with("the query starts as JSON"), "{refusal}");
    }

    /// What a query can hold never breaks out of its place in the address.
    #[test]
    fn a_query_is_quoted_for_rison_and_for_the_address() {
        let url = discover_url(
            "http://k:5601",
            &Discover {
                data_view: Some("it's!"),
                query: "a&b=c #d +e 100% ünï 'q' !x (y)",
                time: DiscoverTime::Default,
            },
        )
        .unwrap();
        let fragment = url.split_once("#/?").expect("a fragment").1;
        assert_eq!(
            fragment,
            "_a=(dataSource:(dataViewId:'it!'s!!',type:dataView),index:'it!'s!!',\
             query:(language:lucene,query:'a%26b%3Dc%20%23d%20%2Be%20100%25%20%C3%BCn%C3%AF%20\
             !'q!'%20!!x%20(y)'))"
        );
        // One parameter, however many `&` and `#` the query holds.
        assert_eq!(fragment.matches('&').count(), 0);
        assert_eq!(url.matches('#').count(), 1);
        assert!(fragment.is_ascii());
    }

    /// No address carries a credential: a base with a sign-in is refused,
    /// never cleaned up and used.
    #[test]
    fn no_address_carries_a_credential() {
        let bare = Discover {
            data_view: None,
            query: "",
            time: DiscoverTime::Default,
        };
        for base in [
            "https://elastic:s3cret-pw@kibana.example.com",
            "https://token@kibana.example.com/s/team",
        ] {
            assert_eq!(discover_url(base, &bare).unwrap_err(), SIGN_IN_IN_ADDRESS);
            let object = SavedObject {
                kind: SavedKind::Dashboard,
                id: "d1".into(),
                title: "Orders".into(),
                pattern: String::new(),
            };
            assert_eq!(
                saved_object_url(base, &object).unwrap_err(),
                SIGN_IN_IN_ADDRESS
            );
        }
        assert!(discover_url("", &bare).is_err());
        assert!(discover_url("kibana.example.com", &bare).is_err());
        assert!(discover_url("ftp://kibana.example.com", &bare).is_err());
    }

    /// The bench Kibana's answer (one data view), with a dashboard and a
    /// saved search written from the API's reference beside it.
    const FOUND: &str = r#"{"page":1,"per_page":1000,"total":4,"saved_objects":[
        {"type":"index-pattern","id":"eb7f55dc-945e-4fe3-8405-82687953be34","namespaces":["default"],"attributes":{"title":"hs-logs","name":"HyperStack logs"},"references":[],"managed":false,"updated_at":"2026-11-27T17:58:27.582Z","version":"WzUsMV0=","score":0},
        {"type":"search","id":"s-1","attributes":{"title":"Payment errors"},"references":[],"score":0},
        {"type":"dashboard","id":"d 1/2","attributes":{"title":"Orders Overview"},"references":[],"score":0},
        {"type":"index-pattern","id":"v-2","attributes":{"title":"hs-*"},"references":[],"score":0},
        {"type":"lens","id":"l-1","attributes":{"title":"A chart"},"score":0},
        {"type":"dashboard","attributes":{"title":"No id"}}
    ]}"#;

    #[test]
    fn saved_objects_are_read_by_kind_then_name() {
        let objects = parse_saved_objects(&serde_json::from_str(FOUND).unwrap());
        let brief: Vec<(SavedKind, &str, &str)> = objects
            .iter()
            .map(|o| (o.kind, o.title.as_str(), o.pattern.as_str()))
            .collect();
        assert_eq!(
            brief,
            [
                (SavedKind::Dashboard, "Orders Overview", ""),
                (SavedKind::Search, "Payment errors", ""),
                (SavedKind::DataView, "HyperStack logs", "hs-logs"),
                // A data view with no name is listed by its pattern.
                (SavedKind::DataView, "hs-*", "hs-*"),
            ]
        );
        assert!(parse_saved_objects(&json!({ "saved_objects": [] })).is_empty());
        assert!(parse_saved_objects(&json!(null)).is_empty());

        // Each opens where its kind lives; an id is one path segment.
        let base = "http://127.0.0.1:5601/s/team";
        assert_eq!(
            saved_object_url(base, &objects[0]).unwrap(),
            "http://127.0.0.1:5601/s/team/app/dashboards#/view/d%201%2F2"
        );
        assert_eq!(
            saved_object_url(base, &objects[1]).unwrap(),
            "http://127.0.0.1:5601/s/team/app/discover#/view/s-1"
        );
        assert_eq!(
            saved_object_url(base, &objects[2]).unwrap(),
            format!("http://127.0.0.1:5601/s/team/app/discover#/?_a=({VIEW})")
        );
    }

    #[test]
    fn the_data_view_of_a_pattern_is_found_by_its_pattern() {
        let objects = parse_saved_objects(&serde_json::from_str(FOUND).unwrap());
        let found = |pattern: &str| data_view_for(&objects, pattern).map(|o| o.title.as_str());
        assert_eq!(
            found("hs-logs"),
            Some("HyperStack logs"),
            "the very pattern"
        );
        assert_eq!(found(" hs-* "), Some("hs-*"));
        // A plain index is covered by a wider data view.
        assert_eq!(found("hs-orders"), Some("hs-*"));
        // A pattern is not: `hs-o*` is not what `hs-*` shows.
        assert_eq!(found("hs-o*"), None);
        assert_eq!(found("metrics"), None);
        assert_eq!(found(""), None);
        // Only data views are looked at.
        assert_eq!(found("Orders Overview"), None);

        assert!(pattern_matches("hs-logs", "hs-logs"));
        assert!(!pattern_matches("hs-logs", "hs-logs-2"));
        assert!(pattern_matches("*-logs", "hs-logs"));
        assert!(pattern_matches("hs-*-2026.*", "hs-web-2026.11.01"));
        assert!(!pattern_matches("hs-*-2026.*", "hs-web-2025.11.01"));
        assert!(pattern_matches("a, hs-l*", "hs-logs"));
        assert!(!pattern_matches("", "hs-logs"));
    }

    #[test]
    fn rison_is_written_as_kibana_reads_it() {
        assert_eq!(rison(&json!(null)), "!n");
        assert_eq!(
            rison(&json!([true, false, 1, -2.5, "a"])),
            "!(!t,!f,1,-2.5,'a')"
        );
        assert_eq!(rison(&json!({ "a": {}, "b": [] })), "(a:(),b:!())");
        assert_eq!(
            rison(&json!({ "@timestamp": 1, "1st": 2, "a.b-c_d": 3 })),
            "('1st':2,'@timestamp':1,a.b-c_d:3)"
        );
        assert_eq!(rison_string("it's !"), "'it!'s !!'");
        assert_eq!(moment(1_794_008_622_000), "2026-11-06T23:43:42.000Z");
    }

    /// A tab's pattern finds its data view, and the caller learns which;
    /// a pattern Kibana keeps none for still gets an address.
    #[test]
    fn discover_for_a_pattern_opens_its_data_view() {
        let objects = parse_saved_objects(&serde_json::from_str(FOUND).unwrap());
        let (url, view) = discover_for(
            "http://127.0.0.1:5601",
            &objects,
            "hs-logs",
            "level:ERROR",
            DiscoverTime::Since(0),
        )
        .unwrap();
        assert_eq!(view.map(|v| v.title.as_str()), Some("HyperStack logs"));
        assert!(
            url.contains("dataViewId:'eb7f55dc-945e-4fe3-8405-82687953be34'"),
            "{url}"
        );
        let (url, view) = discover_for(
            "http://127.0.0.1:5601",
            &objects,
            "metrics-*",
            "",
            DiscoverTime::Default,
        )
        .unwrap();
        assert_eq!(view, None);
        assert_eq!(url, "http://127.0.0.1:5601/app/discover#/");
    }

    /// Kibana's refusals in words: the bench's 401 body is several lines of
    /// the cluster's exception, so a refused credential is said plainly.
    #[test]
    fn a_kibana_refusal_is_a_short_sentence() {
        let bench_401 = r#"{"statusCode":401,"error":"Unauthorized","message":"[security_exception\n\tRoot causes:\n\t\tsecurity_exception: unable to authenticate user [elastic] for REST request [/_security/_authenticate]]: unable to authenticate user [elastic] for REST request [/_security/_authenticate]"}"#;
        assert_eq!(
            refusal_sentence(StatusCode::UNAUTHORIZED, bench_401),
            "Kibana refused this connection's credential (401)"
        );
        assert!(refusal_sentence(StatusCode::FORBIDDEN, "{}").contains("(403)"));
        assert_eq!(
            refusal_sentence(
                StatusCode::BAD_REQUEST,
                r#"{"statusCode":400,"error":"Bad Request","message":"[request query.type]: types that do not exist\nmore"}"#
            ),
            "Kibana answered 400: [request query.type]: types that do not exist"
        );
        assert_eq!(
            refusal_sentence(StatusCode::BAD_GATEWAY, "<html>Bad Gateway</html>"),
            "the server answered 502"
        );
    }

    fn view(title: &str, pattern: &str) -> SavedObject {
        SavedObject {
            kind: SavedKind::DataView,
            id: format!("id-{title}"),
            title: title.into(),
            pattern: pattern.into(),
        }
    }

    /// Of several data views that name an index, the closest: an exact
    /// pattern, else the longest literal start, then the fewest wildcards,
    /// then the title; a view that excludes the index does not name it
    /// (review of 2026-12-04: `*` was taken over `hs-*` by title order).
    #[test]
    fn the_closest_data_view_is_picked_and_an_excluded_index_is_not_named() {
        let found = |views: &[SavedObject], pattern: &str| {
            data_view_for(views, pattern).map(|v| v.title.clone())
        };
        let two = [view("All", "*"), view("HyperStack", "hs-*")];
        assert_eq!(found(&two, "hs-logs").as_deref(), Some("HyperStack"));
        let three = [
            view("All", "*"),
            view("Logs and more", "hs-*,*-logs"),
            view("HyperStack logs", "hs-log*"),
        ];
        assert_eq!(found(&three, "hs-logs").as_deref(), Some("HyperStack logs"));
        // As close: fewer wildcards, then the title.
        let tie = [view("B", "hs-*-*"), view("A", "hs-*"), view("C", "hs-*")];
        assert_eq!(found(&tie, "hs-x-y").as_deref(), Some("A"));
        // The exact pattern wins over a closer cover.
        let exact = [view("Narrow", "hs-logs*"), view("Exact", "hs-logs")];
        assert_eq!(found(&exact, "hs-logs").as_deref(), Some("Exact"));
        // An exclusion keeps the index out of the view.
        let excluding = [
            view("Recent logs", "logs-*,-logs-old"),
            view("Everything", "*"),
        ];
        assert_eq!(found(&excluding, "logs-old").as_deref(), Some("Everything"));
        assert_eq!(
            found(&excluding, "logs-new").as_deref(),
            Some("Recent logs")
        );
        assert!(!pattern_matches("logs-*,-logs-old", "logs-old"));
        assert!(pattern_matches("logs-*,-logs-old", "logs-2026"));
    }

    /// A Kibana URL pasted from the address bar is cut back to the base:
    /// no fragment, no query, no route of Kibana's own pages; a space path
    /// stays (review of 2026-12-04).
    #[test]
    fn a_pasted_kibana_address_is_cut_back_to_its_base() {
        for (pasted, base) in [
            ("https://k/app/home#/", "https://k"),
            ("https://k:5601/app/discover#/?_g=()", "https://k:5601"),
            ("https://k/s/team/app/dashboards#/list", "https://k/s/team"),
            (
                "https://gw/kibana/s/ops/app/home",
                "https://gw/kibana/s/ops",
            ),
            ("https://k/login?next=%2Fapp%2Fhome", "https://k"),
            ("https://k/status", "https://k"),
            (" https://k/s/team/ ", "https://k/s/team"),
            ("http://127.0.0.1:5601", "http://127.0.0.1:5601"),
        ] {
            assert_eq!(kibana_base(pasted).as_deref(), Ok(base), "{pasted}");
        }
        let bare = Discover {
            data_view: None,
            query: "",
            time: DiscoverTime::Default,
        };
        assert_eq!(
            discover_url("https://k/app/home#/", &bare).unwrap(),
            "https://k/app/discover#/"
        );
    }

    /// The client is never built on an address with a sign-in in it,
    /// whichever caller builds it (review of 2026-12-04).
    #[test]
    fn the_client_refuses_an_address_with_a_sign_in() {
        let cfg = |url: &str| KibanaConfig {
            url: url.into(),
            auth: Auth::None,
            tls: Tls::default(),
            timeout: KIBANA_TIMEOUT,
        };
        assert_eq!(
            Kibana::new(cfg("https://elastic:pw@k:5601"))
                .err()
                .as_deref(),
            Some(SIGN_IN_IN_ADDRESS)
        );
        let pasted = Kibana::new(cfg("https://k:5601/s/team/app/home#/")).expect("a client");
        assert_eq!(pasted.base(), "https://k:5601/s/team");
    }
}
