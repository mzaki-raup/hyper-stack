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

pub mod kibana;

use std::time::Duration;

use reqwest::{Method, RequestBuilder, StatusCode};
use serde_json::{Map, Value, json};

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
    pub index_pattern: String,
}

/// What an address that carries a user name or a password is told. A
/// sign-in there would be saved as plain text and sent as Basic behind
/// the form's back; the form says the same in its own language
/// (`conn-elastic-url-sign-in`).
pub const SIGN_IN_IN_ADDRESS: &str =
    "Put the sign-in in the Credential fields, not in the address.";

/// What a profile resolved without the part its credential kind needs is
/// told, and an address that is not `http` or `https`. Named, so a tab
/// can say them in the reader's language.
pub const ENTER_USERNAME: &str = "Enter the username.";
pub const ENTER_TOKEN: &str = "Enter the token.";
pub const ENTER_API_KEY: &str = "Enter the API key.";
pub const ADDRESS_SCHEME: &str = "The server's address must start with http:// or https://.";

/// Where an address's sign-in is: the bytes of `user:password@` before its
/// host, where it has one. Read from the text, so an address that is not
/// one yet (no scheme, a `{{variable}}`) is still looked at.
fn sign_in_span(url: &str) -> Option<std::ops::Range<usize>> {
    let start = url.find("://").map_or(0, |i| i + 3);
    let rest = &url[start..];
    let authority = &rest[..rest.find(['/', '?', '#']).unwrap_or(rest.len())];
    authority.rfind('@').map(|at| start..start + at + 1)
}

/// Whether an address carries a user name or a password.
pub fn has_sign_in(url: &str) -> bool {
    sign_in_span(url).is_some()
}

/// An address without its user name and password, for anywhere it is
/// shown: a profile written by hand can hold one the form would refuse.
pub fn without_sign_in(url: &str) -> String {
    match sign_in_span(url) {
        Some(span) => format!("{}{}", &url[..span.start], &url[span.end..]),
        None => url.to_string(),
    }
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

    /// Whether the cluster's address or Kibana's carries a sign-in, as the
    /// form holds them: such a profile is not saved.
    pub fn address_has_sign_in(&self) -> bool {
        has_sign_in(&self.url) || has_sign_in(&self.kibana_url)
    }

    /// The address's host and port, for a list row or a dashboard card:
    /// no scheme, no sign-in, no path. Read from the text as the profile
    /// holds it, so a variable in it is shown by its name.
    pub fn host(&self) -> String {
        let url = without_sign_in(self.url.trim());
        let rest = url.split_once("://").map_or(url.as_str(), |(_, r)| r);
        rest[..rest.find(['/', '?', '#']).unwrap_or(rest.len())].to_string()
    }

    /// An address with its variables put in, trimmed, without a trailing
    /// slash: `http` or `https`, and no sign-in.
    fn address(
        raw: &str,
        lookup: &dyn Fn(&str) -> std::result::Result<String, Vec<String>>,
    ) -> std::result::Result<String, AuthError> {
        let url = lookup(raw)
            .map(|u| u.trim().trim_end_matches('/').to_string())
            .map_err(AuthError::MissingVariables)?;
        if has_sign_in(&url) {
            return Err(AuthError::Secret(SIGN_IN_IN_ADDRESS.into()));
        }
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return Err(AuthError::Secret(ADDRESS_SCHEME.into()));
        }
        Ok(url)
    }

    /// Kibana's base (or OpenSearch Dashboards'), without a trailing
    /// slash; empty when the profile names none. Resolved where a link is
    /// built, not with the cluster: a variable it names and the
    /// environment lacks is no reason for the cluster not to open.
    pub fn kibana_url(
        &self,
        lookup: &dyn Fn(&str) -> std::result::Result<String, Vec<String>>,
    ) -> std::result::Result<String, AuthError> {
        if self.kibana_url.trim().is_empty() {
            return Ok(String::new());
        }
        Self::address(&self.kibana_url, lookup)
    }

    /// Resolve the fields, the environment's variables and the vault
    /// secret into the client's config. Nothing is read from disk here:
    /// the CA file is opened when the client is built, on the runtime.
    pub fn resolve(
        &self,
        secrets: &dyn SecretStore,
        lookup: &dyn Fn(&str) -> std::result::Result<String, Vec<String>>,
    ) -> std::result::Result<ElasticConfig, AuthError> {
        let url = Self::address(&self.url, lookup)?;
        let auth = self
            .credential
            .clone()
            .allowed(AUTH_KINDS)
            .resolve(secrets, lookup)?;
        let missing = match &auth {
            Auth::Password { user, .. } if user.trim().is_empty() => Some(ENTER_USERNAME),
            Auth::Token { token, .. } if token.trim().is_empty() => Some(ENTER_TOKEN),
            Auth::ApiKey { key, .. } if key.trim().is_empty() => Some(ENTER_API_KEY),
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

    /// The product's spelling of the point-in-time API.
    pub fn pit_api(self) -> PitApi {
        match self {
            Product::Elasticsearch => PitApi::Elasticsearch,
            Product::OpenSearch => PitApi::OpenSearch,
        }
    }
}

/// Which product's spelling of the point-in-time API a request uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PitApi {
    /// `POST /<index>/_pit` and `DELETE /_pit`, Elasticsearch 7.10 on.
    Elasticsearch,
    /// `POST /<index>/_search/point_in_time` and `DELETE` of the same,
    /// OpenSearch 2.4 on.
    OpenSearch,
}

/// What `GET /` says.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Info {
    pub product: Product,
    /// 8.15.3
    pub version: String,
    /// The cluster's name.
    pub cluster: String,
    /// Elasticsearch's `version.build_flavor`: `default`, or `oss` for the
    /// build without the licensed features. Empty where the server names
    /// none.
    pub flavor: String,
}

impl Info {
    /// The version as its three numbers; zeros when it could not be read.
    pub fn numbers(&self) -> [u32; 3] {
        crate::grafana::parse_version(&self.version).unwrap_or_default()
    }

    /// Whether this server should have a point-in-time API: Elasticsearch
    /// from 7.10 - but not its OSS build, which never had one, nor the
    /// managed domains made from it - and OpenSearch from 2.4. A server
    /// that refuses to open one all the same is answered in
    /// [`Elastic::open_pit`].
    pub fn has_pit(&self) -> bool {
        match self.product {
            Product::Elasticsearch => self.numbers() >= [7, 10, 0] && self.flavor != "oss",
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
    /// The server's `index.hidden` setting: an index made hidden whatever
    /// its name (OpenSearch's `top_queries-*`, a user's own).
    pub hidden_setting: bool,
}

impl Index {
    /// A hidden index: one whose name starts with a dot - the server's
    /// own - or one the server hides by its `index.hidden` setting.
    pub fn hidden(&self) -> bool {
        self.name.starts_with('.') || self.hidden_setting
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

/// One row of `GET /_data_stream`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DataStream {
    pub name: String,
    /// `green`, `yellow` or `red`; empty where the server gives none.
    pub health: String,
    /// How many backing indices it has.
    pub backing: u64,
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
    /// How many of them failed while the rest answered: the page is then
    /// only part of what matches.
    pub failed_shards: u64,
    /// The first failed shard's reason, where some failed and the rest
    /// answered.
    pub shard_failure: Option<String>,
    /// The search ran out of time before every shard had answered: the
    /// page is only part of what matches.
    pub timed_out: bool,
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
        let http = Http::with_tls(
            &cfg.url,
            wire_auth(&cfg.auth),
            TokenAs::Bearer,
            cfg.timeout,
            &cfg.tls,
        )?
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

    /// Every index - open, closed and hidden - by name. The hidden ones
    /// are asked for too (the backing indices of a data stream are
    /// hidden): a list that wants none drops them by [`Index::hidden`].
    ///
    /// `_cat/indices` has no column for an index's `index.hidden` setting,
    /// so the setting is asked for beside it, for every index at once
    /// (`_all/_settings/index.hidden`, which names only the indices that
    /// set it). A credential that may not read settings is no failure: the
    /// leading dot alone then decides.
    pub async fn indices(&self) -> Result<Vec<Index>> {
        let (listed, hidden) = tokio::join!(
            self.get("/_cat/indices?format=json&bytes=b&expand_wildcards=all"),
            self.get("/_all/_settings/index.hidden?expand_wildcards=all&flat_settings=true"),
        );
        let mut indices = parse_indices(&listed?);
        if let Ok(settings) = hidden {
            let hidden = parse_hidden(&settings);
            for index in &mut indices {
                index.hidden_setting = hidden.contains(&index.name);
            }
        }
        Ok(indices)
    }

    /// Every data stream, by name. None on a server that has no such API
    /// (it answers 400, 404 or 405).
    pub async fn data_streams(&self) -> Result<Vec<DataStream>> {
        let (status, text) = self
            .call(self.http.request(Method::GET, "/_data_stream"))
            .await?;
        if matches!(status.as_u16(), 400 | 404 | 405) {
            return Ok(Vec::new());
        }
        if !status.is_success() {
            return Err(error_sentence(status, &text));
        }
        let v: Value = serde_json::from_str(&text)
            .map_err(|e| format!("the server's answer was not JSON: {e}"))?;
        Ok(parse_data_streams(&v))
    }

    /// `GET /<index>/_mapping`: each index the name or pattern matches,
    /// with its mappings.
    pub async fn mapping(&self, index: &str) -> Result<Value> {
        self.get(&format!("/{}/_mapping", index_seg(index)?)).await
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
            Product::Elasticsearch => format!("/{}/_ilm/explain", index_seg(index)?),
            Product::OpenSearch => format!("/_plugins/_ism/explain/{}", index_seg(index)?),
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
        let path = format!("/{}/_search", index_seg(index)?);
        let v = self
            .json(self.http.request(Method::POST, &path).json(body))
            .await?;
        Ok(parse_page(&v))
    }

    /// Open a point in time over an index or pattern, so a run of pages
    /// is not skewed by documents indexed meanwhile. `None` on a server
    /// that has no point-in-time API; the caller pages by time alone.
    ///
    /// The version says which servers should have one, and the server has
    /// the last word: one that answers the request with 400, 404 or 405 -
    /// a build without the API behind a number that has it, a gateway
    /// that does not pass it on - has none either.
    pub async fn open_pit(&self, index: &str) -> Result<Option<String>> {
        index_seg(index)?;
        let info = self.info().await?;
        if !info.has_pit() {
            return Ok(None);
        }
        self.open_pit_as(info.product.pit_api(), index).await
    }

    /// Open a point in time in one product's spelling, without asking the
    /// server which product it is: for a caller that may not read `GET /`
    /// (an API key with no cluster privilege), or that already knows.
    /// `None` when the server refuses the request with 400, 404 or 405 -
    /// it has no such API, under that spelling at least.
    pub async fn open_pit_as(&self, api: PitApi, index: &str) -> Result<Option<String>> {
        let index = index_seg(index)?;
        let (path, key) = match api {
            PitApi::Elasticsearch => (format!("/{index}/_pit?keep_alive={PIT_KEEP_ALIVE}"), "id"),
            PitApi::OpenSearch => (
                format!("/{index}/_search/point_in_time?keep_alive={PIT_KEEP_ALIVE}"),
                "pit_id",
            ),
        };
        let (status, text) = self.call(self.http.request(Method::POST, &path)).await?;
        if matches!(status.as_u16(), 400 | 404 | 405) {
            return Ok(None);
        }
        if !status.is_success() {
            return Err(error_sentence(status, &text));
        }
        let v: Value = serde_json::from_str(&text)
            .map_err(|e| format!("the server's answer was not JSON: {e}"))?;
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
        let api = self.info().await?.product.pit_api();
        self.close_pit_as(api, pit).await
    }

    /// Close a point in time in the spelling it was opened with.
    pub async fn close_pit_as(&self, api: PitApi, pit: &str) -> Result<()> {
        let (path, body) = match api {
            PitApi::Elasticsearch => ("/_pit", json!({ "id": pit })),
            PitApi::OpenSearch => ("/_search/point_in_time", json!({ "pit_id": [pit] })),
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

/// The credential as it goes on the wire, to the cluster and to Kibana
/// alike: Elasticsearch wants a scheme word before an API key, and
/// `Auth::ApiKey` sends its key as given, in whatever header the profile
/// holds; a token is a bearer token with no user.
pub(crate) fn wire_auth(auth: &Auth) -> Auth {
    match auth {
        Auth::ApiKey { key, .. } => Auth::ApiKey {
            header: "Authorization".into(),
            key: format!("ApiKey {}", key.trim()),
        },
        Auth::Token { token, .. } => Auth::Token {
            user: String::new(),
            token: token.clone(),
        },
        other => other.clone(),
    }
}

/// An index name, a pattern or a comma-separated list as one path
/// segment, or why it cannot be one.
///
/// It is checked before it is encoded, because encoding alone does not
/// keep it in its place: `..` has nothing to encode, and a URL parser
/// takes it for "one folder up", out of a base that has a path of its
/// own. So an empty pattern, an empty part of a list, `.` and `..` as a
/// whole name, and a name holding what no index name may hold and a path
/// would read (`/`, `\`, `?`, `#`, a space, a control character) are
/// refused - date math (`<logs-{now/d}>`) with them, since it holds a
/// slash. What is left is percent-encoded but for `*` and `,`.
pub fn index_seg(index: &str) -> Result<String> {
    let index = index.trim();
    if index.is_empty() {
        return Err("the index pattern is empty".into());
    }
    for part in index.split(',') {
        if part.is_empty() {
            return Err("the index pattern has an empty name between its commas".into());
        }
        if matches!(part, "." | "..") {
            return Err(format!(
                "the index pattern cannot name {part}: it is not an index"
            ));
        }
        if let Some(c) = part
            .chars()
            .find(|c| matches!(c, '/' | '\\' | '?' | '#' | ' ') || c.is_control())
        {
            return Err(format!(
                "the index pattern holds {c:?}, which an index name cannot"
            ));
        }
    }
    Ok(seg(index).replace("%2A", "*").replace("%2C", ","))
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
pub(crate) fn transport_sentence(e: &reqwest::Error) -> String {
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
        flavor: s(&version, "build_flavor"),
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
            hidden_setting: false,
        })
        .filter(|i| !i.name.is_empty())
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// The indices `GET /_all/_settings/index.hidden?flat_settings=true` says
/// are hidden. The setting is a string (`"true"`) as the server writes it,
/// and a bool where something set it as one.
pub fn parse_hidden(v: &Value) -> std::collections::HashSet<String> {
    v.as_object()
        .into_iter()
        .flatten()
        .filter(|(_, body)| {
            matches!(
                body.pointer("/settings/index.hidden"),
                Some(Value::Bool(true))
            ) || body
                .pointer("/settings/index.hidden")
                .and_then(Value::as_str)
                .is_some_and(|s| s.eq_ignore_ascii_case("true"))
        })
        .map(|(name, _)| name.clone())
        .collect()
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

/// The answer of `GET /_data_stream`, by name.
pub fn parse_data_streams(v: &Value) -> Vec<DataStream> {
    let mut out: Vec<DataStream> = v
        .get("data_streams")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .map(|d| DataStream {
            name: s(d, "name"),
            health: s(d, "status").to_ascii_lowercase(),
            backing: d
                .get("indices")
                .and_then(Value::as_array)
                .map_or(0, |i| i.len() as u64),
        })
        .filter(|d| !d.name.is_empty())
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// The top-level keys of a search body that are not its query: with only
/// these beside a `query`, an object is a body, not a clause.
pub const SEARCH_BODY_KEYS: &[&str] = &[
    "_source",
    "aggregations",
    "aggs",
    "collapse",
    "docvalue_fields",
    "explain",
    "fields",
    "from",
    "highlight",
    "indices_boost",
    "min_score",
    "pit",
    "post_filter",
    "profile",
    "rescore",
    "runtime_mappings",
    "script_fields",
    "search_after",
    "seq_no_primary_term",
    "size",
    "sort",
    "stats",
    "stored_fields",
    "suggest",
    "terminate_after",
    "timeout",
    "track_scores",
    "track_total_hits",
    "version",
    "knn",
];

/// The query a line of text stands for, as the Logs source and the Search
/// tab's quick bar both read it: a Lucene query string, sent as
/// `query_string`; nothing, which matches everything; or, when it starts
/// with `{`, a Query DSL object sent as it is. The error is why the text
/// is not JSON.
///
/// A whole search body pasted from elsewhere - Kibana's Inspect copies
/// `size`, `sort`, `aggs` and more beside the `query` - is read as its
/// query: an object with a top-level `query` that is an object, and
/// nothing else at the top but a search body's own keys. The rest of the
/// body is left out; the caller sets its own size, sort and range.
pub fn user_query(text: &str) -> Result<Value> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(json!({ "match_all": {} }));
    }
    if !text.starts_with('{') {
        return Ok(json!({ "query_string": { "query": text } }));
    }
    let mut object = serde_json::from_str::<Map<String, Value>>(text).map_err(|e| e.to_string())?;
    let is_body = matches!(object.get("query"), Some(Value::Object(_)))
        && object
            .keys()
            .all(|k| k == "query" || SEARCH_BODY_KEYS.contains(&k.as_str()));
    if is_body {
        return Ok(object.remove("query").unwrap_or_default());
    }
    Ok(Value::Object(object))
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
        failed_shards: v
            .pointer("/_shards/failed")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        shard_failure: v
            .pointer("/_shards/failures/0/reason")
            .map(|r| s(r, "reason"))
            .filter(|r| !r.is_empty()),
        timed_out: v.get("timed_out").and_then(Value::as_bool).unwrap_or(false),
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

    /// A sign-in typed into the address would be saved as plain text and
    /// sent as Basic behind the form's back: it is refused, and the
    /// refusal does not repeat it.
    #[test]
    fn an_address_with_a_sign_in_is_refused() {
        for url in [
            "https://elastic:changeme@es.example.com:9200",
            "https://elastic@es.example.com:9200/",
            " http://:changeme@127.0.0.1:9200 ",
        ] {
            let mut f = fields("none", "", "");
            f.url = url.into();
            let e = f.resolve(&Locked, &same).unwrap_err();
            assert!(
                matches!(&e, AuthError::Secret(m) if m.starts_with("Put the sign-in")),
                "{url}: {e}"
            );
            assert!(!e.to_string().contains("changeme"), "{e}");
        }
        // An `@` further on is not a sign-in.
        let mut f = fields("none", "", "");
        f.url = "https://es.example.com:9200/a@b".into();
        assert!(f.resolve(&Locked, &same).is_ok());
    }

    /// The Kibana address is optional and is not the cluster's: a variable
    /// it names and the environment lacks does not stop the cluster's
    /// profile from resolving.
    #[test]
    fn the_cluster_resolves_whatever_the_kibana_address_is() {
        let mut f = fields("none", "", "");
        f.kibana_url = "{{KIBANA}}".into();
        let env = |v: &str| match v {
            "{{KIBANA}}" => Err(vec!["KIBANA".to_string()]),
            other => Ok(other.to_string()),
        };
        assert!(f.resolve(&Locked, &env).is_ok());
    }

    /// Resolving a profile reads nothing from disk, so it can run where
    /// the form is drawn: a CA file that is not there is found when the
    /// client is built, and that is done on the runtime.
    #[test]
    fn the_ca_file_is_read_when_the_client_is_built_not_when_the_profile_resolves() {
        let dir = tempfile::tempdir().expect("dir");
        let mut f = fields("none", "", "");
        f.ca_file = dir.path().join("none.pem").to_string_lossy().to_string();
        let cfg = f.resolve(&Locked, &same).expect("resolved without it");
        let e = Elastic::new(cfg).err().expect("no such file");
        assert!(e.contains("could not be read"), "{e}");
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
            ..Default::default()
        };
        assert!(at(Product::Elasticsearch, "7.10.2").has_pit());
        assert!(!at(Product::Elasticsearch, "7.9.3").has_pit());
        assert!(at(Product::OpenSearch, "2.4.0").has_pit());
        assert!(!at(Product::OpenSearch, "1.3.14").has_pit());
        assert!(!at(Product::Elasticsearch, "").has_pit());
        // The OSS build of 7.10 - and the managed domains made from it -
        // never had one, whatever its number says.
        let oss = parse_info(&json!({
            "cluster_name": "search",
            "version": { "number": "7.10.2", "build_flavor": "oss" }
        }));
        assert_eq!(oss.product, Product::Elasticsearch);
        assert!(!oss.has_pit());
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
    fn an_index_pattern_is_one_path_segment_or_refused() {
        let ok = |index: &str| index_seg(index).expect("a segment");
        assert_eq!(ok("hs-logs"), "hs-logs");
        assert_eq!(ok(" logs-*,app-* "), "logs-*,app-*");
        // A dot inside a name, a hidden index and an exclusion are names.
        assert_eq!(ok("logs-2026.12.03"), "logs-2026.12.03");
        assert_eq!(ok(".kibana"), ".kibana");
        assert_eq!(ok("logs-*,-logs-old"), "logs-*,-logs-old");
        // What is left over is encoded, not sent as it is.
        assert_eq!(ok("a%2Fb"), "a%252Fb");
        // What would leave the segment, or is no index at all.
        for bad in [
            "",
            " ",
            ".",
            "..",
            "logs-*,..",
            "logs-*,",
            "../_cluster/settings",
            "a/b",
            "a\\b",
            "a b",
            "a?b",
            "a#b",
            "a\nb",
            "<logs-{now/d}>",
        ] {
            let e = index_seg(bad).unwrap_err();
            assert!(e.starts_with("the index pattern"), "{bad:?}: {e}");
        }
    }

    /// A sign-in is found in the text of an address, and taken out of one
    /// that is shown.
    #[test]
    fn a_sign_in_is_found_in_an_address_and_taken_out() {
        for (url, shown) in [
            (
                "https://elastic:changeme@es.example.com:9200",
                "https://es.example.com:9200",
            ),
            ("http://elastic@127.0.0.1:9200/", "http://127.0.0.1:9200/"),
            // No scheme yet, as it is while being typed.
            ("elastic:changeme@es:9200", "es:9200"),
            // A password with an `@` of its own.
            ("https://u:p@ss@es:9200/x", "https://es:9200/x"),
        ] {
            assert!(has_sign_in(url), "{url}");
            assert_eq!(without_sign_in(url), shown);
        }
        for url in [
            "https://es.example.com:9200",
            "https://es.example.com:9200/path@x?q=a@b",
            "{{ES_URL}}",
            "",
        ] {
            assert!(!has_sign_in(url), "{url}");
            assert_eq!(without_sign_in(url), url);
        }
    }

    /// Kibana's address is resolved on its own, when a link needs it.
    #[test]
    fn the_kibana_address_is_resolved_where_it_is_used() {
        let f = fields("none", "", "");
        assert_eq!(
            f.kibana_url(&same).as_deref(),
            Ok("https://kibana.example.com/s/ops")
        );
        let mut none = fields("none", "", "");
        none.kibana_url = "  ".into();
        assert_eq!(none.kibana_url(&same).as_deref(), Ok(""));
        let mut var = fields("none", "", "");
        var.kibana_url = "{{KIBANA}}".into();
        let env = |v: &str| match v {
            "{{KIBANA}}" => Err(vec!["KIBANA".to_string()]),
            other => Ok(other.to_string()),
        };
        assert_eq!(
            var.kibana_url(&env),
            Err(AuthError::MissingVariables(vec!["KIBANA".into()]))
        );
        let mut signed = fields("none", "", "");
        signed.kibana_url = "https://elastic:changeme@kibana.example.com".into();
        assert_eq!(
            signed.kibana_url(&same),
            Err(AuthError::Secret(SIGN_IN_IN_ADDRESS.into()))
        );
        assert!(signed.address_has_sign_in());
        assert!(!f.address_has_sign_in());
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
        assert_eq!((page.failed_shards, page.timed_out), (1, false));
        assert!(parse_page(&json!({ "timed_out": true })).timed_out);
        assert_eq!(page.pit_id.as_deref(), Some("p1"));
        assert!(page.aggregations.get("levels").is_some());
        // A bare total, and an answer with nothing in it.
        let old = parse_page(&json!({ "hits": { "total": 7, "hits": [] } }));
        assert_eq!((old.total, old.total_is_lower_bound), (7, false));
        assert_eq!(parse_page(&json!({})), Page::default());
    }

    /// A card and a list row show where the cluster is, and nothing of a
    /// sign-in a hand-written profile holds.
    #[test]
    fn a_profile_is_shown_by_its_host() {
        let host = |url: &str| {
            ElasticFields {
                url: url.into(),
                ..Default::default()
            }
            .host()
        };
        assert_eq!(host("https://es.example.com:9200"), "es.example.com:9200");
        assert_eq!(host(" http://127.0.0.1:9200/ "), "127.0.0.1:9200");
        assert_eq!(host("https://es.example.com/prefix?x=1"), "es.example.com");
        assert_eq!(
            host("https://bob:pw@es.example.com:9243/"),
            "es.example.com:9243"
        );
        assert_eq!(host("{{es}}"), "{{es}}");
        assert_eq!(host(""), "");
    }

    /// One reading of a query line for the Logs source and the Search
    /// tab: Lucene, nothing, a clause, or a pasted body's query.
    #[test]
    fn a_query_line_is_lucene_a_clause_or_a_pasted_body() {
        assert_eq!(user_query("  "), Ok(json!({ "match_all": {} })));
        assert_eq!(
            user_query("status:paid AND total:>50"),
            Ok(json!({ "query_string": { "query": "status:paid AND total:>50" } }))
        );
        assert_eq!(
            user_query(r#" {"term": {"status": "paid"}} "#),
            Ok(json!({ "term": { "status": "paid" } }))
        );
        assert_eq!(
            user_query(r#"{"size": 5, "query": {"match": {"name": "lamp"}}, "aggs": {}}"#),
            Ok(json!({ "match": { "name": "lamp" } }))
        );
        // A clause that happens to be called `query` beside a key no body
        // has is left as it is.
        let odd = json!({ "query": { "match_all": {} }, "bool": {} });
        assert_eq!(user_query(&odd.to_string()), Ok(odd));
        assert!(user_query(r#"{"term": "#).is_err());
    }

    #[test]
    fn data_streams_are_read_by_name_with_their_backing_indices() {
        let streams = parse_data_streams(&json!({ "data_streams": [
            { "name": "logs-web", "status": "YELLOW",
              "indices": [{ "index_name": ".ds-logs-web-000001" },
                          { "index_name": ".ds-logs-web-000002" }] },
            { "name": "logs-app", "status": "GREEN", "indices": [] },
            { "status": "GREEN" }
        ] }));
        assert_eq!(
            streams,
            vec![
                DataStream {
                    name: "logs-app".into(),
                    health: "green".into(),
                    backing: 0
                },
                DataStream {
                    name: "logs-web".into(),
                    health: "yellow".into(),
                    backing: 2
                },
            ]
        );
        // The bench's answer, which has none, and an answer that is not one.
        assert!(parse_data_streams(&json!({ "data_streams": [] })).is_empty());
        assert!(parse_data_streams(&json!(null)).is_empty());
    }
}
