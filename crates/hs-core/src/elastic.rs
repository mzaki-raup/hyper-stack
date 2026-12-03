//! Elasticsearch and OpenSearch through their REST API
//! (docs/tools/elk.md §3, §4): the `elasticsearch` connection profile's
//! fields and the one client the Logs source, the NoSQL Search tab and
//! Settings read it with. One place, because tools never depend on each
//! other (ADR-004) and three of them read this kind.
//!
//! It reads. The only requests that are not `GET` are searches and the
//! point in time that paging opens and closes.
//!
//! A username and password use HTTP Basic, a token rides
//! `Authorization: Bearer`, and an API key is sent as
//! `Authorization: ApiKey <key>`, whatever header the profile holds.

use std::time::Duration;

use reqwest::{Method, RequestBuilder, StatusCode};
use serde_json::{Value, json};

use crate::secrets::SecretStore;
use crate::service_auth::{Auth, AuthError, Credential, TokenAs};
use crate::service_http::{Http, Result, Tls, s, seg, status_error, transport_error};

/// The profile's table, named after the kind as the MongoDB, CouchDB and
/// Qdrant profiles name theirs.
pub const TABLE: &str = "elasticsearch";

/// The credential kinds a cluster takes: the shared list less `ntlm`.
pub const AUTH_KINDS: &[&str] = &["none", "password", "token", "api-key"];

/// The request timeout when Settings gives none.
pub const TIMEOUT: Duration = Duration::from_secs(60);

/// The largest answer that is read. A page of 10,000 documents is a few
/// megabytes; one far past this is not a page anybody meant to ask for.
const MAX_ANSWER: usize = 64 * 1024 * 1024;

/// How much of a refusal is read: its sentence is near the start, and a
/// refusal's body can be any size.
const MAX_REFUSAL: usize = 64 * 1024;

/// How long a point in time is kept between two pages.
const PIT_KEEP_ALIVE: &str = "1m";

/// The `[elasticsearch]` table of a connection profile, as the form edits
/// it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElasticFields {
    /// One node or the load balancer, `http` or `https`; variables allowed.
    pub url: String,
    /// None, a username and password, a token or an API key.
    pub credential: Credential,
    pub tls_verify: bool,
    /// A PEM file of extra roots; empty for the system's own.
    pub ca_file: String,
    /// The base of Kibana or OpenSearch Dashboards, with its space path
    /// where there is one; empty for none.
    pub kibana_url: String,
    /// What the Logs source form and the Search tab start with (`logs-*`).
    pub index_pattern: String,
}

impl Default for ElasticFields {
    fn default() -> Self {
        ElasticFields::from_table(&toml::Table::new())
    }
}

/// A profile resolved for the client.
#[derive(Debug, Clone)]
pub struct ElasticConfig {
    /// The cluster's address, without a trailing slash.
    pub url: String,
    pub auth: Auth,
    pub tls: Tls,
    pub timeout: Duration,
    /// Kibana's base, without a trailing slash; empty for none.
    pub kibana_url: String,
    pub index_pattern: String,
}

impl ElasticFields {
    /// Read the kind's table out of a profile's fields. A profile that
    /// never chose a credential has none, and a kind this client cannot
    /// send reads as none.
    pub fn from_table(fields: &toml::Table) -> Self {
        let t = fields
            .get(TABLE)
            .and_then(|v| v.as_table())
            .cloned()
            .unwrap_or_default();
        let text = |k: &str| t.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
        ElasticFields {
            url: text("url"),
            credential: Credential::from_table(&t).allowed(AUTH_KINDS),
            tls_verify: t
                .get("tls_verify")
                .and_then(|v| v.as_bool())
                .unwrap_or(true),
            ca_file: text("ca_file"),
            kibana_url: text("kibana_url"),
            index_pattern: text("index_pattern"),
        }
    }

    /// Write the kind's table into a profile's fields.
    pub fn write_into(&self, fields: &mut toml::Table) {
        let mut t = toml::Table::new();
        for (k, v) in [
            ("url", &self.url),
            ("ca_file", &self.ca_file),
            ("kibana_url", &self.kibana_url),
            ("index_pattern", &self.index_pattern),
        ] {
            t.insert(k.into(), toml::Value::String(v.clone()));
        }
        t.insert("tls_verify".into(), toml::Value::Boolean(self.tls_verify));
        self.credential.write_into(&mut t);
        fields.insert(TABLE.into(), toml::Value::Table(t));
    }

    /// The secret, with the label the vault files it under, for the form's
    /// save to move into the vault.
    pub fn secret_fields(&mut self) -> [(&'static str, &mut String); 1] {
        self.credential.secret_fields()
    }

    /// Resolve the fields, the environment's variables and the vault
    /// secret into the client's config.
    pub fn resolve(
        &self,
        secrets: &dyn SecretStore,
        lookup: &dyn Fn(&str) -> std::result::Result<String, Vec<String>>,
    ) -> std::result::Result<ElasticConfig, AuthError> {
        let address = |raw: &str| {
            lookup(raw)
                .map(|u| u.trim().trim_end_matches('/').to_string())
                .map_err(AuthError::MissingVariables)
        };
        let url = address(&self.url)?;
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return Err(AuthError::Secret(
                "The server's address must start with http:// or https://.".into(),
            ));
        }
        let kibana_url = address(&self.kibana_url)?;
        let auth = self
            .credential
            .clone()
            .allowed(AUTH_KINDS)
            .resolve(secrets, lookup)?;
        let missing = match &auth {
            Auth::Password { user, .. } if user.trim().is_empty() => Some("Enter the username."),
            Auth::Token { token, .. } if token.trim().is_empty() => Some("Enter the token."),
            Auth::ApiKey { key, .. } if key.trim().is_empty() => Some("Enter the API key."),
            _ => None,
        };
        if let Some(what) = missing {
            return Err(AuthError::Secret(what.into()));
        }
        Ok(ElasticConfig {
            url,
            auth,
            tls: Tls {
                verify: self.tls_verify,
                ca_file: Some(self.ca_file.trim())
                    .filter(|p| !p.is_empty())
                    .map(std::path::PathBuf::from),
            },
            timeout: TIMEOUT,
            kibana_url,
            index_pattern: self.index_pattern.trim().to_string(),
        })
    }
}

/// Which of the two products answered.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Product {
    #[default]
    Elasticsearch,
    OpenSearch,
}

impl Product {
    pub fn name(self) -> &'static str {
        match self {
            Product::Elasticsearch => "Elasticsearch",
            Product::OpenSearch => "OpenSearch",
        }
    }
}

/// What `GET /` says.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Info {
    pub product: Product,
    /// 8.15.3
    pub version: String,
    /// The cluster's name.
    pub cluster: String,
}

impl Info {
    /// The version as its three numbers; zeros when it could not be read.
    pub fn numbers(&self) -> [u32; 3] {
        crate::grafana::parse_version(&self.version).unwrap_or_default()
    }

    /// Whether this server has a point-in-time API: Elasticsearch from
    /// 7.10, OpenSearch from 2.4.
    pub fn has_pit(&self) -> bool {
        match self.product {
            Product::Elasticsearch => self.numbers() >= [7, 10, 0],
            Product::OpenSearch => self.numbers() >= [2, 4, 0],
        }
    }

    /// "Elasticsearch 8.15.3 · docker-cluster", for Test Connection.
    pub fn describe(&self) -> String {
        let named = format!("{} {}", self.product.name(), self.version);
        if self.cluster.is_empty() {
            named.trim().to_string()
        } else {
            format!("{} · {}", named.trim(), self.cluster)
        }
    }
}

/// What `GET /_cluster/health` says.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Health {
    /// green, yellow or red.
    pub status: String,
    pub nodes: u64,
    pub data_nodes: u64,
    pub active_shards: u64,
    pub relocating_shards: u64,
    pub initializing_shards: u64,
    pub unassigned_shards: u64,
}

/// One index of `GET /_cat/indices`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Index {
    pub name: String,
    /// green, yellow or red; empty for a closed index.
    pub health: String,
    /// open or close.
    pub status: String,
    /// Documents as Lucene counts them: each nested object is one of its
    /// own, so an index of documents with nested fields reads higher here
    /// than a search's total (60 orders with their items read as 185).
    pub docs: u64,
    pub deleted: u64,
    pub size_bytes: u64,
    pub primaries: u32,
    pub replicas: u32,
}

impl Index {
    /// A `.`-prefixed index is the server's own.
    pub fn hidden(&self) -> bool {
        self.name.starts_with('.')
    }
}

/// One row of `GET /_cat/aliases`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Alias {
    pub alias: String,
    pub index: String,
    /// Whether the alias filters what it shows.
    pub filtered: bool,
    pub routing_index: String,
    pub routing_search: String,
    pub is_write_index: bool,
}

/// One hit of a search.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Hit {
    pub index: String,
    pub id: String,
    pub score: Option<f64>,
    pub source: Value,
    /// The hit's sort values, where the search sorted: what the next
    /// page's `search_after` takes.
    pub sort: Vec<Value>,
}

/// One page of a search.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Page {
    pub hits: Vec<Hit>,
    /// How many documents match, as far as the server counted.
    pub total: u64,
    /// The server stopped counting: `total` is a lower bound.
    pub total_is_lower_bound: bool,
    pub took_ms: u64,
    /// How many shards were asked; none means the pattern matched no index.
    pub shards: u64,
    /// The first failed shard's reason, where some failed and the rest
    /// answered.
    pub shard_failure: Option<String>,
    /// The answer's aggregations, or null.
    pub aggregations: Value,
    /// The point in time to use for the next page, when the search ran in
    /// one.
    pub pit_id: Option<String>,
}

pub struct Elastic {
    cfg: ElasticConfig,
    http: Http,
    /// The answer of `GET /`, asked once: it decides which of the two
    /// products' spellings a call uses.
    info: tokio::sync::OnceCell<Info>,
}

impl Elastic {
    pub fn new(cfg: ElasticConfig) -> Result<Elastic> {
        let auth = match &cfg.auth {
            // Elasticsearch wants a scheme word before the key, and
            // `Auth::ApiKey` sends its key as given.
            Auth::ApiKey { key, .. } => Auth::ApiKey {
                header: "Authorization".into(),
                key: format!("ApiKey {}", key.trim()),
            },
            Auth::Token { token, .. } => Auth::Token {
                user: String::new(),
                token: token.clone(),
            },
            other => other.clone(),
        };
        let http = Http::with_tls(&cfg.url, auth, TokenAs::Bearer, cfg.timeout, &cfg.tls)?
            .with_header("Accept", "application/json");
        Ok(Elastic {
            cfg,
            http,
            info: tokio::sync::OnceCell::new(),
        })
    }

    /// The cluster's address, without a trailing slash.
    pub fn base(&self) -> &str {
        &self.http.base
    }

    /// The profile this client was built from.
    pub fn config(&self) -> &ElasticConfig {
        &self.cfg
    }

    /// Send, and read the answer whole. Sent raw: `Http::send` replaces a
    /// refusal with the generic status sentence, which would hide the
    /// server's own explanation (`error.root_cause`).
    async fn call(&self, rb: RequestBuilder) -> Result<(StatusCode, String)> {
        let mut resp = rb.send().await.map_err(|e| transport_sentence(&e))?;
        let status = resp.status();
        let cap = if status.is_success() {
            MAX_ANSWER
        } else {
            MAX_REFUSAL
        };
        let mut body: Vec<u8> = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(|e| transport_sentence(&e))? {
            if body.len() + chunk.len() > cap {
                if status.is_success() {
                    return Err(format!(
                        "the answer is larger than {} MiB: ask for fewer documents",
                        MAX_ANSWER / (1024 * 1024)
                    ));
                }
                body.extend_from_slice(&chunk[..cap - body.len()]);
                break;
            }
            body.extend_from_slice(&chunk);
        }
        Ok((status, String::from_utf8_lossy(&body).into_owned()))
    }

    /// Send, and read a JSON answer; a refusal is the server's sentence.
    async fn json(&self, rb: RequestBuilder) -> Result<Value> {
        let (status, text) = self.call(rb).await?;
        if !status.is_success() {
            return Err(error_sentence(status, &text));
        }
        if text.trim().is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_str(&text).map_err(|e| format!("the server's answer was not JSON: {e}"))
    }

    async fn get(&self, path: &str) -> Result<Value> {
        self.json(self.http.request(Method::GET, path)).await
    }

    /// `GET /`: the product, its version and the cluster's name. Asked
    /// once per client.
    pub async fn info(&self) -> Result<Info> {
        self.info
            .get_or_try_init(|| async {
                let info = parse_info(&self.get("/").await?);
                if info.version.is_empty() {
                    return Err(
                        "this address answered, but not as Elasticsearch or OpenSearch does: \
                         check the URL"
                            .to_string(),
                    );
                }
                Ok(info)
            })
            .await
            .cloned()
    }

    /// `GET /_cluster/health`.
    pub async fn health(&self) -> Result<Health> {
        Ok(parse_health(&self.get("/_cluster/health").await?))
    }

    /// Every index, open and closed, by name.
    pub async fn indices(&self) -> Result<Vec<Index>> {
        let v = self
            .get("/_cat/indices?format=json&bytes=b&expand_wildcards=open,closed")
            .await?;
        Ok(parse_indices(&v))
    }

    /// `GET /<index>/_mapping`: each index the name or pattern matches,
    /// with its mappings.
    pub async fn mapping(&self, index: &str) -> Result<Value> {
        self.get(&format!("/{}/_mapping", index_seg(index))).await
    }

    /// Every alias, by name.
    pub async fn aliases(&self) -> Result<Vec<Alias>> {
        Ok(parse_aliases(&self.get("/_cat/aliases?format=json").await?))
    }

    /// What manages an index's lifecycle, as the server explains it: ILM
    /// on Elasticsearch, ISM on OpenSearch. `None` where the server has
    /// neither for it (a 400 or a 404).
    pub async fn lifecycle(&self, index: &str) -> Result<Option<Value>> {
        let path = match self.info().await?.product {
            Product::Elasticsearch => format!("/{}/_ilm/explain", index_seg(index)),
            Product::OpenSearch => format!("/_plugins/_ism/explain/{}", index_seg(index)),
        };
        let (status, text) = self.call(self.http.request(Method::GET, &path)).await?;
        if matches!(status.as_u16(), 400 | 404) {
            return Ok(None);
        }
        if !status.is_success() {
            return Err(error_sentence(status, &text));
        }
        serde_json::from_str(&text)
            .map(Some)
            .map_err(|e| format!("the server's answer was not JSON: {e}"))
    }

    /// `POST /<index>/_search` with a body. It reads, whatever the body
    /// says.
    pub async fn search(&self, index: &str, body: &Value) -> Result<Page> {
        let path = format!("/{}/_search", index_seg(index));
        let v = self
            .json(self.http.request(Method::POST, &path).json(body))
            .await?;
        Ok(parse_page(&v))
    }

    /// Open a point in time over an index or pattern, so a run of pages
    /// is not skewed by documents indexed meanwhile. `None` on a server
    /// that has no point-in-time API; the caller pages by time alone.
    pub async fn open_pit(&self, index: &str) -> Result<Option<String>> {
        let info = self.info().await?;
        if !info.has_pit() {
            return Ok(None);
        }
        let (path, key) = match info.product {
            Product::Elasticsearch => (
                format!("/{}/_pit?keep_alive={PIT_KEEP_ALIVE}", index_seg(index)),
                "id",
            ),
            Product::OpenSearch => (
                format!(
                    "/{}/_search/point_in_time?keep_alive={PIT_KEEP_ALIVE}",
                    index_seg(index)
                ),
                "pit_id",
            ),
        };
        let v = self.json(self.http.request(Method::POST, &path)).await?;
        let id = s(&v, key);
        if id.is_empty() {
            return Err("the server opened no point in time".into());
        }
        Ok(Some(id))
    }

    /// One page inside a point in time: the body's own index is the point
    /// in time's, so the request names none.
    pub async fn search_pit(&self, pit: &str, mut body: Value) -> Result<Page> {
        if let Some(obj) = body.as_object_mut() {
            obj.insert(
                "pit".into(),
                json!({ "id": pit, "keep_alive": PIT_KEEP_ALIVE }),
            );
        }
        let v = self
            .json(self.http.request(Method::POST, "/_search").json(&body))
            .await?;
        Ok(parse_page(&v))
    }

    /// Close a point in time. One that already expired is not an error.
    pub async fn close_pit(&self, pit: &str) -> Result<()> {
        let (path, body) = match self.info().await?.product {
            Product::Elasticsearch => ("/_pit", json!({ "id": pit })),
            Product::OpenSearch => ("/_search/point_in_time", json!({ "pit_id": [pit] })),
        };
        let (status, text) = self
            .call(self.http.request(Method::DELETE, path).json(&body))
            .await?;
        if status.is_success() || status == StatusCode::NOT_FOUND {
            Ok(())
        } else {
            Err(error_sentence(status, &text))
        }
    }
}

/// An index name, a pattern or a comma-separated list as one path
/// segment: `*` and `,` stay as they are, everything else that is not a
/// plain character is percent-encoded, so a name can never reach another
/// endpoint. Empty reads as every index.
pub fn index_seg(index: &str) -> String {
    let index = index.trim();
    if index.is_empty() {
        return "_all".into();
    }
    seg(index).replace("%2A", "*").replace("%2C", ",")
}

/// A refusal in words: the server's own explanation
/// (`error.root_cause[0].reason`, else `error.reason`) with its type
/// beside it, else the status as `service_http::status_error` says it.
pub fn error_sentence(status: StatusCode, body: &str) -> String {
    let said = serde_json::from_str::<Value>(body).ok().and_then(|v| {
        let error = v.get("error")?;
        let cause = error
            .pointer("/root_cause/0")
            .filter(|c| !s(c, "reason").is_empty())
            .unwrap_or(error);
        let reason = s(cause, "reason");
        if reason.is_empty() {
            return None;
        }
        let ty = s(cause, "type");
        Some(if ty.is_empty() {
            reason
        } else {
            format!("{reason} ({ty})")
        })
    });
    said.unwrap_or_else(|| status_error(status, body))
}

/// The messages of an error and of everything it was caused by, outermost
/// first.
fn error_chain(e: &dyn std::error::Error) -> Vec<String> {
    let mut out = vec![e.to_string()];
    let mut source = e.source();
    while let Some(inner) = source {
        out.push(inner.to_string());
        source = inner.source();
    }
    out
}

/// The innermost message of a failed TLS handshake, where the chain has
/// one about the certificate.
fn certificate_failure(chain: &[String]) -> Option<&str> {
    chain
        .iter()
        .rev()
        .find(|m| m.to_ascii_lowercase().contains("certificate"))
        .map(String::as_str)
}

/// A request that got no answer, in words. A certificate that was not
/// accepted is a connect error too, and "nothing answered" would be wrong
/// for it.
fn transport_sentence(e: &reqwest::Error) -> String {
    match certificate_failure(&error_chain(e)) {
        Some(why) => format!(
            "the server's certificate was not accepted ({why}): give its CA file, or turn \
             Verify TLS off"
        ),
        None => transport_error(e),
    }
}

/// A count a `_cat` API gives as text, or null for a closed index.
fn count(v: &Value, key: &str) -> u64 {
    s(v, key).trim().parse().unwrap_or(0)
}

/// The answer of `GET /`. OpenSearch names itself in
/// `version.distribution`; Elasticsearch has no such key.
pub fn parse_info(v: &Value) -> Info {
    let version = v.get("version").cloned().unwrap_or(Value::Null);
    Info {
        product: if s(&version, "distribution").eq_ignore_ascii_case("opensearch") {
            Product::OpenSearch
        } else {
            Product::Elasticsearch
        },
        version: s(&version, "number"),
        cluster: s(v, "cluster_name"),
    }
}

/// The answer of `GET /_cluster/health`.
pub fn parse_health(v: &Value) -> Health {
    let n = |k: &str| v.get(k).and_then(Value::as_u64).unwrap_or(0);
    Health {
        status: s(v, "status"),
        nodes: n("number_of_nodes"),
        data_nodes: n("number_of_data_nodes"),
        active_shards: n("active_shards"),
        relocating_shards: n("relocating_shards"),
        initializing_shards: n("initializing_shards"),
        unassigned_shards: n("unassigned_shards"),
    }
}

/// The rows of `GET /_cat/indices?format=json&bytes=b`, by name.
pub fn parse_indices(v: &Value) -> Vec<Index> {
    let mut out: Vec<Index> = v
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .map(|i| Index {
            name: s(i, "index"),
            health: s(i, "health"),
            status: s(i, "status"),
            docs: count(i, "docs.count"),
            deleted: count(i, "docs.deleted"),
            size_bytes: count(i, "store.size"),
            primaries: count(i, "pri") as u32,
            replicas: count(i, "rep") as u32,
        })
        .filter(|i| !i.name.is_empty())
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// The rows of `GET /_cat/aliases?format=json`, by alias then index. The
/// API writes `-` for nothing.
pub fn parse_aliases(v: &Value) -> Vec<Alias> {
    let text = |a: &Value, k: &str| Some(s(a, k)).filter(|t| t != "-").unwrap_or_default();
    let mut out: Vec<Alias> = v
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .map(|a| Alias {
            alias: s(a, "alias"),
            index: s(a, "index"),
            filtered: !matches!(s(a, "filter").as_str(), "" | "-"),
            routing_index: text(a, "routing.index"),
            routing_search: text(a, "routing.search"),
            is_write_index: s(a, "is_write_index") == "true",
        })
        .filter(|a| !a.alias.is_empty())
        .collect();
    out.sort_by(|a, b| (&a.alias, &a.index).cmp(&(&b.alias, &b.index)));
    out
}

/// One page out of a `_search` answer.
pub fn parse_page(v: &Value) -> Page {
    let hits = v
        .pointer("/hits/hits")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .map(|h| Hit {
            index: s(h, "_index"),
            id: s(h, "_id"),
            score: h.get("_score").and_then(Value::as_f64),
            source: h.get("_source").cloned().unwrap_or(Value::Null),
            sort: h
                .get("sort")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default(),
        })
        .collect();
    // An object since 7.0; a bare number from a server asked for one.
    let (total, total_is_lower_bound) = match v.pointer("/hits/total") {
        Some(Value::Number(n)) => (n.as_u64().unwrap_or(0), false),
        Some(t) => (
            t.get("value").and_then(Value::as_u64).unwrap_or(0),
            s(t, "relation") == "gte",
        ),
        None => (0, false),
    };
    Page {
        hits,
        total,
        total_is_lower_bound,
        took_ms: v.get("took").and_then(Value::as_u64).unwrap_or(0),
        shards: v
            .pointer("/_shards/total")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        shard_failure: v
            .pointer("/_shards/failures/0/reason")
            .map(|r| s(r, "reason"))
            .filter(|r| !r.is_empty()),
        aggregations: v.get("aggregations").cloned().unwrap_or(Value::Null),
        pit_id: Some(s(v, "pit_id")).filter(|p| !p.is_empty()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::SecretRef;

    /// A vault that is locked: a `secret:` reference cannot be read.
    struct Locked;
    impl SecretStore for Locked {
        fn is_locked(&self) -> bool {
            true
        }
        fn exists(&self) -> bool {
            true
        }
        fn unlock(&self, _: &secrecy::SecretString) -> crate::secrets::Result<()> {
            Ok(())
        }
        fn lock(&self) {}
        fn get(&self, _: &SecretRef) -> crate::secrets::Result<secrecy::SecretString> {
            Err(crate::secrets::SecretError::Locked)
        }
        fn set(
            &self,
            _: &SecretRef,
            _: &str,
            _: &secrecy::SecretString,
        ) -> crate::secrets::Result<()> {
            Err(crate::secrets::SecretError::Locked)
        }
        fn delete(&self, _: &SecretRef) -> crate::secrets::Result<()> {
            Ok(())
        }
        fn list(&self) -> crate::secrets::Result<Vec<(SecretRef, String)>> {
            Ok(Vec::new())
        }
    }

    fn same(v: &str) -> std::result::Result<String, Vec<String>> {
        Ok(v.to_string())
    }

    fn fields(auth: &str, user: &str, secret: &str) -> ElasticFields {
        ElasticFields {
            url: "https://es.example.com:9200/".into(),
            credential: Credential {
                auth: auth.into(),
                user: user.into(),
                secret: secret.into(),
                header: String::new(),
            },
            tls_verify: true,
            ca_file: String::new(),
            kibana_url: "https://kibana.example.com/s/ops/".into(),
            index_pattern: " logs-* ".into(),
        }
    }

    #[test]
    fn the_fields_round_trip_through_the_kinds_own_table() {
        let mut f = fields("api-key", "", "secret:01J0000000000000000000000");
        f.tls_verify = false;
        f.ca_file = "company-ca.pem".into();
        let mut table = toml::Table::new();
        f.write_into(&mut table);
        // The table is named after the kind, at the profile's top level.
        assert!(table.get("elasticsearch").is_some_and(|t| t.is_table()));
        assert_eq!(ElasticFields::from_table(&table), f);
        // A profile with no table yet has no credential and checks TLS.
        let fresh = ElasticFields::default();
        assert_eq!(fresh.credential.auth, "none");
        assert!(fresh.tls_verify);
    }

    #[test]
    fn the_secret_is_filed_under_what_it_is() {
        let mut key = fields("api-key", "", "typed");
        assert_eq!(key.secret_fields()[0].0, "API key");
        let mut pw = fields("password", "elastic", "typed");
        let [(label, value)] = pw.secret_fields();
        assert_eq!(label, "password");
        *value = "secret:01J0000000000000000000000".into();
        assert_eq!(pw.credential.secret, "secret:01J0000000000000000000000");
    }

    #[test]
    fn a_profile_resolves_into_the_clients_config() {
        let cfg = fields("password", "elastic", "pw-7f3a")
            .resolve(&Locked, &same)
            .expect("resolved");
        assert_eq!(cfg.url, "https://es.example.com:9200");
        assert_eq!(cfg.kibana_url, "https://kibana.example.com/s/ops");
        assert_eq!(cfg.index_pattern, "logs-*");
        assert_eq!(
            cfg.auth,
            Auth::Password {
                user: "elastic".into(),
                password: "pw-7f3a".into()
            }
        );
        assert_eq!(cfg.tls, Tls::default());
        // The config can be logged: its debug form holds no secret.
        assert!(!format!("{cfg:?}").contains("pw-7f3a"), "{cfg:?}");
    }

    #[test]
    fn what_cannot_be_resolved_is_said() {
        // A vault secret needs the vault.
        let locked = fields("token", "", "secret:01J0000000000000000000000");
        assert_eq!(
            locked.resolve(&Locked, &same).unwrap_err(),
            AuthError::VaultLocked
        );
        // A variable the environment does not define is named.
        let mut var = fields("none", "", "");
        var.url = "{{ES_URL}}".into();
        let env = |v: &str| match v {
            "{{ES_URL}}" => Err(vec!["ES_URL".to_string()]),
            other => Ok(other.to_string()),
        };
        assert_eq!(
            var.resolve(&Locked, &env).unwrap_err(),
            AuthError::MissingVariables(vec!["ES_URL".into()])
        );
        // An address without its scheme, and a credential half filled in.
        let mut bare = fields("none", "", "");
        bare.url = "es.example.com:9200".into();
        assert!(matches!(
            bare.resolve(&Locked, &same),
            Err(AuthError::Secret(_))
        ));
        for (auth, user) in [("password", ""), ("token", ""), ("api-key", "")] {
            let e = fields(auth, user, "").resolve(&Locked, &same).unwrap_err();
            assert!(
                matches!(&e, AuthError::Secret(m) if m.starts_with("Enter the")),
                "{auth}: {e}"
            );
        }
        // No credential at all is an answer: a server on a developer's machine.
        assert_eq!(
            fields("none", "", "").resolve(&Locked, &same).unwrap().auth,
            Auth::None
        );
    }

    #[test]
    fn ntlm_is_not_a_kind_this_client_sends() {
        let mut table = toml::Table::new();
        fields("ntlm", "DEMO\\dev", "pw").write_into(&mut table);
        assert_eq!(ElasticFields::from_table(&table).credential.auth, "none");
        assert_eq!(
            fields("ntlm", "DEMO\\dev", "pw")
                .resolve(&Locked, &same)
                .unwrap()
                .auth,
            Auth::None
        );
    }

    #[test]
    fn the_product_is_read_from_the_root_answer() {
        // Elasticsearch 8.15.3, as the bench's server answers.
        let es = parse_info(&json!({
            "name": "9bdb92ccdf82", "cluster_name": "docker-cluster",
            "version": { "number": "8.15.3", "build_flavor": "default" },
            "tagline": "You Know, for Search"
        }));
        assert_eq!(es.product, Product::Elasticsearch);
        assert_eq!(es.describe(), "Elasticsearch 8.15.3 · docker-cluster");
        assert!(es.has_pit());
        // OpenSearch names itself in version.distribution.
        let os = parse_info(&json!({
            "cluster_name": "search",
            "version": { "distribution": "opensearch", "number": "2.11.0" }
        }));
        assert_eq!(os.product, Product::OpenSearch);
        assert_eq!(os.describe(), "OpenSearch 2.11.0 · search");
        assert!(os.has_pit());
        // The point in time came with 7.10 and with OpenSearch 2.4.
        let at = |product, version: &str| Info {
            product,
            version: version.into(),
            cluster: String::new(),
        };
        assert!(at(Product::Elasticsearch, "7.10.2").has_pit());
        assert!(!at(Product::Elasticsearch, "7.9.3").has_pit());
        assert!(at(Product::OpenSearch, "2.4.0").has_pit());
        assert!(!at(Product::OpenSearch, "1.3.14").has_pit());
        assert!(!at(Product::Elasticsearch, "").has_pit());
    }

    #[test]
    fn the_servers_own_explanation_is_the_sentence() {
        // A bad query, as Elasticsearch 8.15 refuses it: the root cause,
        // not "all shards failed".
        let bad = r#"{"error":{"root_cause":[{"type":"query_shard_exception","reason":"Failed to parse query [level:(]","index":"hs-logs"}],"type":"search_phase_execution_exception","reason":"all shards failed","phase":"query"},"status":400}"#;
        assert_eq!(
            error_sentence(StatusCode::BAD_REQUEST, bad),
            "Failed to parse query [level:(] (query_shard_exception)"
        );
        // No root cause: the error's own reason.
        let plain = r#"{"error":{"type":"illegal_argument_exception","reason":"request [/x] contains unrecognized parameter: [y]"},"status":400}"#;
        assert_eq!(
            error_sentence(StatusCode::BAD_REQUEST, plain),
            "request [/x] contains unrecognized parameter: [y] (illegal_argument_exception)"
        );
        // An error that is a string, and one that is no JSON at all, are
        // the status in words.
        assert_eq!(
            error_sentence(
                StatusCode::METHOD_NOT_ALLOWED,
                r#"{"error":"Incorrect HTTP method for uri [/_pit]","status":405}"#
            ),
            "the server answered 405: Incorrect HTTP method for uri [/_pit]"
        );
        assert_eq!(
            error_sentence(StatusCode::UNAUTHORIZED, "Unauthorized"),
            "the server refused the credentials (401): Unauthorized"
        );
        assert_eq!(
            error_sentence(StatusCode::BAD_GATEWAY, "<html>Bad Gateway</html>"),
            "the server answered 502"
        );
    }

    #[test]
    fn a_certificate_that_was_not_accepted_is_told_from_a_closed_port() {
        let chain = vec![
            "error sending request for url (https://es.example.com:9200/)".to_string(),
            "client error (Connect)".to_string(),
            "invalid peer certificate: UnknownIssuer".to_string(),
        ];
        assert_eq!(
            certificate_failure(&chain),
            Some("invalid peer certificate: UnknownIssuer")
        );
        let refused = vec![
            "error sending request".to_string(),
            "tcp connect error".to_string(),
            "connection refused".to_string(),
        ];
        assert_eq!(certificate_failure(&refused), None);
    }

    #[test]
    fn an_index_pattern_is_one_path_segment() {
        assert_eq!(index_seg("hs-logs"), "hs-logs");
        assert_eq!(index_seg(" logs-*,app-* "), "logs-*,app-*");
        // Date math, and anything that would leave the segment.
        assert_eq!(index_seg("<logs-{now/d}>"), "%3Clogs-%7Bnow%2Fd%7D%3E");
        assert_eq!(
            index_seg("../_cluster/settings"),
            "..%2F_cluster%2Fsettings"
        );
        assert_eq!(index_seg(""), "_all");
    }

    #[test]
    fn a_search_answer_is_its_hits_and_its_counters() {
        let page = parse_page(&json!({
            "took": 13, "timed_out": false,
            "_shards": { "total": 2, "successful": 1, "skipped": 0, "failed": 1,
                "failures": [{ "shard": 0, "index": "old", "reason": {
                    "type": "query_shard_exception",
                    "reason": "No mapping found for [@timestamp] in order to sort on" } }] },
            "pit_id": "p1",
            "hits": { "total": { "value": 10000, "relation": "gte" }, "max_score": null,
                "hits": [{ "_index": "hs-logs", "_id": "log-0359", "_score": null,
                    "_source": { "message": "payment 1011 authorised" },
                    "sort": [1794008622000i64, 359] }] },
            "aggregations": { "levels": { "buckets": [] } }
        }));
        assert_eq!(page.hits.len(), 1);
        assert_eq!(page.hits[0].id, "log-0359");
        assert_eq!(page.hits[0].score, None);
        assert_eq!(page.hits[0].sort, vec![json!(1794008622000i64), json!(359)]);
        assert_eq!((page.total, page.total_is_lower_bound), (10_000, true));
        assert_eq!((page.took_ms, page.shards), (13, 2));
        assert_eq!(
            page.shard_failure.as_deref(),
            Some("No mapping found for [@timestamp] in order to sort on")
        );
        assert_eq!(page.pit_id.as_deref(), Some("p1"));
        assert!(page.aggregations.get("levels").is_some());
        // A bare total, and an answer with nothing in it.
        let old = parse_page(&json!({ "hits": { "total": 7, "hits": [] } }));
        assert_eq!((old.total, old.total_is_lower_bound), (7, false));
        assert_eq!(parse_page(&json!({})), Page::default());
    }
}
