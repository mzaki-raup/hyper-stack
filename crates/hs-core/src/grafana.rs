//! Grafana through its HTTP API (docs/tools/analytics.md §4.12, §5.6),
//! shared by the Analytics activity's Grafana provider and the Logs
//! Grafana source: folders, dashboards, data sources, the one query API
//! and a panel's picture. One client, because tools never depend on each
//! other (ADR-034).
//!
//! A service-account token rides Authorization: Bearer; a username and
//! password use HTTP Basic. An organisation id, where the profile gives
//! one, is sent as X-Grafana-Org-Id on every request.

use std::collections::BTreeMap;
use std::time::Duration;

use reqwest::Method;
use reqwest::RequestBuilder;
use serde_json::{Value, json};

use crate::secrets::SecretStore;
use crate::service_auth::{Auth, AuthError, Credential, TokenAs};
use crate::service_http::{Http, Result, Tls, s, seg};

/// A saved Grafana server, resolved from its connection profile.
#[derive(Debug, Clone)]
pub struct GrafanaConfig {
    /// The site root, without a trailing slash.
    pub url: String,
    /// Auth::Token (a service-account token) or Auth::Password.
    pub auth: Auth,
    /// X-Grafana-Org-Id; empty for the account's own organisation.
    pub org_id: String,
    pub tls: Tls,
    pub timeout: Duration,
}

/// The credential kinds Grafana takes: a service-account token (the way
/// a server is meant to be read), or a username and password.
pub const AUTH_KINDS: &[&str] = &["token", "password"];

/// The request timeout when Settings gives none.
pub const TIMEOUT: Duration = Duration::from_secs(60);

/// The oldest Grafana the query API this tab uses is on (9.0).
pub const OLDEST_MAJOR: u32 = 9;

impl GrafanaConfig {
    /// Resolve a profile's fields, variables and vault secret into the
    /// client's config. Shared by the Analytics activity and the Logs
    /// Grafana source, so both read a profile the same way.
    pub fn resolve(
        url: &str,
        org: &str,
        credential: &Credential,
        tls_verify: bool,
        ca_file: &str,
        secrets: &dyn SecretStore,
        lookup: &dyn Fn(&str) -> std::result::Result<String, Vec<String>>,
    ) -> std::result::Result<GrafanaConfig, AuthError> {
        let url = lookup(url)
            .map_err(AuthError::MissingVariables)?
            .trim()
            .trim_end_matches('/')
            .to_string();
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return Err(AuthError::Secret(
                "The server's address must start with http:// or https://.".into(),
            ));
        }
        let org_id = lookup(org)
            .map_err(AuthError::MissingVariables)?
            .trim()
            .to_string();
        let auth = credential
            .clone()
            .allowed(AUTH_KINDS)
            .resolve(secrets, lookup)?;
        match &auth {
            Auth::Token { .. } => {}
            Auth::Password { user, .. } if user.trim().is_empty() => {
                return Err(AuthError::Secret(
                    "Enter the username, or use a service-account token.".into(),
                ));
            }
            Auth::Password { .. } => {}
            _ => {
                return Err(AuthError::Secret(
                    "Choose how to sign in: a service-account token, or a username and password."
                        .into(),
                ));
            }
        }
        Ok(GrafanaConfig {
            url,
            auth,
            org_id,
            tls: Tls {
                verify: tls_verify,
                ca_file: Some(ca_file.trim())
                    .filter(|p| !p.is_empty())
                    .map(std::path::PathBuf::from),
            },
            timeout: TIMEOUT,
        })
    }
}

/// What /api/health says.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Health {
    /// 11.3.0, or empty when the server did not say.
    pub version: String,
    /// ok, or the database's state.
    pub database: String,
}

/// One folder.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Folder {
    pub uid: String,
    pub title: String,
    /// The folder it sits in; empty at the root (Grafana 11).
    pub parent_uid: String,
}

/// The folders directly inside `parent` ("" for the root), by title.
pub fn folders_under<'a>(folders: &'a [Folder], parent: &str) -> Vec<&'a Folder> {
    let mut out: Vec<&Folder> = folders.iter().filter(|f| f.parent_uid == parent).collect();
    out.sort_by_key(|f| f.title.to_lowercase());
    out
}

/// One hit of /api/search: a dashboard, a folder or another kind.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Hit {
    pub uid: String,
    pub title: String,
    /// dash-db, dash-folder, alert-rule, ...
    pub kind: String,
    pub folder_uid: String,
    pub folder_title: String,
    pub tags: Vec<String>,
    /// The server's own path (/d/<uid>/<slug>).
    pub url: String,
}

/// One data source.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DataSource {
    pub uid: String,
    pub name: String,
    /// loki, elasticsearch, prometheus, ...
    pub ty: String,
    pub is_default: bool,
}

/// What a data frame's field holds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FieldKind {
    Time,
    Number,
    Text,
    Bool,
    #[default]
    Other,
}

impl FieldKind {
    pub fn is_number(self) -> bool {
        self == FieldKind::Number
    }
}

/// One field of a frame, with the labels Grafana put on it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Field {
    pub name: String,
    pub kind: FieldKind,
    /// A frame's labels, where they are on the field rather than a value.
    pub labels: BTreeMap<String, String>,
}

/// One data frame: its fields and their values, field by field.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Frame {
    pub fields: Vec<Field>,
    /// values[field][row], as Grafana sends them.
    pub values: Vec<Vec<Value>>,
}

impl Frame {
    /// The number of rows (the shortest field decides).
    pub fn rows(&self) -> usize {
        self.values.iter().map(Vec::len).min().unwrap_or(0)
    }

    /// One cell, where the frame has it.
    pub fn cell(&self, field: usize, row: usize) -> Option<&Value> {
        self.values.get(field).and_then(|v| v.get(row))
    }

    /// One row as the fields name it, labels included.
    pub fn row(&self, row: usize) -> Vec<(&Field, &Value)> {
        self.fields
            .iter()
            .enumerate()
            .filter_map(|(i, f)| self.cell(i, row).map(|v| (f, v)))
            .collect()
    }

    /// The first field of a kind.
    pub fn field(&self, kind: FieldKind) -> Option<usize> {
        self.fields.iter().position(|f| f.kind == kind)
    }
}

/// The time window one query covers, and the resolution wanted: what the
/// query API takes beside the queries themselves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window {
    /// Epoch milliseconds.
    pub from: i64,
    pub to: i64,
    /// The most points Grafana should return.
    pub max_points: u32,
    /// The step the caller expects, in milliseconds.
    pub interval_ms: u64,
}

/// One dashboard as the server keeps it: the model and its meta.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DashboardDoc {
    /// The dashboard model: panels, templating, time.
    pub dashboard: Value,
    /// folderUid, folderTitle, url, ...
    pub meta: Value,
}

pub struct Grafana {
    cfg: GrafanaConfig,
    http: Http,
}

impl Grafana {
    pub fn new(cfg: GrafanaConfig) -> Result<Grafana> {
        let http = Http::with_tls(
            &cfg.url,
            match &cfg.auth {
                Auth::Token { token, .. } => Auth::Token {
                    user: String::new(),
                    token: token.clone(),
                },
                password => password.clone(),
            },
            TokenAs::Bearer,
            cfg.timeout,
            &cfg.tls,
        )?
        .with_header("Accept", "application/json");
        Ok(Grafana { cfg, http })
    }

    /// The site root, without a trailing slash.
    pub fn base(&self) -> &str {
        self.cfg.url.trim_end_matches('/')
    }

    /// Every request carries the organisation, where the profile names one.
    fn org(&self, rb: RequestBuilder) -> RequestBuilder {
        if self.cfg.org_id.trim().is_empty() {
            rb
        } else {
            rb.header("X-Grafana-Org-Id", self.cfg.org_id.trim())
        }
    }

    /// GET /api/health: public, and it names the version.
    pub async fn health(&self) -> Result<Health> {
        let v = self
            .http
            .json(self.org(self.http.request(Method::GET, "/api/health")))
            .await?;
        Ok(Health {
            version: s(&v, "version"),
            database: s(&v, "database"),
        })
    }

    /// Who the token names; empty on a server that refuses /api/user.
    pub async fn user(&self) -> Result<String> {
        let v = self
            .http
            .json(self.org(self.http.request(Method::GET, "/api/user")))
            .await?;
        Ok(s(&v, "login"))
    }

    /// Every folder, by title, with its parent.
    ///
    /// `/api/folders` lists only the folders at the root; the search API
    /// returns every folder and names the one it sits in (`folderUid`), so
    /// a nested folder is found here (FEAT-0145, seen on the bench).
    pub async fn folders(&self) -> Result<Vec<Folder>> {
        let mut out: Vec<Folder> = self
            .search("", Some("dash-folder"), 1000)
            .await?
            .into_iter()
            .map(|h| Folder {
                uid: h.uid,
                title: h.title,
                parent_uid: h.folder_uid,
            })
            .collect();
        out.sort_by_key(|f| f.title.to_lowercase());
        Ok(out)
    }

    /// Search dashboards, or everything, optionally narrowed to one kind
    /// (dash-db, dash-folder).
    pub async fn search(&self, query: &str, kind: Option<&str>, limit: usize) -> Result<Vec<Hit>> {
        let mut path = format!("/api/search?query={}&limit={limit}", seg(query));
        if let Some(k) = kind {
            path.push_str(&format!("&type={}", seg(k)));
        }
        let v = self
            .http
            .json(self.org(self.http.request(Method::GET, &path)))
            .await?;
        Ok(v.as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .map(|h| Hit {
                uid: s(h, "uid"),
                title: s(h, "title"),
                kind: s(h, "type"),
                folder_uid: s(h, "folderUid"),
                folder_title: s(h, "folderTitle"),
                tags: h
                    .get("tags")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(Value::as_str)
                            .map(String::from)
                            .collect()
                    })
                    .unwrap_or_default(),
                url: s(h, "url"),
            })
            .filter(|h| !h.uid.is_empty())
            .collect())
    }

    /// GET /api/dashboards/uid/{uid}: the model and its meta.
    pub async fn dashboard(&self, uid: &str) -> Result<DashboardDoc> {
        let v = self
            .http
            .json(
                self.org(
                    self.http
                        .request(Method::GET, &format!("/api/dashboards/uid/{}", seg(uid))),
                ),
            )
            .await?;
        let dashboard = v.get("dashboard").cloned().unwrap_or(Value::Null);
        if dashboard.is_null() {
            return Err("Grafana answered without the dashboard.".into());
        }
        Ok(DashboardDoc {
            dashboard,
            meta: v.get("meta").cloned().unwrap_or(Value::Null),
        })
    }

    /// Every data source.
    pub async fn datasources(&self) -> Result<Vec<DataSource>> {
        let v = self
            .http
            .json(self.org(self.http.request(Method::GET, "/api/datasources")))
            .await?;
        let mut out: Vec<DataSource> = v
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .map(|d| DataSource {
                uid: s(d, "uid"),
                name: s(d, "name"),
                ty: s(d, "type"),
                is_default: d.get("isDefault").and_then(Value::as_bool).unwrap_or(false),
            })
            .filter(|d| !d.uid.is_empty())
            .collect();
        out.sort_by_key(|d| d.name.to_lowercase());
        Ok(out)
    }

    /// POST /api/ds/query against one data source. Each query is a data
    /// source query object; its datasource is filled in when the caller
    /// left it out.
    pub async fn query(
        &self,
        datasource: &str,
        ds_type: &str,
        mut queries: Vec<Value>,
        window: Window,
    ) -> Result<Vec<Frame>> {
        for q in &mut queries {
            let Some(obj) = q.as_object_mut() else {
                continue;
            };
            if !obj.contains_key("refId") {
                obj.insert("refId".into(), json!(format!("Q{}", obj.len())));
            }
            if !obj.contains_key("datasource") && !datasource.is_empty() {
                obj.insert(
                    "datasource".into(),
                    json!({ "uid": datasource, "type": ds_type }),
                );
            }
            obj.entry("maxDataPoints")
                .or_insert_with(|| json!(window.max_points));
            obj.entry("intervalMs")
                .or_insert_with(|| json!(window.interval_ms));
        }
        let body = json!({
            "queries": queries,
            "from": window.from.to_string(),
            "to": window.to.to_string(),
        });
        // Sent raw: `Http::send` replaces a refusal with the generic
        // status sentence, which would hide Grafana's own query error.
        let rb = self
            .org(self.http.request(Method::POST, "/api/ds/query"))
            .json(&body);
        let resp = rb
            .send()
            .await
            .map_err(|e| crate::service_http::transport_error(&e))?;
        let status = resp.status();
        let text = resp.text().await.map_err(|e| e.to_string())?;
        if !status.is_success() {
            // A rejected LogQL is a 400 whose body carries the sentence
            // under results.<refId>.error: say that, not the raw JSON.
            if let Ok(v) = serde_json::from_str::<Value>(&text)
                && let Some(e) = first_query_error(&v)
            {
                return Err(format!("Grafana's query failed: {e}"));
            }
            return Err(crate::service_http::status_error(status, &text));
        }
        let v: Value = serde_json::from_str(&text)
            .map_err(|e| format!("Grafana's answer was not JSON: {e}"))?;
        frames(&v)
    }

    /// A panel's PNG from the Image Renderer, at width pixels, with the
    /// dashboard's variables. A server without the renderer answers 404,
    /// and the caller offers no picture.
    pub async fn render_png(
        &self,
        uid: &str,
        panel: i64,
        from: i64,
        to: i64,
        width: u32,
        vars: &[(String, String)],
    ) -> Result<Vec<u8>> {
        let path = render_path(uid, panel, from, to, width, vars);
        let resp = self
            .http
            .send(self.org(self.http.request(Method::GET, &path)))
            .await?;
        let bytes = resp.bytes().await.map_err(|e| e.to_string())?;
        if !bytes.starts_with(b"\x89PNG") {
            return Err("Grafana's renderer did not answer with a picture.".into());
        }
        Ok(bytes.to_vec())
    }
}

/// The path a panel's picture is rendered from: the panel, the window and
/// the dashboard's variables (the time ones are already in from and to).
pub fn render_path(
    uid: &str,
    panel: i64,
    from: i64,
    to: i64,
    width: u32,
    vars: &[(String, String)],
) -> String {
    let mut path = format!(
        "/render/d-solo/{}/panel?panelId={panel}&from={from}&to={to}&width={width}&height=600",
        seg(uid)
    );
    for (name, value) in vars {
        if name.starts_with("time") || value.is_empty() {
            continue;
        }
        path.push_str(&format!("&var-{}={}", seg(name), seg(value)));
    }
    path
}

/// The first failed query's own sentence in a response body: Grafana puts
/// a rejected query under results.<refId>.error, with the HTTP status 400.
pub fn first_query_error(v: &Value) -> Option<String> {
    let results = v.get("results")?.as_object()?;
    results.values().find_map(|r| {
        let error = s(r, "error");
        (!error.is_empty()).then_some(error)
    })
}

/// The frames of a /api/ds/query answer. A query's own error is the
/// sentence the caller shows: Grafana puts a bad LogQL there, with the
/// status still 200.
pub fn frames(reply: &Value) -> Result<Vec<Frame>> {
    let Some(results) = reply.get("results").and_then(Value::as_object) else {
        return Err("Grafana answered without results.".into());
    };
    let mut keys: Vec<&String> = results.keys().collect();
    keys.sort();
    let mut out = Vec::new();
    for key in keys {
        let r = &results[key];
        let error = s(r, "error");
        if !error.is_empty() {
            return Err(format!("Grafana's query failed: {error}"));
        }
        if let Some(frames) = r.get("frames").and_then(Value::as_array) {
            for f in frames {
                out.push(parse_frame(f)?);
            }
        }
    }
    Ok(out)
}

/// One frame out of Grafana's {schema: {fields}, data: {values}} shape.
pub fn parse_frame(v: &Value) -> Result<Frame> {
    let schema = v.get("schema").cloned().unwrap_or(Value::Null);
    let fields: Vec<Field> = schema
        .get("fields")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .map(|f| Field {
            name: s(f, "name"),
            kind: match s(f, "type").as_str() {
                "time" => FieldKind::Time,
                "number" => FieldKind::Number,
                "string" => FieldKind::Text,
                "boolean" => FieldKind::Bool,
                _ => FieldKind::Other,
            },
            labels: labels(f.get("labels")),
        })
        .collect();
    let values: Vec<Vec<Value>> = v
        .pointer("/data/values")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .map(|col| col.as_array().cloned().unwrap_or_default())
        .collect();
    if fields.is_empty() {
        return Err("Grafana sent a data frame without fields.".into());
    }
    Ok(Frame { fields, values })
}

/// A labels object as a map; the labels of a Loki stream are on a frame's
/// labels field's values, one object per row.
pub fn labels(v: Option<&Value>) -> BTreeMap<String, String> {
    v.and_then(Value::as_object)
        .map(|o| {
            o.iter()
                .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                .collect()
        })
        .unwrap_or_default()
}

/// A Grafana version (11.3.0, 9.5.21, 11.3) as its three numbers.
pub fn parse_version(text: &str) -> Option<[u32; 3]> {
    let mut out = [0u32; 3];
    let mut parts = text.trim().trim_start_matches('v').split('.');
    for slot in &mut out {
        let Some(p) = parts.next() else { break };
        *slot = p
            .trim()
            .chars()
            .take_while(char::is_ascii_digit)
            .collect::<String>()
            .parse()
            .ok()?;
    }
    (out[0] > 0).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> GrafanaConfig {
        GrafanaConfig {
            url: "http://127.0.0.1:3130".into(),
            auth: Auth::Token {
                user: String::new(),
                token: "glsa_x".into(),
            },
            org_id: String::new(),
            tls: Tls::default(),
            timeout: Duration::from_secs(5),
        }
    }

    /// The shape Grafana 11.3 sends for a Loki range query.
    #[test]
    fn a_loki_frame_is_its_fields_and_their_columns() {
        let reply = json!({ "results": { "A": { "status": 200, "frames": [{
            "schema": { "refId": "A", "fields": [
                { "name": "labels", "type": "other" },
                { "name": "Time", "type": "time" },
                { "name": "Line", "type": "string" },
                { "name": "tsNs", "type": "string" }
            ]},
            "data": { "values": [
                [{"app": "orders", "level": "error", "env": "bench"}],
                ["2026-11-28T10:00:00Z"],
                ["ERROR order 12 failed"],
                ["1764324000000000000"]
            ]}
        }]}}});
        let frames = frames(&reply).expect("frames");
        assert_eq!(frames.len(), 1);
        let f = &frames[0];
        assert_eq!(f.rows(), 1);
        assert_eq!(
            f.fields.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(),
            ["labels", "Time", "Line", "tsNs"]
        );
        assert_eq!(f.fields[1].kind, FieldKind::Time);
        assert_eq!(
            f.cell(2, 0).and_then(Value::as_str),
            Some("ERROR order 12 failed")
        );
        assert_eq!(
            labels(f.cell(0, 0)).get("level").map(String::as_str),
            Some("error")
        );
    }

    /// A query that failed is a sentence, not an empty result.
    #[test]
    fn a_queries_own_error_is_the_sentence() {
        let reply =
            json!({ "results": { "A": { "status": 400, "error": "parse error at line 1" } } });
        let e = frames(&reply).unwrap_err();
        assert!(e.contains("parse error at line 1"), "{e}");
        assert!(frames(&json!({})).is_err());
    }

    #[test]
    fn a_frame_without_fields_is_an_error_not_a_blank_table() {
        assert!(parse_frame(&json!({ "schema": {}, "data": { "values": [] } })).is_err());
    }

    #[test]
    fn a_version_is_read_from_what_the_server_says() {
        assert_eq!(parse_version("11.3.0"), Some([11, 3, 0]));
        assert_eq!(parse_version("v9.5.21"), Some([9, 5, 21]));
        assert_eq!(parse_version("11.3"), Some([11, 3, 0]));
        assert_eq!(parse_version("11.3.0-pre"), Some([11, 3, 0]));
        assert_eq!(parse_version(""), None);
        assert_eq!(parse_version("unknown"), None);
    }

    /// The organisation and the token ride the headers.
    #[tokio::test]
    async fn the_organisation_and_the_token_ride_the_headers() {
        let mut c = cfg();
        c.org_id = " 3 ".into();
        let g = Grafana::new(c).expect("client");
        let rb = g
            .org(g.http.request(Method::GET, "/api/health"))
            .build()
            .expect("request");
        assert_eq!(
            rb.headers()
                .get("X-Grafana-Org-Id")
                .and_then(|v| v.to_str().ok()),
            Some("3")
        );
        assert_eq!(
            rb.headers()
                .get("authorization")
                .and_then(|v| v.to_str().ok()),
            Some("Bearer glsa_x")
        );
        assert_eq!(rb.url().as_str(), "http://127.0.0.1:3130/api/health");
    }

    #[test]
    fn folders_are_nested_by_their_parent() {
        let folders = vec![
            Folder {
                uid: "a".into(),
                title: "Zeta".into(),
                parent_uid: String::new(),
            },
            Folder {
                uid: "b".into(),
                title: "Alpha".into(),
                parent_uid: String::new(),
            },
            Folder {
                uid: "c".into(),
                title: "Inside".into(),
                parent_uid: "a".into(),
            },
        ];
        let root = folders_under(&folders, "");
        assert_eq!(
            root.iter().map(|f| f.uid.as_str()).collect::<Vec<_>>(),
            ["b", "a"],
            "by title"
        );
        let inside = folders_under(&folders, "a");
        assert_eq!(inside.len(), 1);
        assert_eq!(inside[0].uid, "c");
        assert!(folders_under(&folders, "c").is_empty());
    }

    #[test]
    fn a_rejected_query_says_its_own_sentence_not_the_json() {
        let body = json!({ "results": { "Q4": {
            "error": "parse error at line 1, col 1: syntax error: unexpected IDENTIFIER",
            "errorSource": "downstream", "status": 500
        }}});
        assert_eq!(
            first_query_error(&body).as_deref(),
            Some("parse error at line 1, col 1: syntax error: unexpected IDENTIFIER")
        );
        assert_eq!(first_query_error(&json!({ "results": {} })), None);
        assert_eq!(first_query_error(&json!({})), None);
    }

    #[test]
    fn a_panels_picture_carries_its_variables_but_not_the_time() {
        let vars = vec![
            ("series".to_string(), "orders".to_string()),
            ("time".to_string(), "Last 6 hours".to_string()),
            ("time.from".to_string(), "2026-11-01T00:00:00Z".to_string()),
            ("empty".to_string(), String::new()),
        ];
        let path = render_path("hs overview", 5, 1000, 2000, 800, &vars);
        assert!(path.starts_with("/render/d-solo/hs%20overview/panel?panelId=5"));
        assert!(path.contains("&var-series=orders"));
        assert!(!path.contains("var-time"), "{path}");
        assert!(!path.contains("var-empty"), "{path}");
    }

    #[test]
    fn a_password_is_basic_auth() {
        let mut c = cfg();
        c.auth = Auth::Password {
            user: "admin".into(),
            password: "pw".into(),
        };
        let g = Grafana::new(c).expect("client");
        let rb = g
            .http
            .request(Method::GET, "/api/folders")
            .build()
            .expect("request");
        let auth = rb
            .headers()
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_string();
        assert!(auth.starts_with("Basic "), "{auth}");
    }
}
