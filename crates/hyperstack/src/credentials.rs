//! The credentials table on Settings → Security.
//!
//! Every saved connection, flattened into the same eight columns whatever
//! kind it is, so one page answers "what is stored, and where does it point"
//! without opening six different forms. The password is masked; revealing one
//! row costs the master password and lapses on its own.
//!
//! Nothing here decrypts anything: a row carries the vault *reference*, and
//! the page reads the value through `SecretStore` only while that row is
//! revealed, so no plaintext is ever held in UI state.

use hs_core::connections::ConnectionProfile;
use hs_core::secrets::SecretRef;

/// What a row's password column holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Password {
    /// Nothing stored for this connection.
    None,
    /// In the vault. Revealing it asks for the master password.
    Vault(SecretRef),
    /// A `{{variable}}`: the name of an environment value, not a secret, so
    /// it is shown as it is — hiding it would hide which variable is used.
    Variable(String),
    /// Text sitting in the profile. The forms refuse to write this, but a
    /// hand-edited file can carry it; masked like a vault secret so a
    /// shoulder does not read it off the page.
    Plain(String),
}

impl Password {
    fn read(value: &str) -> Self {
        let v = value.trim();
        if v.is_empty() {
            Password::None
        } else if let Some(r) = SecretRef::parse(v) {
            Password::Vault(r)
        } else if v.starts_with("{{") {
            Password::Variable(v.to_string())
        } else {
            Password::Plain(v.to_string())
        }
    }
}

/// One connection, as the table shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub id: String,
    pub name: String,
    /// The profile's kind (`db`, `ssh`, …), or the source of a credential
    /// that is not a connection (`git`, `registry`, `ai`); the page turns
    /// it into a label.
    pub kind: String,
    /// What the source adds to that label: the forge for a Git credential,
    /// the provider for an AI key. Empty for connections.
    pub detail: String,
    /// Host, endpoint, the URI a document store was given, or the file for
    /// SQLite — whatever this profile points at, in one column. A separate
    /// connection-string column was dropped: it was empty for every kind
    /// but one, and that one puts its URI here instead.
    pub host: String,
    /// Empty when the kind has no port (S3, SQLite).
    pub port: String,
    pub user: String,
    pub password: Password,
    /// The second secret a kind stores. For SSH key auth this is the key
    /// passphrase; the file path stays in `key`.
    pub key_secret: Password,
    /// Key material that is not itself a secret: the SSH key file.
    pub key: String,
    /// What kind of credential the secret is, where the profile says so
    /// (`password`, `token`, `api-key`, `ntlm`): every connection that
    /// keeps a `service_auth::Credential`. Empty for every source that
    /// keeps a user and a password and no kind.
    pub auth: String,
}

fn port(p: u16) -> String {
    if p == 0 { String::new() } else { p.to_string() }
}

/// Flatten one profile. Kinds with no server of their own (an API
/// collection) return `None` rather than an empty row.
pub fn row(profile: &ConnectionProfile) -> Option<Row> {
    let f = &profile.fields;
    let mut r = blank(profile.id.clone(), profile.name.clone(), &profile.kind);
    match profile.kind.as_str() {
        "ssh" => {
            let v = hs_ssh::SshFields::from_table(f);
            r.host = v.host;
            r.port = port(v.port);
            r.user = v.user;
            r.key = v.key_path;
            // A key-auth host has two credentials: the key file (a path,
            // shown as it is) and the passphrase that opens it (the secret
            // in the Key column). Password auth has one.
            if v.auth == "key" {
                r.key_secret = Password::read(&v.key_passphrase);
            } else {
                r.password = Password::read(&v.password);
            }
        }
        "db" => {
            let v = tool_db::profile::DbFields::from_table(f);
            // SQLite has a file where the others have a host.
            r.host = if v.path.is_empty() { v.host } else { v.path };
            r.port = port(v.port);
            r.user = v.user;
            r.password = Password::read(&v.password);
        }
        "redis" | "valkey" => {
            let v = tool_redis::profile::RedisFields::from_table(f);
            r.host = v.host;
            r.port = port(v.port);
            r.user = v.user;
            r.password = Password::read(&v.password);
        }
        "dynamodb" => {
            let v = tool_nosql::profile::NoSqlFields::from_table(&profile.kind, f);
            r.host = v.place();
            r.user = v.user;
            r.password = Password::read(&v.password);
        }
        "mongodb" | "couchdb" | "qdrant" | "cassandra" => {
            let v = tool_nosql::profile::NoSqlFields::from_table(&profile.kind, f);
            // A URI wins over host and port in the driver, so it is what
            // this profile actually points at. Cassandra's host is its
            // list of contact points.
            r.host = if v.uri.is_empty() { v.host } else { v.uri };
            r.port = port(v.port);
            r.user = v.user;
            r.password = Password::read(&v.password);
        }
        "elasticsearch" => {
            let v = hs_core::elastic::ElasticFields::from_table(f);
            // A profile written by hand can hold a sign-in in its
            // address, which the form refuses: it is not shown.
            r.host = hs_core::elastic::without_sign_in(&v.url);
            r.user = v.credential.user;
            r.password = Password::read(&v.credential.secret);
            // A token and an API key are not a password another
            // connection could sign in with (`offered`).
            r.auth = v.credential.auth;
        }
        kind if hs_core::connections::is_automation_kind(kind) => {
            let v = tool_automation::profile::AutomationFields::from_table(kind, f);
            r.host = v.url;
            r.user = v.credential.user;
            r.password = Password::read(&v.credential.secret);
            r.auth = v.credential.auth;
        }
        kind if hs_core::connections::is_tracker_kind(kind) => {
            let v = tool_tracker::profile::TrackerFields::from_table(kind, f);
            r.host = v.url;
            r.user = v.credential.user;
            r.password = Password::read(&v.credential.secret);
            r.auth = v.credential.auth;
        }
        kind if hs_core::connections::is_email_kind(kind) => {
            let v = tool_email::profile::EmailFields::from_table(kind, f);
            r.host = v.url;
            r.user = v.credential.user;
            r.password = Password::read(&v.credential.secret);
            r.auth = v.credential.auth;
        }
        kind if hs_core::connections::is_etl_kind(kind) => {
            let v = tool_etl::server::profile::HopFields::from_table(f);
            r.host = v.url;
            r.user = v.credential.user;
            r.password = Password::read(&v.credential.secret);
            r.auth = v.credential.auth;
        }
        kind if hs_core::connections::is_analytics_kind(kind) => {
            let v = tool_analytics::profile::AnalyticsFields::from_table(kind, f);
            r.host = v.url;
            r.user = v.credential.user;
            r.password = Password::read(&v.credential.secret);
            r.auth = v.credential.auth;
        }
        kind if hs_core::connections::is_queue_kind(kind) => {
            let v = tool_queue::profile::QueueFields::from_table(kind, f);
            r.host = v.address;
            r.user = v.user;
            r.password = Password::read(&v.secret);
            r.auth = v.auth;
        }
        kind if hs_core::connections::is_idm_kind(kind) => {
            let v = tool_idm::profile::IdmFields::from_table(kind, f);
            r.host = v.url;
            r.user = v.credential.user;
            r.password = Password::read(&v.credential.secret);
            r.auth = v.credential.auth;
        }
        "s3" => {
            let v = hs_core::objstore::profile::S3Fields::from_table(f);
            r.host = v.endpoint;
            r.user = v.access_key;
            r.password = Password::read(&v.secret_key);
        }
        "webdav" => {
            let v = hs_core::objstore::http_profile::WebdavFields::from_table(f);
            r.host = v.url;
            r.user = v.user;
            r.password = Password::read(&v.password);
        }
        "nexus" => {
            let v = hs_core::objstore::http_profile::NexusFields::from_table(f);
            r.host = v.url;
            r.user = v.user;
            r.password = Password::read(&v.password);
        }
        "k8s" => {
            // A cluster signs in with a token, or with credentials inside
            // a kubeconfig pasted into the profile.
            let v = hs_container::profile::ContainerFields::from_table(f);
            r.host = if v.context.is_empty() {
                v.kubeconfig_path
            } else {
                v.context
            };
            r.user = v.impersonate_user;
            r.password = Password::read(&v.token);
            r.auth = "token".into();
            r.key_secret = vault_only(&v.kubeconfig_inline);
        }
        kind if hs_core::connections::is_container_kind(kind) => {
            // An engine's secrets are the registry it pushes to and the
            // TLS client key, which may instead be a file path.
            let v = hs_container::profile::ContainerFields::from_table(f);
            r.host = if v.host.is_empty() { v.socket } else { v.host };
            r.port = port(v.port);
            r.user = v.registry_user;
            r.password = Password::read(&v.registry_password);
            r.key_secret = vault_only(&v.tls_key);
            if r.key_secret == Password::None {
                r.key = v.tls_key;
            }
        }
        _ => return None,
    }
    Some(r)
}

/// A field that is either a vault reference or something else entirely (a
/// file path): only the reference is a secret to show.
fn vault_only(value: &str) -> Password {
    match SecretRef::parse(value.trim()) {
        Some(r) => Password::Vault(r),
        None => Password::None,
    }
}

/// The id prefix of a row that is not a connection profile.
pub const GIT: &str = "git:";
pub const REGISTRY: &str = "registry:";
/// The id of the API Client's proxy password, the one row of its kind.
pub const API_PROXY: &str = "api-proxy";
/// The passphrase of an API Client certificate, by its place in the list.
pub const API_CERT: &str = "api-cert:";
pub const AI: &str = "ai:";

fn blank(id: String, name: String, kind: &str) -> Row {
    Row {
        id,
        name,
        kind: kind.to_string(),
        detail: String::new(),
        host: String::new(),
        port: String::new(),
        user: String::new(),
        password: Password::None,
        key_secret: Password::None,
        key: String::new(),
        auth: String::new(),
    }
}

/// Every saved credential, from every place one is kept: the connection
/// profiles, then Git credentials, container registries and AI providers.
pub fn rows_from(
    profiles: &[ConnectionProfile],
    git: &[hs_core::git_hosts::GitCredential],
    registries: &[hs_core::settings::Registry],
    providers: &[hs_core::settings::AiProvider],
) -> Vec<Row> {
    let mut out: Vec<Row> = profiles.iter().filter_map(row).collect();
    for g in git {
        let mut r = blank(format!("{GIT}{}", g.id), g.label(), "git");
        r.detail = g.kind.name().to_string();
        r.host = g.host();
        r.user = g.username.clone();
        r.password = Password::read(&g.token);
        out.push(r);
    }
    for (i, reg) in registries.iter().enumerate() {
        let name = if reg.name.trim().is_empty() {
            reg.host().to_string()
        } else {
            reg.name.clone()
        };
        let mut r = blank(format!("{REGISTRY}{i}"), name, "registry");
        r.host = reg.host().to_string();
        r.user = reg.user.clone();
        r.password = Password::read(&reg.password);
        out.push(r);
    }
    for p in providers {
        let mut r = blank(format!("{AI}{}", p.id), p.name.clone(), "ai");
        r.detail = p.kind.label().to_string();
        r.host = p.base_url.clone();
        r.password = Password::read(&p.api_key);
        r.key_secret = Password::read(&p.secret_key);
        out.push(r);
    }
    out
}

/// Whether a saved credential is offered to a connection of `kind` in Use
/// Saved Credential: like for like. A token or an API key is offered only
/// to a kind that takes one as such, and a password only where a password
/// signs in - anywhere else [`apply`] could only write it as something it
/// is not (BUG-0169). What a kind takes is asked of the kind itself: the
/// credential is written into an empty profile of it and read back.
pub fn offered(row: &Row, kind: &str) -> bool {
    let auth = match row.auth.as_str() {
        "" => "password",
        "none" => return false,
        a => a,
    };
    let mut probe = ConnectionProfile {
        kind: kind.to_string(),
        ..Default::default()
    };
    if !apply(&mut probe, auth, "", "secret:0") {
        return false;
    }
    match self::row(&probe) {
        // A kind that keeps no credential kind takes a user and a password.
        Some(r) if r.auth.is_empty() => auth == "password",
        Some(r) => r.auth == auth,
        None => false,
    }
}

/// Write a user and a password reference into a profile, in the fields its
/// kind keeps them in: what [`row`] reads, written back (FEAT-0125, a
/// saved credential reused in another connection). False for a kind that
/// keeps no user and password.
///
/// `auth` is the saved credential's kind ([`Row::auth`]; empty reads as a
/// password). A profile that keeps a credential kind takes it with the
/// secret, so a token is not saved as a password, nor a password reused
/// on a profile set to API Key sent as an API key (BUG-0169).
pub fn apply(profile: &mut ConnectionProfile, auth: &str, user: &str, secret: &str) -> bool {
    let f = &mut profile.fields;
    // A saved credential with no kind signs in with a password.
    let set = |c: &mut hs_core::service_auth::Credential| {
        c.user = user.to_string();
        c.secret = secret.to_string();
        c.auth = match auth {
            "" | "none" => "password".into(),
            a => a.to_string(),
        };
    };
    match profile.kind.as_str() {
        "ssh" => {
            let mut v = hs_ssh::SshFields::from_table(f);
            v.user = user.to_string();
            v.password = secret.to_string();
            v.auth = "password".into();
            v.write_into(f);
        }
        "db" => {
            let mut v = tool_db::profile::DbFields::from_table(f);
            v.user = user.to_string();
            v.password = secret.to_string();
            v.write_into(f);
        }
        "redis" | "valkey" => {
            let mut v = tool_redis::profile::RedisFields::from_table(f);
            v.user = user.to_string();
            v.password = secret.to_string();
            v.write_into(f);
        }
        "mongodb" | "couchdb" | "qdrant" | "cassandra" | "dynamodb" => {
            let mut v = tool_nosql::profile::NoSqlFields::from_table(&profile.kind, f);
            v.user = user.to_string();
            v.password = secret.to_string();
            v.write_into(f);
        }
        "elasticsearch" => {
            let mut v = hs_core::elastic::ElasticFields::from_table(f);
            v.credential.user = user.to_string();
            v.credential.secret = secret.to_string();
            v.credential.auth = match auth {
                "token" | "api-key" => auth.to_string(),
                _ => "password".into(),
            };
            v.write_into(f);
        }
        kind if hs_core::connections::is_automation_kind(kind) => {
            let mut v = tool_automation::profile::AutomationFields::from_table(kind, f);
            set(&mut v.credential);
            v.write_into(f);
        }
        kind if hs_core::connections::is_tracker_kind(kind) => {
            let mut v = tool_tracker::profile::TrackerFields::from_table(kind, f);
            set(&mut v.credential);
            v.write_into(f);
        }
        kind if hs_core::connections::is_idm_kind(kind) => {
            let mut v = tool_idm::profile::IdmFields::from_table(kind, f);
            set(&mut v.credential);
            v.write_into(f);
        }
        kind if hs_core::connections::is_email_kind(kind) => {
            let mut v = tool_email::profile::EmailFields::from_table(kind, f);
            set(&mut v.credential);
            v.write_into(f);
        }
        kind if hs_core::connections::is_etl_kind(kind) => {
            let mut v = tool_etl::server::profile::HopFields::from_table(f);
            set(&mut v.credential);
            v.write_into(f);
        }
        kind if hs_core::connections::is_analytics_kind(kind) => {
            let mut v = tool_analytics::profile::AnalyticsFields::from_table(kind, f);
            set(&mut v.credential);
            v.write_into(f);
        }
        kind if hs_core::connections::is_queue_kind(kind) => {
            let mut v = tool_queue::profile::QueueFields::from_table(kind, f);
            v.user = user.to_string();
            v.secret = secret.to_string();
            v.auth = match auth {
                "" | "none" => "password".into(),
                a => a.to_string(),
            };
            v.write_into(f);
        }
        "s3" => {
            let mut v = hs_core::objstore::profile::S3Fields::from_table(f);
            v.access_key = user.to_string();
            v.secret_key = secret.to_string();
            v.write_into(f);
        }
        "webdav" => {
            let mut v = hs_core::objstore::http_profile::WebdavFields::from_table(f);
            v.user = user.to_string();
            v.password = secret.to_string();
            v.write_into(f);
        }
        "nexus" => {
            let mut v = hs_core::objstore::http_profile::NexusFields::from_table(f);
            v.user = user.to_string();
            v.password = secret.to_string();
            v.write_into(f);
        }
        kind if kind != "k8s" && hs_core::connections::is_container_kind(kind) => {
            let mut v = hs_container::profile::ContainerFields::from_table(f);
            v.registry_user = user.to_string();
            v.registry_password = secret.to_string();
            v.write_into(f);
        }
        _ => return false,
    }
    true
}

/// Whether [`apply`] can write into a profile of `kind`.
pub fn accepts(kind: &str) -> bool {
    let mut probe = ConnectionProfile {
        kind: kind.to_string(),
        ..Default::default()
    };
    apply(&mut probe, "", "", "")
}

/// Every saved credential the services know of, for Settings → Security.
pub fn rows(s: &hs_core::Services) -> Vec<Row> {
    let settings = s.settings.read();
    let mut out = rows_from(
        s.connections.read().all(),
        s.git_credentials.read().all(),
        &settings.containers.registries,
        &settings.ai.providers,
    );
    out.extend(api_proxy_row(&settings.api.proxy, &s.t("settings-api")));
    out.extend(api_certificate_rows(
        &settings.api.certificates,
        &s.t("settings-api"),
    ));
    out
}

/// The API Client's client certificates that keep a passphrase; `name` is
/// their page's.
pub fn api_certificate_rows(
    certificates: &[hs_core::settings::ApiCertificate],
    name: &str,
) -> Vec<Row> {
    certificates
        .iter()
        .enumerate()
        .filter(|(_, c)| SecretRef::parse(&c.passphrase).is_some())
        .map(|(i, c)| {
            let mut r = blank(format!("{API_CERT}{i}"), name.to_string(), "api-cert");
            r.host = c.host.clone();
            r.password = Password::read(&c.passphrase);
            r
        })
        .collect()
}

/// The API Client's proxy, when it keeps a password (Settings → API
/// Client); `name` is that page's.
pub fn api_proxy_row(proxy: &hs_core::settings::ApiProxy, name: &str) -> Option<Row> {
    hs_core::secrets::SecretRef::parse(&proxy.password)?;
    let mut r = blank(API_PROXY.to_string(), name.to_string(), "api-proxy");
    r.host = proxy.url.clone();
    r.user = proxy.user.clone();
    r.password = Password::read(&proxy.password);
    Some(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(kind: &str, table: &str) -> ConnectionProfile {
        ConnectionProfile {
            name: format!("a {kind}"),
            kind: kind.into(),
            fields: toml::from_str(table).expect("fixture parses"),
            ..Default::default()
        }
    }

    /// The API Client's proxy password is listed while one is stored,
    /// and only then (FEAT-0201).
    #[test]
    fn the_api_proxy_is_listed_only_while_it_keeps_a_password() {
        let mut proxy = hs_core::settings::ApiProxy {
            url: "http://proxy.example:3128".into(),
            user: "ada".into(),
            ..Default::default()
        };
        assert!(api_proxy_row(&proxy, "API Client").is_none());
        proxy.password = "secret:01DK".into();
        let row = api_proxy_row(&proxy, "API Client").expect("a stored password is listed");
        assert_eq!(row.id, API_PROXY);
        assert_eq!(row.kind, "api-proxy");
        assert_eq!(row.host, "http://proxy.example:3128");
        assert_eq!(row.user, "ada");
        assert!(matches!(row.password, Password::Vault(_)));
    }

    /// A client certificate is listed while its passphrase is stored, under
    /// its own place in the list (FEAT-0203).
    #[test]
    fn a_client_certificate_is_listed_only_while_it_keeps_a_passphrase() {
        let cert = |host: &str, passphrase: &str| hs_core::settings::ApiCertificate {
            host: host.into(),
            passphrase: passphrase.into(),
            ..Default::default()
        };
        let rows = api_certificate_rows(
            &[
                cert("plain.example", ""),
                cert("partner.example:8443", "secret:01DK"),
            ],
            "API Client",
        );
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, "api-cert:1");
        assert_eq!(rows[0].kind, "api-cert");
        assert_eq!(rows[0].host, "partner.example:8443");
        assert!(matches!(rows[0].password, Password::Vault(_)));
    }

    /// What `apply` writes, `row` reads back, for every kind that keeps a
    /// user and a password (FEAT-0125).
    #[test]
    fn a_reused_credential_lands_where_each_kind_keeps_it() {
        for kind in [
            "ssh",
            "db",
            "redis",
            "mongodb",
            "dynamodb",
            "elasticsearch",
            "jenkins",
            "redmine",
            "keycloak",
            "rabbitmq",
            "s3",
            "webdav",
            "nexus",
            "docker",
            "metabase",
            "tableau",
            "sasviya",
            "superset",
            "powerbi",
        ] {
            assert!(accepts(kind), "{kind} keeps a credential");
            let mut p = profile(kind, "");
            assert!(apply(&mut p, "", "ada", "secret:01COPY"));
            let r = row(&p).unwrap_or_else(|| panic!("{kind} is listed"));
            assert_eq!(r.user, "ada", "{kind}");
            assert_eq!(
                r.password,
                Password::Vault(SecretRef("01COPY".into())),
                "{kind}"
            );
        }
        assert!(
            !accepts("k8s"),
            "a cluster's token is not a user and password"
        );
        assert!(!accepts("api"));
    }

    /// A saved credential keeps its kind when it is reused on an
    /// Elasticsearch profile: a password put on a profile set to API Key
    /// would otherwise be sent as `Authorization: ApiKey <password>`. And
    /// a token or an API key is not offered where it would be a password.
    #[test]
    fn a_reused_credential_keeps_its_kind_on_an_elasticsearch_profile() {
        use hs_core::elastic::ElasticFields;
        let elastic = |auth: &str| {
            profile(
                "elasticsearch",
                &format!(
                    "[elasticsearch]\nurl = \"https://es:9200\"\nauth = \"{auth}\"\nsecret = \"secret:01OLD\"\n"
                ),
            )
        };
        for (was, saved, becomes) in [
            ("api-key", "", "password"),
            ("api-key", "password", "password"),
            ("password", "api-key", "api-key"),
            ("none", "token", "token"),
        ] {
            let mut p = elastic(was);
            assert!(apply(&mut p, saved, "ada", "secret:01COPY"));
            let c = ElasticFields::from_table(&p.fields).credential;
            assert_eq!(c.auth, becomes, "{was} given a saved {saved:?}");
            assert_eq!(
                (c.user.as_str(), c.secret.as_str()),
                ("ada", "secret:01COPY")
            );
        }
        // The row says which kind it is, and only like is offered for like.
        let key = row(&elastic("api-key")).expect("listed");
        assert_eq!(key.auth, "api-key");
        assert!(offered(&key, "elasticsearch"));
        assert!(
            !offered(&key, "db"),
            "an API key is not a database password"
        );
        let password = row(&elastic("password")).expect("listed");
        assert!(offered(&password, "db") && offered(&password, "elasticsearch"));
        // A source that keeps no kind is a user and a password, as before.
        let db = row(&profile(
            "db",
            "[db]\nuser = \"app\"\npassword = \"secret:01HQ\"\n",
        ))
        .expect("listed");
        assert_eq!(db.auth, "");
        assert!(offered(&db, "ssh") && offered(&db, "elasticsearch"));
    }

    /// A token or an API key kept by any connection says what it is, is
    /// offered only to a kind that takes that kind of credential, and is
    /// saved as one - never as a password with no user (BUG-0169).
    #[test]
    fn a_reused_token_or_api_key_keeps_its_kind_on_every_connection() {
        let saved = |kind: &str, auth: &str| {
            let table = if hs_core::connections::is_automation_kind(kind) {
                "automation"
            } else {
                "tracker"
            };
            row(&profile(
                kind,
                &format!(
                    "[{table}]\nurl = \"http://h\"\nauth = \"{auth}\"\nuser = \"\"\nsecret = \"secret:01SRC\"\n"
                ),
            ))
            .expect("listed")
        };
        let token = saved("forgejo-issues", "token");
        assert_eq!(token.auth, "token", "the row says it is a token");
        assert!(offered(&token, "forgejo-actions") && offered(&token, "jenkins"));
        assert!(offered(&token, "elasticsearch"));
        for kind in ["redmine", "puppet", "ssh", "db", "s3"] {
            assert!(!offered(&token, kind), "{kind} takes no token");
        }
        let mut p = profile("forgejo-actions", "");
        assert!(apply(&mut p, &token.auth, &token.user, "secret:01COPY"));
        let c =
            tool_automation::profile::AutomationFields::from_table(&p.kind, &p.fields).credential;
        assert_eq!(
            (c.auth.as_str(), c.secret.as_str()),
            ("token", "secret:01COPY"),
            "a token is saved as a token"
        );

        let key = saved("redmine", "api-key");
        assert_eq!(key.auth, "api-key");
        assert!(offered(&key, "redmine") && offered(&key, "gitlab-ci"));
        assert!(!offered(&key, "forgejo-issues") && !offered(&key, "jenkins"));

        // A broker keeps a kind too: a reused password is one it signs in
        // with, not a user and secret left beside `auth = "none"`.
        let mut p = profile("rabbitmq", "");
        assert!(apply(&mut p, "", "ada", "secret:01COPY"));
        let q = row(&p).expect("listed");
        assert_eq!(q.auth, "password");
        assert!(offered(&q, "ssh") && offered(&token, "nats"));
        // A cluster's token is a token.
        let k8s = row(&profile("k8s", "[container]\ntoken =\"secret:01K8S\"\n")).expect("listed");
        assert!(offered(&k8s, "jenkins") && !offered(&k8s, "db"));

        // A password goes where a password is taken, as before - and not
        // to a kind that signs in with a token only. Reused on a form set
        // to Token it is saved as a password.
        let password = saved("redmine", "password");
        assert_eq!(password.auth, "password");
        assert!(offered(&password, "jenkins") && offered(&password, "ssh"));
        assert!(!offered(&password, "github-actions"));
        let mut p = profile("jenkins", "[automation]\nauth = \"token\"\n");
        assert!(apply(&mut p, &password.auth, "ada", "secret:01COPY"));
        let c =
            tool_automation::profile::AutomationFields::from_table(&p.kind, &p.fields).credential;
        assert_eq!(c.auth, "password");
    }

    /// A sign-in in a hand-written profile's address is not shown on the
    /// credentials page.
    #[test]
    fn an_elasticsearch_rows_host_never_shows_a_sign_in() {
        let r = row(&profile(
            "elasticsearch",
            "[elasticsearch]\nurl = \"https://elastic:changeme@es.example.com:9200\"\n",
        ))
        .expect("listed");
        assert_eq!(r.host, "https://es.example.com:9200");
    }

    #[test]
    fn every_kind_flattens_into_the_same_columns() {
        let db = row(&profile(
            "db",
            r#"[db]
engine = "postgres"
host = "db.example"
port = 5432
user = "app"
password = "secret:01HQ"
"#,
        ))
        .expect("db is listed");
        assert_eq!(db.host, "db.example");
        assert_eq!(db.port, "5432");
        assert_eq!(db.user, "app");
        assert_eq!(db.password, Password::Vault(SecretRef("01HQ".into())));

        let mongo = row(&profile(
            "mongodb",
            r#"[mongodb]
uri = "mongodb://shop:27017/orders"
user = "reader"
password = "{{mongo_pw}}"
"#,
        ))
        .expect("mongodb is listed");
        assert_eq!(
            mongo.host, "mongodb://shop:27017/orders",
            "a URI is what the profile points at, so it is the Host/URL"
        );
        assert_eq!(
            mongo.password,
            Password::Variable("{{mongo_pw}}".into()),
            "a variable names an environment value, so it is not masked"
        );

        let s3 = row(&profile(
            "s3",
            r#"[s3]
endpoint = "https://s3.example"
access_key = "AKIA"
secret_key = "secret:01HR"
"#,
        ))
        .expect("s3 is listed");
        assert_eq!(s3.host, "https://s3.example");
        assert_eq!(s3.user, "AKIA");
        assert_eq!(s3.port, "", "S3 has no port of its own");

        // An API collection has no server, so it is not a credential.
        assert!(row(&profile("api", "")).is_none());
    }

    #[test]
    fn sqlite_shows_its_file_where_a_server_shows_its_host() {
        let r = row(&profile(
            "db",
            r#"[db]
engine = "sqlite"
path = "D:/data/shop.db"
"#,
        ))
        .expect("db is listed");
        assert_eq!(r.host, "D:/data/shop.db");
        assert_eq!(r.port, "", "SQLite has no port");
        assert_eq!(r.password, Password::None);
    }

    #[test]
    fn a_key_auth_host_shows_its_key_and_its_passphrase() {
        let r = row(&profile(
            "ssh",
            r#"[ssh]
host = "build.example"
port = 22
user = "deploy"
auth = "key"
key_path = "~/.ssh/id_ed25519"
key_passphrase = "secret:01HS"
password = ""
"#,
        ))
        .expect("ssh is listed");
        assert_eq!(r.key, "~/.ssh/id_ed25519");
        assert_eq!(
            r.key_secret,
            Password::Vault(SecretRef("01HS".into())),
            "with key auth the passphrase is the secret that opens the key"
        );
        assert_eq!(
            r.password,
            Password::None,
            "a key-auth host has no password of its own"
        );
    }

    /// BUG-0036: Git credentials, container registries, AI providers and
    /// the container, WebDAV and Nexus connections all keep secrets in the
    /// vault, and none of them were on the page.
    #[test]
    fn every_saved_credential_is_listed_not_only_database_style_connections() {
        let mut conns = Vec::new();
        for (kind, table) in [
            (
                "docker",
                "[container]
host = \"10.0.0.5\"
port = 2376
registry_user = \"ci\"
registry_password = \"secret:01DK\"
",
            ),
            (
                "k8s",
                "[container]
context = \"prod\"
token = \"secret:01K8\"
",
            ),
            (
                "webdav",
                "[webdav]
url = \"https://dav.example\"
user = \"me\"
password = \"secret:01WD\"
",
            ),
            (
                "nexus",
                "[nexus]
url = \"https://nexus.example\"
user = \"ci\"
password = \"secret:01NX\"
",
            ),
        ] {
            conns.push(profile(kind, table));
        }
        let git = vec![hs_core::git_hosts::GitCredential {
            name: "Work GitLab".into(),
            kind: hs_core::git_hosts::HostKind::GitLab,
            base_url: "https://gitlab.example".into(),
            username: "ada".into(),
            token: "secret:01GT".into(),
            ..Default::default()
        }];
        let registries = vec![hs_core::settings::Registry {
            name: "Harbour".into(),
            url: "harbour.example:8082".into(),
            user: "robot".into(),
            password: "secret:01RG".into(),
        }];
        let providers = vec![hs_core::settings::AiProvider {
            id: "ai1".into(),
            name: "Work OpenAI".into(),
            api_key: "secret:01AI".into(),
            ..Default::default()
        }];
        let rows = rows_from(&conns, &git, &registries, &providers);
        let find = |kind: &str| {
            rows.iter()
                .find(|r| r.kind == kind)
                .unwrap_or_else(|| panic!("no {kind} row in {rows:#?}"))
        };
        assert_eq!(
            find("docker").password,
            Password::Vault(SecretRef("01DK".into()))
        );
        assert_eq!(find("docker").user, "ci");
        assert_eq!(
            find("k8s").password,
            Password::Vault(SecretRef("01K8".into()))
        );
        assert_eq!(find("webdav").host, "https://dav.example");
        assert_eq!(
            find("nexus").password,
            Password::Vault(SecretRef("01NX".into()))
        );
        let g = find("git");
        assert_eq!((g.name.as_str(), g.user.as_str()), ("Work GitLab", "ada"));
        assert_eq!(g.password, Password::Vault(SecretRef("01GT".into())));
        assert_eq!(find("registry").host, "harbour.example:8082");
        assert_eq!(
            find("ai").password,
            Password::Vault(SecretRef("01AI".into()))
        );
        // Ids stay unique across sources, so reveal and edit find the row.
        let mut ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), rows.len());
    }

    #[test]
    fn nothing_stored_is_not_a_masked_empty_string() {
        assert_eq!(Password::read(""), Password::None);
        assert_eq!(Password::read("   "), Password::None);
        assert_eq!(
            Password::read("{{pw}}"),
            Password::Variable("{{pw}}".into())
        );
        assert_eq!(
            Password::read("hunter2"),
            Password::Plain("hunter2".into()),
            "text in the profile is still masked on the page"
        );
    }
}
