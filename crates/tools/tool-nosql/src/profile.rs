//! The `[mongodb]` and `[couchdb]` tables of a connection profile
//! (docs/05-data-model-and-storage.md §2.2), their URL import, and the
//! resolution into a driver config: `{{variables}}` from the profile's
//! environment, the password from the vault.

use std::time::Duration;

use hs_core::secrets::{SecretRef, SecretStore};
use secrecy::ExposeSecret;

use crate::store::StoreKind;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProfileError {
    VaultLocked,
    /// `{{names}}` the environment does not define.
    MissingVariables(Vec<String>),
    Secret(String),
    UnknownKind(String),
    /// A field that cannot be used as written (a contact point with a
    /// port that is not a number), said in words.
    Invalid(String),
}

impl std::fmt::Display for ProfileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProfileError::VaultLocked => f.write_str("the vault is locked"),
            ProfileError::MissingVariables(v) => write!(f, "undefined variables: {}", v.join(", ")),
            ProfileError::Secret(e) | ProfileError::Invalid(e) => f.write_str(e),
            ProfileError::UnknownKind(k) => write!(f, "{k} is not a document store"),
        }
    }
}

/// The fields both stores share, plus the ones only one of them uses. One
/// struct keeps the connection form and the resolution in one place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoSqlFields {
    /// mongodb | couchdb | qdrant | cassandra | dynamodb
    pub kind: String,
    /// A full connection URI; when set it wins over host and port. DynamoDB:
    /// the endpoint, empty for AWS.
    pub uri: String,
    /// The server. For Cassandra, the **contact points**: one or several
    /// `host` or `host:port`, separated by commas (`port` is for the
    /// ones that name none).
    pub host: String,
    pub port: u16,
    /// DynamoDB: the access key, and `password` its secret key.
    pub user: String,
    /// `secret:<id>`, `{{var}}`, or typed text until the form saves it.
    pub password: String,
    /// An API key (Qdrant), the same way; stored in the vault on save.
    pub api_key: String,
    /// MongoDB: the database that holds the user. CouchDB ignores it.
    pub auth_source: String,
    /// The database the tree opens on; empty shows them all.
    pub database: String,
    pub tls: bool,
    /// MongoDB: talk to this server rather than discovering a replica set.
    pub direct: bool,
    /// Id of an SSH connection to tunnel through (`[tunnel] ssh`).
    pub tunnel_ssh: String,
    /// Cassandra: the datacenter the driver prefers, as the server names
    /// it (`dc1`); empty takes the first contact point's.
    pub datacenter: String,
    /// Cassandra with TLS: check the server's certificate.
    pub tls_verify: bool,
    /// Cassandra with TLS: a PEM file of extra roots; empty for none.
    pub ca_file: String,
    /// Cassandra: Address Translation (FEAT-0175), rows of the address a
    /// node advertises (an IP, `[:port]`) and the one this machine
    /// reaches it at (a host or IP, `[:port]`), as typed; `{{variables}}`
    /// allowed. Empty changes nothing.
    pub translations: Vec<Translation>,
    /// DynamoDB.
    pub region: String,
    /// DynamoDB, for keys that expire; stored as `password` is.
    pub session_token: String,
}

/// One row of Address Translation, as typed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Translation {
    pub advertised: String,
    pub reachable: String,
}

/// Why a row of Address Translation cannot be used; the form words it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TranslationProblem {
    /// One side is empty.
    Empty,
    /// The advertised side is not an IP address (with an optional port).
    AdvertisedNotIp,
    /// The reachable side is not one `host[:port]`.
    BadReachable,
}

impl Default for NoSqlFields {
    fn default() -> Self {
        Self {
            kind: "mongodb".into(),
            uri: String::new(),
            host: "127.0.0.1".into(),
            port: 27017,
            user: String::new(),
            password: String::new(),
            api_key: String::new(),
            auth_source: "admin".into(),
            database: String::new(),
            tls: false,
            direct: false,
            tunnel_ssh: String::new(),
            datacenter: String::new(),
            tls_verify: true,
            ca_file: String::new(),
            translations: Vec::new(),
            region: "us-east-1".into(),
            session_token: String::new(),
        }
    }
}

impl NoSqlFields {
    pub fn store_kind(&self) -> Option<StoreKind> {
        match self.kind.as_str() {
            "mongodb" => Some(StoreKind::Mongo),
            "couchdb" => Some(StoreKind::Couch),
            "qdrant" => Some(StoreKind::Qdrant),
            "cassandra" => Some(StoreKind::Cassandra),
            "dynamodb" => Some(StoreKind::Dynamo),
            _ => None,
        }
    }

    /// The default port for a kind, so switching kind in the form moves it.
    pub fn default_port(kind: &str) -> u16 {
        match kind {
            "couchdb" => 5984,
            "qdrant" => 6333,
            "cassandra" => 9042,
            _ => 27017,
        }
    }

    /// Where the server is, for a sidebar row or a session label:
    /// `host:port`, or for Cassandra each contact point with its port
    /// (`10.0.0.1:9042, 10.0.0.2:9043`). A list that does not parse is
    /// shown as it was typed.
    pub fn place(&self) -> String {
        if self.kind == "cassandra" {
            return contact_points(&self.host, self.port)
                .map(|p| p.join(", "))
                .unwrap_or_else(|_| self.host.clone());
        }
        if self.kind == "dynamodb" {
            // The host alone: a typed address may hold a sign-in.
            return match reqwest::Url::parse(&self.uri) {
                Ok(u) => match (u.host_str(), u.port()) {
                    (Some(h), Some(p)) => format!("{h}:{p}"),
                    (h, _) => h.unwrap_or(&self.region).to_string(),
                },
                Err(_) => self.region.clone(),
            };
        }
        format!("{}:{}", self.host, self.port)
    }

    pub fn from_table(kind: &str, fields: &toml::Table) -> Self {
        let t = fields
            .get(kind)
            .and_then(|v| v.as_table())
            .cloned()
            .unwrap_or_default();
        let s = |k: &str| t.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
        let d = Self::default();
        if kind == "dynamodb" {
            return Self {
                kind: kind.to_string(),
                region: Some(s("region"))
                    .filter(|x| !x.is_empty())
                    .unwrap_or(d.region),
                uri: s("endpoint"),
                user: s("access_key"),
                password: s("secret_key"),
                session_token: s("session_token"),
                ..Self::default()
            };
        }
        Self {
            kind: kind.to_string(),
            uri: s("uri"),
            host: Some(s("host")).filter(|x| !x.is_empty()).unwrap_or(d.host),
            port: t
                .get("port")
                .and_then(|v| v.as_integer())
                .and_then(|p| u16::try_from(p).ok())
                .unwrap_or_else(|| Self::default_port(kind)),
            user: s("user"),
            password: s("password"),
            api_key: s("api_key"),
            auth_source: Some(s("auth_source"))
                .filter(|x| !x.is_empty())
                .unwrap_or(d.auth_source),
            database: s("database"),
            tls: t.get("tls").and_then(|v| v.as_bool()).unwrap_or(false),
            direct: t.get("direct").and_then(|v| v.as_bool()).unwrap_or(false),
            tunnel_ssh: fields
                .get("tunnel")
                .and_then(|v| v.as_table())
                .and_then(|t| t.get("ssh"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            datacenter: s("datacenter"),
            tls_verify: t
                .get("tls_verify")
                .and_then(|v| v.as_bool())
                .unwrap_or(true),
            ca_file: s("ca_file"),
            translations: t
                .get("translations")
                .and_then(|v| v.as_array())
                .map(|rows| {
                    rows.iter()
                        .filter_map(|r| r.as_table())
                        .map(|r| {
                            let side = |k: &str| {
                                r.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string()
                            };
                            Translation {
                                advertised: side("advertised"),
                                reachable: side("reachable"),
                            }
                        })
                        .collect()
                })
                .unwrap_or_default(),
            region: d.region,
            session_token: d.session_token,
        }
    }

    pub fn write_into(&self, fields: &mut toml::Table) {
        let mut t = toml::Table::new();
        if self.kind == "dynamodb" {
            for (k, v) in [
                ("region", &self.region),
                ("endpoint", &self.uri),
                ("access_key", &self.user),
                ("secret_key", &self.password),
                ("session_token", &self.session_token),
            ] {
                t.insert(k.into(), toml::Value::String(v.clone()));
            }
            fields.insert(self.kind.clone(), toml::Value::Table(t));
            return;
        }
        for (k, v) in [
            ("uri", &self.uri),
            ("host", &self.host),
            ("user", &self.user),
            ("password", &self.password),
            ("api_key", &self.api_key),
            ("database", &self.database),
        ] {
            t.insert(k.into(), toml::Value::String(v.clone()));
        }
        t.insert("port".into(), toml::Value::Integer(self.port as i64));
        t.insert("tls".into(), toml::Value::Boolean(self.tls));
        if self.kind == "mongodb" {
            t.insert(
                "auth_source".into(),
                toml::Value::String(self.auth_source.clone()),
            );
            t.insert("direct".into(), toml::Value::Boolean(self.direct));
        }
        if self.kind == "cassandra" {
            t.insert(
                "datacenter".into(),
                toml::Value::String(self.datacenter.clone()),
            );
            t.insert("tls_verify".into(), toml::Value::Boolean(self.tls_verify));
            t.insert("ca_file".into(), toml::Value::String(self.ca_file.clone()));
            let rows: Vec<toml::Value> = self
                .translations
                .iter()
                .map(|r| {
                    let mut row = toml::Table::new();
                    row.insert(
                        "advertised".into(),
                        toml::Value::String(r.advertised.clone()),
                    );
                    row.insert("reachable".into(), toml::Value::String(r.reachable.clone()));
                    toml::Value::Table(row)
                })
                .collect();
            t.insert("translations".into(), toml::Value::Array(rows));
        }
        // Only this kind's table: a profile is one kind.
        fields.remove("mongodb");
        fields.remove("couchdb");
        fields.remove("cassandra");
        fields.insert(self.kind.clone(), toml::Value::Table(t));
        if self.tunnel_ssh.is_empty() {
            fields.remove("tunnel");
        } else {
            let mut tun = toml::Table::new();
            tun.insert("ssh".into(), toml::Value::String(self.tunnel_ssh.clone()));
            fields.insert("tunnel".into(), toml::Value::Table(tun));
        }
    }

    /// Sidebar subtitle: "MongoDB · 127.0.0.1:27017/shop".
    pub fn label(&self) -> String {
        let name = self
            .store_kind()
            .map(|k| k.label())
            .unwrap_or(self.kind.as_str());
        if !self.uri.is_empty() && self.kind != "dynamodb" {
            // Never show a URI: it may carry a password.
            return format!("{name} · {}", self.database);
        }
        if self.database.is_empty() {
            format!("{name} · {}", self.place())
        } else {
            format!("{name} · {}/{}", self.place(), self.database)
        }
    }

    fn resolve_common(
        &self,
        secrets: &dyn SecretStore,
        lookup: &dyn Fn(&str) -> Result<String, Vec<String>>,
    ) -> Result<Resolved, ProfileError> {
        let mut missing = Vec::new();
        let mut sub = |v: &str| match lookup(v) {
            Ok(s) => s,
            Err(m) => {
                missing.extend(m);
                v.to_string()
            }
        };
        let uri = sub(&self.uri);
        let host = sub(&self.host);
        let user = sub(&self.user);
        let database = sub(&self.database);
        let auth_source = sub(&self.auth_source);
        let password_raw = sub(&self.password);
        let api_key_raw = sub(&self.api_key);
        let session_token_raw = sub(&self.session_token);
        let region = sub(&self.region);
        if !missing.is_empty() {
            missing.sort();
            missing.dedup();
            return Err(ProfileError::MissingVariables(missing));
        }
        let reveal = |raw: String| -> Result<Option<String>, ProfileError> {
            if raw.is_empty() {
                return Ok(None);
            }
            match SecretRef::parse(&raw) {
                Some(r) => {
                    if secrets.is_locked() {
                        return Err(ProfileError::VaultLocked);
                    }
                    Ok(Some(
                        secrets
                            .get(&r)
                            .map_err(|e| ProfileError::Secret(e.to_string()))?
                            .expose_secret()
                            .to_string(),
                    ))
                }
                None => Ok(Some(raw)),
            }
        };
        let password = reveal(password_raw)?;
        let api_key = reveal(api_key_raw)?;
        let session_token = reveal(session_token_raw)?;
        Ok(Resolved {
            uri,
            host,
            user,
            database,
            auth_source,
            password,
            api_key,
            region,
            session_token,
        })
    }

    /// Resolve into the MongoDB driver's config.
    pub fn resolve_mongo(
        &self,
        read_only: bool,
        secrets: &dyn SecretStore,
        lookup: &dyn Fn(&str) -> Result<String, Vec<String>>,
    ) -> Result<crate::mongo::ConnectConfig, ProfileError> {
        let r = self.resolve_common(secrets, lookup)?;
        Ok(crate::mongo::ConnectConfig {
            uri: r.uri,
            host: r.host,
            port: self.port,
            user: r.user,
            password: r.password,
            auth_source: r.auth_source,
            database: r.database,
            tls: self.tls,
            direct: self.direct,
            read_only,
            connect_timeout: Duration::from_secs(10),
        })
    }

    /// Resolve into the CouchDB driver's config.
    pub fn resolve_couch(
        &self,
        read_only: bool,
        secrets: &dyn SecretStore,
        lookup: &dyn Fn(&str) -> Result<String, Vec<String>>,
    ) -> Result<crate::couch::ConnectConfig, ProfileError> {
        let r = self.resolve_common(secrets, lookup)?;
        let url = if r.uri.is_empty() {
            let scheme = if self.tls { "https" } else { "http" };
            format!("{scheme}://{}:{}", r.host, self.port)
        } else {
            r.uri
        };
        Ok(crate::couch::ConnectConfig {
            url,
            user: r.user,
            password: r.password,
            database: r.database,
            read_only,
            connect_timeout: Duration::from_secs(10),
        })
    }

    /// Qdrant takes a URL and an **api-key**; it has no user name, so
    /// the password field carries the key and the user is ignored.
    pub fn resolve_qdrant(
        &self,
        read_only: bool,
        secrets: &dyn SecretStore,
        lookup: &dyn Fn(&str) -> Result<String, Vec<String>>,
    ) -> Result<crate::qdrant::ConnectConfig, ProfileError> {
        let r = self.resolve_common(secrets, lookup)?;
        let url = if r.uri.is_empty() {
            let scheme = if self.tls { "https" } else { "http" };
            format!("{scheme}://{}:{}", r.host, self.port)
        } else {
            r.uri
        };
        Ok(crate::qdrant::ConnectConfig {
            url,
            // The API Key field, or the password field for profiles saved
            // before it existed.
            api_key: r.api_key.or(r.password).filter(|k| !k.is_empty()),
            collection: r.database,
            read_only,
            connect_timeout: Duration::from_secs(10),
        })
    }

    /// Resolve into the DynamoDB driver's config.
    pub fn resolve_dynamo(
        &self,
        read_only: bool,
        secrets: &dyn SecretStore,
        lookup: &dyn Fn(&str) -> Result<String, Vec<String>>,
    ) -> Result<crate::dynamo::ConnectConfig, ProfileError> {
        let r = self.resolve_common(secrets, lookup)?;
        let access_key = r.user.trim().to_string();
        let secret_key = r.password.unwrap_or_default();
        if access_key.is_empty() || secret_key.is_empty() {
            return Err(ProfileError::Invalid(
                "the access key and the secret key are both needed".into(),
            ));
        }
        Ok(crate::dynamo::ConnectConfig {
            region: r.region.trim().to_string(),
            endpoint: r.uri.trim().to_string(),
            credentials: hs_core::objstore::sigv4::Credentials {
                access_key,
                secret_key,
                session_token: r.session_token,
            },
            read_only,
            connect_timeout: Duration::from_secs(10),
        })
    }

    /// Resolve into the Cassandra driver's config: the contact points
    /// parsed with the profile's port for the ones that name none. The
    /// CA file is only named here; it is read where the session is
    /// built, on the runtime (GOTCHAS, "Building an HTTP client reads
    /// the CA file").
    pub fn resolve_cassandra(
        &self,
        read_only: bool,
        secrets: &dyn SecretStore,
        lookup: &dyn Fn(&str) -> Result<String, Vec<String>>,
    ) -> Result<crate::cassandra::ConnectConfig, ProfileError> {
        let r = self.resolve_common(secrets, lookup)?;
        let mut missing = Vec::new();
        let mut sub = |v: &str| {
            lookup(v).unwrap_or_else(|m| {
                missing.extend(m);
                v.to_string()
            })
        };
        let datacenter = sub(&self.datacenter);
        let ca_file = sub(&self.ca_file);
        let rows: Vec<(String, String)> = self
            .translations
            .iter()
            .map(|r| (sub(&r.advertised), sub(&r.reachable)))
            .collect();
        if !missing.is_empty() {
            missing.sort();
            missing.dedup();
            return Err(ProfileError::MissingVariables(missing));
        }
        let contact_points = contact_points(&r.host, self.port).map_err(ProfileError::Invalid)?;
        let mut translations = Vec::with_capacity(rows.len());
        for (i, (adv, reach)) in rows.iter().enumerate() {
            let pair = parse_advertised(adv, self.port)
                .and_then(|a| parse_reachable(reach, self.port).map(|r| (a, r)))
                .map_err(|_| {
                    ProfileError::Invalid(format!(
                        "Address Translation row {} ({adv} → {reach}) cannot be used",
                        i + 1
                    ))
                })?;
            translations.push(pair);
        }
        Ok(crate::cassandra::ConnectConfig {
            contact_points,
            user: r.user,
            password: r.password,
            keyspace: r.database.trim().to_string(),
            datacenter: datacenter.trim().to_string(),
            tls: self.tls,
            tls_verify: self.tls_verify,
            ca_file,
            translations,
            read_only,
            connect_timeout: Duration::from_secs(10),
            request_timeout: Duration::from_secs(30),
        })
    }
}

struct Resolved {
    uri: String,
    host: String,
    user: String,
    database: String,
    auth_source: String,
    password: Option<String>,
    api_key: Option<String>,
    region: String,
    session_token: Option<String>,
}

/// Read a `mongodb://`, `mongodb+srv://`, `http://` or `https://` URI into
/// form fields. A Mongo SRV URI keeps its URI form, since the host list comes
/// from DNS.
pub fn parse_url(url: &str) -> Option<NoSqlFields> {
    let url = url.trim();
    let (scheme, rest) = url.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    let mut f = NoSqlFields::default();
    match scheme.as_str() {
        "mongodb" => f.kind = "mongodb".into(),
        "mongodb+srv" => {
            // The driver resolves the seed list itself.
            f.kind = "mongodb".into();
            f.uri = url.to_string();
            return Some(f);
        }
        "http" | "https" => {
            f.kind = "couchdb".into();
            f.tls = scheme == "https";
            f.port = 5984;
        }
        _ => return None,
    }
    if scheme == "mongodb" {
        f.port = 27017;
    }
    let (authority, path) = match rest.split_once('/') {
        Some((a, p)) => (a, p),
        None => (rest, ""),
    };
    let (userinfo, hostport) = match authority.rsplit_once('@') {
        Some((u, h)) => (Some(u), h),
        None => (None, authority),
    };
    if let Some(u) = userinfo {
        match u.split_once(':') {
            Some((user, pass)) => {
                f.user = percent_decode(user);
                f.password = percent_decode(pass);
            }
            None => f.user = percent_decode(u),
        }
    }
    if hostport.is_empty() {
        return None;
    }
    // A Mongo URI may list several hosts; the form shows the first.
    let first = hostport.split(',').next().unwrap_or(hostport);
    match first.rsplit_once(':') {
        Some((h, p)) if !h.is_empty() => {
            f.host = h.trim_matches(['[', ']']).to_string();
            f.port = p.parse().ok()?;
        }
        _ => f.host = first.trim_matches(['[', ']']).to_string(),
    }
    let db = path.split('?').next().unwrap_or("");
    if !db.is_empty() {
        f.database = percent_decode(db);
    }
    Some(f)
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let hex = std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("");
            if let Ok(v) = u8::from_str_radix(hex, 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Address Translation's advertised side: an IP address as the node
/// reports it, with the profile's port when none is written (`172.19.0.9`,
/// `172.19.0.9:9042`, `[::1]:9042`, `::1`). A host name is refused: a node
/// advertises an address, never a name.
pub fn parse_advertised(
    text: &str,
    default_port: u16,
) -> Result<std::net::SocketAddr, TranslationProblem> {
    let t = text.trim();
    if t.is_empty() {
        return Err(TranslationProblem::Empty);
    }
    if let Ok(a) = t.parse::<std::net::SocketAddr>() {
        return Ok(a);
    }
    let bare = t.trim_start_matches('[').trim_end_matches(']');
    bare.parse::<std::net::IpAddr>()
        .map(|ip| std::net::SocketAddr::new(ip, default_port))
        .map_err(|_| TranslationProblem::AdvertisedNotIp)
}

/// Address Translation's reachable side: one host or IP with an optional
/// port, as a contact point is written, as `host:port`. The name is
/// resolved when the session opens, not here.
pub fn parse_reachable(text: &str, default_port: u16) -> Result<String, TranslationProblem> {
    if text.trim().is_empty() {
        return Err(TranslationProblem::Empty);
    }
    match contact_points(text, default_port) {
        Ok(mut points) if points.len() == 1 && !text.contains(',') => Ok(points.remove(0)),
        _ => Err(TranslationProblem::BadReachable),
    }
}

/// The form's check of each row, as typed: a side holding a `{{variable}}`
/// is checked when the session opens, once it has its value.
pub fn translation_problems(
    rows: &[Translation],
    default_port: u16,
) -> Vec<(usize, TranslationProblem)> {
    let var = |s: &str| s.contains("{{");
    rows.iter()
        .enumerate()
        .filter_map(|(i, r)| {
            let adv = if var(&r.advertised) {
                Ok(())
            } else {
                parse_advertised(&r.advertised, default_port).map(|_| ())
            };
            let reach = if var(&r.reachable) {
                Ok(())
            } else {
                parse_reachable(&r.reachable, default_port).map(|_| ())
            };
            adv.and(reach).err().map(|p| (i, p))
        })
        .collect()
}

/// Add a Translation: a row from `advertised` to the profile's first
/// contact point, replacing a row for the same advertised address.
pub fn add_translation(f: &mut NoSqlFields, advertised: &str) {
    let reachable = contact_points(&f.host, f.port)
        .ok()
        .and_then(|p| p.into_iter().next())
        .unwrap_or_else(|| format!("127.0.0.1:{}", f.port));
    f.translations.retain(|r| r.advertised.trim() != advertised);
    f.translations.push(Translation {
        advertised: advertised.to_string(),
        reachable,
    });
}

/// Cassandra's contact points as the driver takes them, `host:port`
/// each: the list is split on commas, a point without a port takes
/// `default_port`, and an IPv6 address is bracketed (`[::1]:9042`; a
/// bare `::1` is an address, not host `:` port 1).
pub fn contact_points(text: &str, default_port: u16) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for point in text.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let (host, port) = if let Some(rest) = point.strip_prefix('[') {
            let (host, after) = rest
                .split_once(']')
                .ok_or_else(|| format!("the contact point {point} has no closing ]"))?;
            match after {
                "" => (host, None),
                _ => match after.strip_prefix(':') {
                    Some(p) => (host, Some(p)),
                    None => return Err(format!("the contact point {point} is not host:port")),
                },
            }
        } else if point.matches(':').count() > 1 {
            // More than one colon and no brackets: an IPv6 address alone.
            (point, None)
        } else {
            match point.split_once(':') {
                Some((h, p)) => (h, Some(p)),
                None => (point, None),
            }
        };
        if host.is_empty() {
            return Err(format!("the contact point {point} has no host"));
        }
        let port = match port {
            None => default_port,
            Some(p) => p
                .trim()
                .parse::<u16>()
                .ok()
                .filter(|p| *p > 0)
                .ok_or_else(|| {
                    format!("the contact point {point} has a port that is not a number")
                })?,
        };
        out.push(if host.contains(':') {
            format!("[{host}]:{port}")
        } else {
            format!("{host}:{port}")
        });
    }
    if out.is_empty() {
        return Err("name at least one contact point (a host, or host:port)".into());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct NoSecrets;
    impl SecretStore for NoSecrets {
        fn is_locked(&self) -> bool {
            false
        }
        fn exists(&self) -> bool {
            false
        }
        fn unlock(&self, _: &secrecy::SecretString) -> hs_core::secrets::Result<()> {
            Ok(())
        }
        fn lock(&self) {}
        fn get(&self, _: &SecretRef) -> hs_core::secrets::Result<secrecy::SecretString> {
            unreachable!("these tests use plain passwords")
        }
        fn set(
            &self,
            _: &SecretRef,
            _: &str,
            _: &secrecy::SecretString,
        ) -> hs_core::secrets::Result<()> {
            Ok(())
        }
        fn delete(&self, _: &SecretRef) -> hs_core::secrets::Result<()> {
            Ok(())
        }
        fn list(&self) -> hs_core::secrets::Result<Vec<(SecretRef, String)>> {
            Ok(Vec::new())
        }
    }

    #[test]
    fn a_mongo_uri_fills_the_form() {
        let f = parse_url("mongodb://alice:p%40ss@db.example.com:27018/shop").unwrap();
        assert_eq!(f.kind, "mongodb");
        assert_eq!(f.host, "db.example.com");
        assert_eq!(f.port, 27018);
        assert_eq!(f.user, "alice");
        assert_eq!(f.password, "p@ss");
        assert_eq!(f.database, "shop");
        // A replica set lists several hosts; the form shows the first.
        let f = parse_url("mongodb://a.example:27017,b.example:27017/shop").unwrap();
        assert_eq!(f.host, "a.example");
        // SRV keeps the URI, because DNS holds the seed list.
        let f = parse_url("mongodb+srv://user@cluster.example.net/shop").unwrap();
        assert!(f.uri.starts_with("mongodb+srv://"));
    }

    #[test]
    fn a_couch_url_fills_the_form() {
        let f = parse_url("http://admin:secret@localhost:5984/orders").unwrap();
        assert_eq!(f.kind, "couchdb");
        assert!(!f.tls);
        assert_eq!(f.port, 5984);
        assert_eq!(f.database, "orders");
        let f = parse_url("https://couch.example.com").unwrap();
        assert!(f.tls);
        assert_eq!(f.port, 5984);
        assert_eq!(parse_url("redis://x"), None);
    }

    #[test]
    fn fields_round_trip_and_keep_one_kind_only() {
        let f = NoSqlFields {
            kind: "mongodb".into(),
            host: "db".into(),
            port: 27018,
            user: "alice".into(),
            password: "secret:01J".into(),
            database: "shop".into(),
            tunnel_ssh: "ssh-1".into(),
            ..Default::default()
        };
        let mut table = toml::Table::new();
        f.write_into(&mut table);
        assert_eq!(NoSqlFields::from_table("mongodb", &table), f);
        // Switching kind replaces the table rather than leaving both.
        let c = NoSqlFields {
            kind: "couchdb".into(),
            port: 5984,
            ..Default::default()
        };
        c.write_into(&mut table);
        assert!(!table.contains_key("mongodb"));
        assert_eq!(NoSqlFields::from_table("couchdb", &table).kind, "couchdb");
    }

    #[test]
    fn resolving_reports_missing_variables() {
        let f = NoSqlFields {
            host: "{{db_host}}".into(),
            ..Default::default()
        };
        let lookup = |v: &str| {
            if v.contains("{{") {
                Err(vec!["db_host".to_string()])
            } else {
                Ok(v.to_string())
            }
        };
        assert_eq!(
            f.resolve_mongo(false, &NoSecrets, &lookup).err(),
            Some(ProfileError::MissingVariables(vec!["db_host".into()]))
        );
    }

    #[test]
    fn couch_builds_its_url_from_the_host_and_tls_flag() {
        let f = NoSqlFields {
            kind: "couchdb".into(),
            host: "couch".into(),
            port: 5984,
            ..Default::default()
        };
        let cfg = f
            .resolve_couch(true, &NoSecrets, &|v: &str| Ok(v.to_string()))
            .unwrap();
        assert_eq!(cfg.url, "http://couch:5984");
        assert!(cfg.read_only);
        let f = NoSqlFields { tls: true, ..f };
        assert_eq!(
            f.resolve_couch(false, &NoSecrets, &|v: &str| Ok(v.to_string()))
                .unwrap()
                .url,
            "https://couch:5984"
        );
    }

    #[test]
    fn the_label_never_shows_a_uri() {
        let f = NoSqlFields {
            uri: "mongodb://user:secret@host/shop".into(),
            database: "shop".into(),
            ..Default::default()
        };
        assert!(!f.label().contains("secret"));
        assert_eq!(NoSqlFields::default().label(), "MongoDB · 127.0.0.1:27017");
    }

    #[test]
    fn a_dynamodb_profile_keeps_its_own_fields_and_no_others() {
        let f = NoSqlFields {
            kind: "dynamodb".into(),
            region: "eu-west-1".into(),
            uri: "http://me:hidden@127.0.0.1:8000".into(),
            user: "AKIA".into(),
            password: "secret:01ABC".into(),
            session_token: "secret:01ABD".into(),
            ..Default::default()
        };
        let mut t = toml::Table::new();
        f.write_into(&mut t);
        assert_eq!(NoSqlFields::from_table("dynamodb", &t), f);
        assert!(t["dynamodb"].get("host").is_none());
        assert_eq!(f.label(), "DynamoDB · 127.0.0.1:8000");
        let aws = NoSqlFields::from_table("dynamodb", &toml::Table::new());
        assert_eq!(aws.place(), "us-east-1");
        let none = aws.resolve_dynamo(true, &NoSecrets, &|v: &str| Ok(v.to_string()));
        assert!(matches!(none, Err(ProfileError::Invalid(_))));
    }

    #[test]
    fn each_kind_has_its_own_default_port() {
        assert_eq!(NoSqlFields::default_port("mongodb"), 27017);
        assert_eq!(NoSqlFields::default_port("couchdb"), 5984);
        assert_eq!(NoSqlFields::default_port("cassandra"), 9042);
        assert_eq!(NoSqlFields::default().store_kind(), Some(StoreKind::Mongo));
        // Cassandra is a store since FEAT-0172, DynamoDB since FEAT-0215.
        assert_eq!(
            NoSqlFields {
                kind: "cassandra".into(),
                ..Default::default()
            }
            .store_kind(),
            Some(StoreKind::Cassandra)
        );
        assert_eq!(
            NoSqlFields {
                kind: "dynamodb".into(),
                ..Default::default()
            }
            .store_kind(),
            Some(StoreKind::Dynamo)
        );
        // A Cassandra table written without a port takes 9042.
        let mut table = toml::Table::new();
        let mut c = toml::Table::new();
        c.insert("host".into(), toml::Value::String("cass".into()));
        table.insert("cassandra".into(), toml::Value::Table(c));
        assert_eq!(NoSqlFields::from_table("cassandra", &table).port, 9042);
    }

    fn cassandra_fields() -> NoSqlFields {
        NoSqlFields {
            kind: "cassandra".into(),
            host: "10.0.0.1, 10.0.0.2:9043".into(),
            port: 9042,
            user: "dev".into(),
            password: "secret:01J".into(),
            database: "shop".into(),
            tls: true,
            datacenter: "dc1".into(),
            tls_verify: false,
            ca_file: "company-ca.pem".into(),
            ..Default::default()
        }
    }

    #[test]
    fn a_cassandra_profile_round_trips_and_keeps_its_own_fields() {
        let f = cassandra_fields();
        let mut table = toml::Table::new();
        f.write_into(&mut table);
        let back = NoSqlFields::from_table("cassandra", &table);
        // MongoDB's own fields are not written for this kind, so they come
        // back as their defaults.
        assert_eq!(back, f);
        let t = table["cassandra"].as_table().unwrap();
        assert_eq!(t["datacenter"].as_str(), Some("dc1"));
        assert!(!t.contains_key("auth_source"));
        // Switching to another kind drops the Cassandra table, and the
        // other kinds do not write Cassandra's fields.
        let m = NoSqlFields::default();
        m.write_into(&mut table);
        assert!(!table.contains_key("cassandra"));
        assert!(
            !table["mongodb"]
                .as_table()
                .unwrap()
                .contains_key("datacenter")
        );
        // A profile written before TLS had a Verify box verifies.
        assert!(NoSqlFields::from_table("cassandra", &toml::Table::new()).tls_verify);
    }

    #[test]
    fn address_translation_rows_parse_by_their_sides() {
        use std::net::SocketAddr;
        let a = |t: &str| parse_advertised(t, 9042);
        assert_eq!(
            a("172.19.0.9"),
            Ok("172.19.0.9:9042".parse::<SocketAddr>().unwrap())
        );
        assert_eq!(
            a(" 172.19.0.9:9043 "),
            Ok("172.19.0.9:9043".parse().unwrap())
        );
        assert_eq!(a("::1"), Ok("[::1]:9042".parse().unwrap()));
        assert_eq!(a("[::1]"), Ok("[::1]:9042".parse().unwrap()));
        assert_eq!(a("[fe80::1]:9050"), Ok("[fe80::1]:9050".parse().unwrap()));
        // A node advertises an address, never a name.
        assert_eq!(a("cass-1"), Err(TranslationProblem::AdvertisedNotIp));
        assert_eq!(a("cass-1:9042"), Err(TranslationProblem::AdvertisedNotIp));
        assert_eq!(a(""), Err(TranslationProblem::Empty));
        let r = |t: &str| parse_reachable(t, 9042);
        assert_eq!(r("localhost"), Ok("localhost:9042".into()));
        assert_eq!(r("127.0.0.1:19042"), Ok("127.0.0.1:19042".into()));
        assert_eq!(r("::1"), Ok("[::1]:9042".into()));
        assert_eq!(r("a, b"), Err(TranslationProblem::BadReachable));
        assert_eq!(r("host:port"), Err(TranslationProblem::BadReachable));
        // The form checks rows as typed; a variable waits for its value.
        let rows = vec![
            Translation {
                advertised: "172.19.0.9".into(),
                reachable: "localhost".into(),
            },
            Translation {
                advertised: "cass-1".into(),
                reachable: "localhost".into(),
            },
            Translation {
                advertised: "{{node_ip}}".into(),
                reachable: "{{gateway}}:9042".into(),
            },
            Translation {
                advertised: "10.0.0.1".into(),
                reachable: "".into(),
            },
        ];
        assert_eq!(
            translation_problems(&rows, 9042),
            vec![
                (1, TranslationProblem::AdvertisedNotIp),
                (3, TranslationProblem::Empty)
            ]
        );
    }

    #[test]
    fn address_translation_round_trips_and_resolves() {
        let f = NoSqlFields {
            translations: vec![Translation {
                advertised: "{{node}}".into(),
                reachable: "localhost".into(),
            }],
            ..cassandra_fields()
        };
        let mut table = toml::Table::new();
        f.write_into(&mut table);
        assert_eq!(NoSqlFields::from_table("cassandra", &table), f);
        // Not written for another kind; read back empty when absent.
        let mut m = toml::Table::new();
        NoSqlFields::default().write_into(&mut m);
        assert!(
            !m["mongodb"]
                .as_table()
                .unwrap()
                .contains_key("translations")
        );
        assert!(
            NoSqlFields::from_table("cassandra", &toml::Table::new())
                .translations
                .is_empty()
        );
        // Variables resolved, then parsed with the profile's port.
        let lookup = |v: &str| Ok(v.replace("{{node}}", "172.19.0.9"));
        let cfg = NoSqlFields {
            password: "typed".into(),
            ..f.clone()
        }
        .resolve_cassandra(false, &NoSecrets, &lookup)
        .unwrap();
        assert_eq!(
            cfg.translations,
            vec![(
                "172.19.0.9:9042".parse().unwrap(),
                "localhost:9042".to_string()
            )]
        );
        // A row that does not parse is a refusal naming it.
        let bad = NoSqlFields {
            password: "typed".into(),
            translations: vec![Translation {
                advertised: "cass-1".into(),
                reachable: "localhost".into(),
            }],
            ..f
        };
        assert!(matches!(
            bad.resolve_cassandra(false, &NoSecrets, &|v: &str| Ok(v.to_string())),
            Err(ProfileError::Invalid(m)) if m.contains("row 1")
        ));
    }

    #[test]
    fn add_a_translation_points_at_the_first_contact_point() {
        let mut f = NoSqlFields {
            host: "localhost, other:9050".into(),
            ..cassandra_fields()
        };
        add_translation(&mut f, "172.19.0.9:9042");
        assert_eq!(f.translations[0].reachable, "localhost:9042");
        // Again for the same address replaces the row.
        f.host = "gw:19042".into();
        add_translation(&mut f, "172.19.0.9:9042");
        assert_eq!(f.translations.len(), 1);
        assert_eq!(f.translations[0].reachable, "gw:19042");
        f.host = "::1".into();
        add_translation(&mut f, "10.0.0.1:9042");
        assert_eq!(f.translations[1].reachable, "[::1]:9042");
    }

    #[test]
    fn contact_points_are_parsed_with_their_ports() {
        let p = |t: &str| contact_points(t, 9042);
        assert_eq!(p("cass").unwrap(), vec!["cass:9042"]);
        assert_eq!(p("cass:9043").unwrap(), vec!["cass:9043"]);
        assert_eq!(
            p(" 10.0.0.1 , 10.0.0.2:9043,,").unwrap(),
            vec!["10.0.0.1:9042", "10.0.0.2:9043"]
        );
        // IPv6: bracketed with or without a port, and bare.
        assert_eq!(p("[::1]:9044").unwrap(), vec!["[::1]:9044"]);
        assert_eq!(p("[::1]").unwrap(), vec!["[::1]:9042"]);
        assert_eq!(p("::1").unwrap(), vec!["[::1]:9042"]);
        assert_eq!(
            p("fe80::1, cass").unwrap(),
            vec!["[fe80::1]:9042", "cass:9042"]
        );
        // What cannot be used is said, naming the point.
        assert!(p("").unwrap_err().contains("at least one"));
        assert!(p(" , ").is_err());
        assert!(p("cass:nine").unwrap_err().contains("cass:nine"));
        assert!(p("cass:0").is_err());
        assert!(p(":9042").unwrap_err().contains("no host"));
        assert!(p("[::1").unwrap_err().contains("]"));
    }

    #[test]
    fn a_cassandra_profile_resolves_into_the_drivers_config() {
        let f = NoSqlFields {
            password: "typed".into(),
            ..cassandra_fields()
        };
        let cfg = f
            .resolve_cassandra(true, &NoSecrets, &|v: &str| Ok(v.to_string()))
            .unwrap();
        assert_eq!(cfg.contact_points, vec!["10.0.0.1:9042", "10.0.0.2:9043"]);
        assert_eq!(cfg.user, "dev");
        assert_eq!(cfg.password.as_deref(), Some("typed"));
        assert_eq!(cfg.keyspace, "shop");
        assert_eq!(cfg.datacenter, "dc1");
        assert!(cfg.tls && !cfg.tls_verify && cfg.read_only);
        assert_eq!(cfg.ca_file, "company-ca.pem");
        // The label and the sidebar name every point with its port.
        assert_eq!(f.place(), "10.0.0.1:9042, 10.0.0.2:9043");
        assert_eq!(f.label(), "Cassandra · 10.0.0.1:9042, 10.0.0.2:9043/shop");
        // A point that cannot be used is a refusal in words.
        let bad = NoSqlFields {
            host: "cass:nine".into(),
            ..f.clone()
        };
        assert!(matches!(
            bad.resolve_cassandra(false, &NoSecrets, &|v: &str| Ok(v.to_string())),
            Err(ProfileError::Invalid(m)) if m.contains("cass:nine")
        ));
    }

    #[test]
    fn a_cassandra_profile_reports_missing_variables_and_a_locked_vault() {
        let f = NoSqlFields {
            host: "{{cass_host}}".into(),
            datacenter: "{{dc}}".into(),
            ..cassandra_fields()
        };
        let lookup = |v: &str| {
            if v.contains("{{") {
                Err(vec![v.trim_matches(['{', '}']).to_string()])
            } else {
                Ok(v.to_string())
            }
        };
        assert_eq!(
            f.resolve_cassandra(false, &NoSecrets, &lookup).err(),
            Some(ProfileError::MissingVariables(vec!["cass_host".into()]))
        );
        let f = NoSqlFields {
            datacenter: "{{dc}}".into(),
            password: String::new(),
            ..cassandra_fields()
        };
        assert_eq!(
            f.resolve_cassandra(false, &NoSecrets, &lookup).err(),
            Some(ProfileError::MissingVariables(vec!["dc".into()]))
        );
        // The password is a vault reference: a locked vault is said,
        // never a connection attempt without it.
        struct Locked;
        impl SecretStore for Locked {
            fn is_locked(&self) -> bool {
                true
            }
            fn exists(&self) -> bool {
                true
            }
            fn unlock(&self, _: &secrecy::SecretString) -> hs_core::secrets::Result<()> {
                Ok(())
            }
            fn lock(&self) {}
            fn get(&self, _: &SecretRef) -> hs_core::secrets::Result<secrecy::SecretString> {
                unreachable!("a locked vault is not read")
            }
            fn set(
                &self,
                _: &SecretRef,
                _: &str,
                _: &secrecy::SecretString,
            ) -> hs_core::secrets::Result<()> {
                Ok(())
            }
            fn delete(&self, _: &SecretRef) -> hs_core::secrets::Result<()> {
                Ok(())
            }
            fn list(&self) -> hs_core::secrets::Result<Vec<(SecretRef, String)>> {
                Ok(Vec::new())
            }
        }
        let f = NoSqlFields {
            password: "secret:01HZX5J9K2M4N6P8Q0R2S4T6V8".into(),
            ..cassandra_fields()
        };
        assert_eq!(
            f.resolve_cassandra(false, &Locked, &|v: &str| Ok(v.to_string()))
                .err(),
            Some(ProfileError::VaultLocked)
        );
    }
}
