//! "Test Connection" on the Settings → Connections form.
//!
//! The point of the button is to answer "will this work?" before the profile
//! is saved, so the test opens the connection for real with the same driver
//! the tool would use, reports what the server said, and drops it again.
//! Nothing is written: the vault is only read, and a failed test leaves the
//! form exactly as it was.
//!
//! Every kind with a driver is covered (SSH, S3, SQL, Redis, MongoDB,
//! CouchDB); the rest say so rather than pretending to pass.

use hs_core::Services;
use hs_core::connections::ConnectionProfile;
use parking_lot::Mutex;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// What the form shows under the buttons. Each variant carries data, not a
/// sentence — the wording is Fluent's job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Running,
    /// Connected. The detail is what the server said about itself (a
    /// version, a bucket count); it can be empty.
    Ok(String),
    Failed(String),
    /// SSH only: the server answered but its host key has never been
    /// accepted, so there is nothing to authenticate against yet.
    UnknownHostKey(String),
    /// The kind has no driver to test (an API collection, say).
    NotTestable,
    /// Nothing was tried: the profile could not be resolved into a config.
    /// These are our own conditions, not the driver's, so they are named
    /// rather than stringified and the page can word them.
    VaultLocked,
    /// `{{variables}}` the environment does not define, comma-separated.
    MissingVariables(String),
    /// Password authentication with no password stored (SSH).
    NoPassword,
    /// No access key to sign with (S3).
    NoKeys,
    UnknownEngine(String),
}

/// Why nothing was tried, in words; empty for an outcome that is an answer.
pub fn blocked_words(o: &Outcome, i18n: &hs_core::i18n::I18n) -> String {
    match o {
        Outcome::UnknownHostKey(f) => i18n.t_args("conn-test-host-key", &[("fingerprint", f)]),
        Outcome::NotTestable => i18n.t("conn-test-not-testable"),
        Outcome::VaultLocked => i18n.t("conn-test-vault-locked"),
        Outcome::MissingVariables(names) => i18n.t_args("conn-test-missing", &[("names", names)]),
        Outcome::NoPassword => i18n.t("conn-test-no-password"),
        Outcome::NoKeys => i18n.t("conn-test-no-keys"),
        Outcome::UnknownEngine(x) => i18n.t_args("db-unknown-engine", &[("engine", x)]),
        Outcome::Running | Outcome::Ok(_) | Outcome::Failed(_) => String::new(),
    }
}

fn db_error(e: tool_db::profile::ProfileError) -> Outcome {
    use tool_db::profile::ProfileError as E;
    match e {
        E::VaultLocked => Outcome::VaultLocked,
        E::MissingVariables(v) => Outcome::MissingVariables(v.join(", ")),
        E::UnknownEngine(x) => Outcome::UnknownEngine(x),
        E::Secret(s) => Outcome::Failed(s),
    }
}

fn redis_error(e: tool_redis::profile::ProfileError) -> Outcome {
    use tool_redis::profile::ProfileError as E;
    match e {
        E::VaultLocked => Outcome::VaultLocked,
        E::MissingVariables(v) => Outcome::MissingVariables(v.join(", ")),
        other => Outcome::Failed(other.to_string()),
    }
}

fn queue_error(e: tool_queue::profile::ProfileError) -> Outcome {
    use tool_queue::profile::ProfileError as E;
    match e {
        E::VaultLocked => Outcome::VaultLocked,
        E::MissingVariables(v) => Outcome::MissingVariables(v.join(", ")),
        other => Outcome::Failed(other.to_string()),
    }
}

fn automation_error(e: tool_automation::profile::ProfileError) -> Outcome {
    use hs_core::service_auth::AuthError;
    use tool_automation::profile::ProfileError as E;
    match e {
        E::Auth(AuthError::VaultLocked) => Outcome::VaultLocked,
        E::MissingVariables(v) | E::Auth(AuthError::MissingVariables(v)) => {
            Outcome::MissingVariables(v.join(", "))
        }
        other => Outcome::Failed(other.to_string()),
    }
}

fn tracker_error(e: tool_tracker::profile::ProfileError) -> Outcome {
    use hs_core::service_auth::AuthError;
    use tool_tracker::profile::ProfileError as E;
    match e {
        E::Auth(AuthError::VaultLocked) => Outcome::VaultLocked,
        E::MissingVariables(v) | E::Auth(AuthError::MissingVariables(v)) => {
            Outcome::MissingVariables(v.join(", "))
        }
        other => Outcome::Failed(other.to_string()),
    }
}

fn idm_error(e: tool_idm::profile::ProfileError) -> Outcome {
    use hs_core::service_auth::AuthError;
    use tool_idm::profile::ProfileError as E;
    match e {
        E::Auth(AuthError::VaultLocked) => Outcome::VaultLocked,
        E::MissingVariables(v) | E::Auth(AuthError::MissingVariables(v)) => {
            Outcome::MissingVariables(v.join(", "))
        }
        other => Outcome::Failed(other.to_string()),
    }
}

fn analytics_error(e: tool_analytics::profile::ProfileError) -> Outcome {
    use hs_core::service_auth::AuthError;
    use tool_analytics::profile::ProfileError as E;
    match e {
        E::Auth(AuthError::VaultLocked) => Outcome::VaultLocked,
        E::MissingVariables(v) | E::Auth(AuthError::MissingVariables(v)) => {
            Outcome::MissingVariables(v.join(", "))
        }
        other => Outcome::Failed(other.to_string()),
    }
}

fn email_error(e: tool_email::profile::ProfileError) -> Outcome {
    use hs_core::service_auth::AuthError;
    use tool_email::profile::ProfileError as E;
    match e {
        E::Auth(AuthError::VaultLocked) => Outcome::VaultLocked,
        E::MissingVariables(v) | E::Auth(AuthError::MissingVariables(v)) => {
            Outcome::MissingVariables(v.join(", "))
        }
        other => Outcome::Failed(other.to_string()),
    }
}

fn hop_error(e: tool_etl::server::profile::ProfileError) -> Outcome {
    use hs_core::service_auth::AuthError;
    use tool_etl::server::profile::ProfileError as E;
    match e {
        E::Auth(AuthError::VaultLocked) => Outcome::VaultLocked,
        E::MissingVariables(v) | E::Auth(AuthError::MissingVariables(v)) => {
            Outcome::MissingVariables(v.join(", "))
        }
        other => Outcome::Failed(other.to_string()),
    }
}

fn elastic_error(e: hs_core::service_auth::AuthError) -> Outcome {
    use hs_core::service_auth::AuthError as E;
    match e {
        E::VaultLocked => Outcome::VaultLocked,
        E::MissingVariables(v) => Outcome::MissingVariables(v.join(", ")),
        E::Secret(s) => Outcome::Failed(s),
    }
}

fn nosql_error(e: tool_nosql::profile::ProfileError) -> Outcome {
    use tool_nosql::profile::ProfileError as E;
    match e {
        E::VaultLocked => Outcome::VaultLocked,
        E::MissingVariables(v) => Outcome::MissingVariables(v.join(", ")),
        other => Outcome::Failed(other.to_string()),
    }
}

fn s3_error(e: hs_core::objstore::profile::ProfileError) -> Outcome {
    use hs_core::objstore::profile::ProfileError as E;
    match e {
        E::VaultLocked => Outcome::VaultLocked,
        E::NoKeys => Outcome::NoKeys,
        E::Secret(s) => Outcome::Failed(s),
    }
}

fn ssh_error(e: hs_ssh::config::ConfigError) -> Outcome {
    use hs_ssh::config::ConfigError as E;
    match e {
        E::VaultLocked => Outcome::VaultLocked,
        E::NoPassword => Outcome::NoPassword,
        E::Secret(s) => Outcome::Failed(s),
    }
}

/// What a server listed during its test, for the form's pick fields
/// (ui.md: a field the server can fill is a `pick_field`): a Cassandra
/// cluster's keyspaces and datacenters. Empty for every other kind, and
/// until a test has succeeded.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServerLists {
    pub keyspaces: Vec<String>,
    pub datacenters: Vec<String>,
}

/// One test, owned by the settings page so a slow answer lands on the
/// connection it was started for and not on whichever is selected by then.
pub struct Test {
    pub profile_id: String,
    slot: Arc<Mutex<Outcome>>,
    /// The realms an identity server listed (Settings -> Identity fills
    /// its realm pickers from them); empty for every other kind.
    realms: Arc<Mutex<Vec<String>>>,
    /// The keyspaces and datacenters a Cassandra cluster listed.
    lists: Arc<Mutex<ServerLists>>,
    /// Aborts the spawned connect (the runtime's task handle, kept behind a
    /// closure so this crate need not name the runtime's types).
    abort: Option<Box<dyn FnOnce() + Send>>,
}

impl Drop for Test {
    /// Closing the form must not leave a connect running (a slow host with
    /// no connect timeout would hold a session until it answered).
    fn drop(&mut self) {
        if let Some(abort) = self.abort.take() {
            abort();
        }
    }
}

impl Test {
    pub fn outcome(&self) -> Outcome {
        self.slot.lock().clone()
    }

    pub fn running(&self) -> bool {
        self.outcome() == Outcome::Running
    }

    pub fn realms(&self) -> Vec<String> {
        self.realms.lock().clone()
    }

    pub fn server_lists(&self) -> ServerLists {
        self.lists.lock().clone()
    }
}

/// Whether the button should be offered at all.
pub fn testable(kind: &str) -> bool {
    matches!(
        kind,
        "ssh"
            | "s3"
            | "webdav"
            | "nexus"
            | "db"
            | "redis"
            | "valkey"
            | "mongodb"
            | "couchdb"
            | "qdrant"
            | "cassandra"
            | "dynamodb"
            | "elasticsearch"
            | "docker"
            | "podman"
            | "wincontainer"
            | "k8s"
            | "rabbitmq"
            | "kafka"
            | "redis-streams"
            | "nats"
            | "mqtt"
            | "jenkins"
            | "teamcity"
            | "github-actions"
            | "gitlab-ci"
            | "forgejo-actions"
            | "awx"
            | "puppet"
            | "jira"
            | "redmine"
            | "github-issues"
            | "gitlab-issues"
            | "forgejo-issues"
            | "confluence"
            | "keycloak"
            | "ldap"
            | "active-directory"
            | "metabase"
            | "tableau"
            | "sasviya"
            | "superset"
            | "powerbi"
            | "grafana"
            | "mailpit"
            | "mailcatcher"
            | "mailhog"
            | "smtp4dev"
            | "inbucket"
            | "hop-server"
    )
}

type Probe = Pin<Box<dyn Future<Output = Outcome> + Send>>;

/// Start a test. Everything that needs `&Services` — the environment
/// substitution and the vault lookup — happens here on the UI thread, which
/// is cheap; only the connect goes to the runtime.
pub fn start(s: &Services, profile: &ConnectionProfile) -> Test {
    start_timed(s, profile).0
}

/// How long the answer took: zero until it is there, or when nothing was
/// asked.
pub type Took = Arc<Mutex<Duration>>;

/// [`start`], with the time the server takes to answer.
pub fn start_timed(s: &Services, profile: &ConnectionProfile) -> (Test, Took) {
    let slot = Arc::new(Mutex::new(Outcome::Running));
    let realms = Arc::new(Mutex::new(Vec::new()));
    let lists = Arc::new(Mutex::new(ServerLists::default()));
    let took = Took::default();
    let timed = took.clone();
    let mut test = Test {
        profile_id: profile.id.clone(),
        slot: slot.clone(),
        realms: realms.clone(),
        lists: lists.clone(),
        abort: None,
    };
    match probe(s, profile, realms, lists) {
        Ok(fut) => {
            let waker = s.runtime.waker();
            let handle = s.runtime.spawn(async move {
                let started = Instant::now();
                let outcome = fut.await;
                *took.lock() = started.elapsed();
                *slot.lock() = outcome;
                waker.request_repaint();
            });
            let abort = handle.abort_handle();
            test.abort = Some(Box::new(move || abort.abort()));
        }
        // Nothing to await: a resolution failure is already the answer.
        Err(outcome) => *slot.lock() = outcome,
    }
    (test, timed)
}

fn probe(
    s: &Services,
    profile: &ConnectionProfile,
    realms: Arc<Mutex<Vec<String>>>,
    lists: Arc<Mutex<ServerLists>>,
) -> Result<Probe, Outcome> {
    let read_only = profile.read_only;
    let lookup = {
        let envs = s.environments.read().clone();
        let env = profile.environment.clone();
        move |v: &str| envs.substitute(v, env.as_deref(), &[])
    };
    let secrets = s.secrets.as_ref();
    let fields = &profile.fields;
    match profile.kind.as_str() {
        "db" => {
            let cfg = tool_db::profile::DbFields::from_table(fields)
                .resolve(read_only, secrets, &lookup)
                .map_err(db_error)?;
            Ok(Box::pin(async move {
                match tool_db::driver::connect(&cfg).await {
                    Ok(session) => Outcome::Ok(session.server_info().version.clone()),
                    Err(e) => Outcome::Failed(e.to_string()),
                }
            }))
        }
        "redis" | "valkey" => {
            let cfg = tool_redis::profile::RedisFields::from_table(fields)
                .resolve(read_only, secrets, &lookup)
                .map_err(redis_error)?;
            Ok(Box::pin(async move {
                match tool_redis::client::Session::connect(&cfg).await {
                    Ok(session) => {
                        let i = session.server_info();
                        Outcome::Ok(match (i.flavour.as_str(), i.version.as_str()) {
                            ("", "") => String::new(),
                            ("", v) => v.to_string(),
                            (f, "") => f.to_string(),
                            (f, v) => format!("{f} {v}"),
                        })
                    }
                    Err(e) => Outcome::Failed(e.to_string()),
                }
            }))
        }
        kind if hs_core::connections::is_automation_kind(kind) => {
            let cfg = tool_automation::profile::AutomationFields::from_table(kind, fields)
                .resolve(kind, read_only, secrets, &lookup)
                .map_err(automation_error)?;
            Ok(Box::pin(async move {
                match tool_automation::driver::connect(&cfg).await {
                    Ok(d) => {
                        let i = d.info();
                        Outcome::Ok(format!("{} {}", i.product, i.version).trim().to_string())
                    }
                    Err(e) => Outcome::Failed(e),
                }
            }))
        }
        kind if hs_core::connections::is_tracker_kind(kind) => {
            let cfg = tool_tracker::profile::TrackerFields::from_table(kind, fields)
                .resolve(kind, read_only, secrets, &lookup)
                .map_err(tracker_error)?;
            Ok(Box::pin(async move {
                match tool_tracker::driver::connect(&cfg).await {
                    Ok(d) => {
                        let i = d.info();
                        Outcome::Ok(format!("{} {}", i.product, i.version).trim().to_string())
                    }
                    Err(e) => Outcome::Failed(e),
                }
            }))
        }
        kind if hs_core::connections::is_idm_kind(kind) => {
            let cfg = tool_idm::profile::IdmFields::from_table(kind, fields)
                .resolve(kind, secrets, &lookup)
                .map_err(idm_error)?;
            Ok(Box::pin(async move {
                use tool_idm::provider::IdmProvider;
                let provider: Box<dyn IdmProvider> = match cfg {
                    tool_idm::profile::ConnectConfig::Keycloak(k) => {
                        match tool_idm::provider::keycloak::Keycloak::new(k) {
                            Ok(p) => Box::new(p),
                            Err(e) => return Outcome::Failed(e),
                        }
                    }
                    tool_idm::profile::ConnectConfig::Ldap(l) => {
                        match tool_idm::provider::ldap::LdapProvider::new(l) {
                            Ok(p) => Box::new(p),
                            Err(e) => return Outcome::Failed(e),
                        }
                    }
                };
                let info = match provider.connect().await {
                    Ok(i) => i,
                    Err(e) => return Outcome::Failed(e.to_string()),
                };
                if let Ok(list) = provider.realms().await {
                    *realms.lock() = list.into_iter().map(|r| r.name).collect();
                }
                provider.disconnect().await;
                let mut detail = format!("{} {}", info.product, info.version_text)
                    .trim()
                    .to_string();
                if !info.signed_in_as.is_empty() {
                    detail = format!("{detail} · {} ({})", info.signed_in_as, info.auth_realm);
                }
                Outcome::Ok(detail)
            }))
        }
        kind if hs_core::connections::is_analytics_kind(kind) => {
            let provider = tool_analytics::provider::open(
                kind,
                &tool_analytics::profile::AnalyticsFields::from_table(kind, fields),
                secrets,
                &lookup,
                tool_analytics::profile::TIMEOUT,
            )
            .map_err(analytics_error)?;
            Ok(Box::pin(async move {
                let info = match provider.connect().await {
                    Ok(i) => i,
                    Err(e) => return Outcome::Failed(e),
                };
                provider.disconnect().await;
                let mut detail = format!("{} {}", info.product, info.version_text)
                    .trim()
                    .to_string();
                if !info.signed_in_as.is_empty() {
                    detail = format!("{detail} · {}", info.signed_in_as);
                }
                Outcome::Ok(detail)
            }))
        }
        kind if hs_core::connections::is_email_kind(kind) => {
            // The profile is resolved here; the client (and its CA file)
            // is built on the runtime, inside the test.
            let cfg = tool_email::profile::EmailFields::from_table(kind, fields)
                .resolve(kind, secrets, &lookup)
                .map_err(email_error)?;
            let i18n = s.i18n.clone();
            Ok(Box::pin(async move {
                match tool_email::provider::test(&cfg).await {
                    Ok(detail) => Outcome::Ok(detail),
                    // A sentence from the locale that names the server,
                    // never the request's URL.
                    Err(e) => Outcome::Failed(e.sentence(
                        &i18n,
                        hs_core::connections::kind_label(&cfg.kind),
                        tool_email::profile::short(&cfg.url),
                    )),
                }
            }))
        }
        kind if hs_core::connections::is_etl_kind(kind) => {
            // Resolved here; the client (and its CA file) is built on the
            // runtime, inside the test (docs/tools/etl.md §4.9.1).
            let cfg = tool_etl::server::profile::HopFields::from_table(fields)
                .resolve(secrets, &lookup)
                .map_err(hop_error)?;
            let i18n = s.i18n.clone();
            Ok(Box::pin(async move {
                let client = match tool_etl::server::client::Client::new(&cfg) {
                    Ok(c) => c,
                    Err(e) => return Outcome::Failed(e),
                };
                match client.test().await {
                    Ok(t) => Outcome::Ok(i18n.t_args(
                        if t.json_api {
                            "conn-hop-test-ok"
                        } else {
                            "conn-hop-test-ok-no-api"
                        },
                        &[
                            ("status", &t.status),
                            ("pipelines", &t.pipelines.to_string()),
                            ("workflows", &t.workflows.to_string()),
                        ],
                    )),
                    Err(e) => Outcome::Failed(e.to_string()),
                }
            }))
        }
        kind if hs_core::connections::is_queue_kind(kind) => {
            let cfg = tool_queue::profile::QueueFields::from_table(kind, fields)
                .resolve(kind, read_only, secrets, &lookup)
                .map_err(queue_error)?;
            Ok(Box::pin(async move {
                match tool_queue::driver::connect(&cfg).await {
                    Ok(d) => {
                        let i = d.info();
                        Outcome::Ok(format!("{} {}", i.product, i.version).trim().to_string())
                    }
                    Err(e) => Outcome::Failed(e),
                }
            }))
        }
        "mongodb" => {
            let cfg = tool_nosql::profile::NoSqlFields::from_table("mongodb", fields)
                .resolve_mongo(read_only, secrets, &lookup)
                .map_err(nosql_error)?;
            Ok(Box::pin(async move {
                match tool_nosql::mongo::MongoStore::connect(&cfg).await {
                    Ok(store) => {
                        use tool_nosql::store::DocStore;
                        Outcome::Ok(store.version().to_string())
                    }
                    Err(e) => Outcome::Failed(e.to_string()),
                }
            }))
        }
        "couchdb" => {
            let cfg = tool_nosql::profile::NoSqlFields::from_table("couchdb", fields)
                .resolve_couch(read_only, secrets, &lookup)
                .map_err(nosql_error)?;
            Ok(Box::pin(async move {
                match tool_nosql::couch::CouchStore::connect(&cfg).await {
                    Ok(store) => {
                        use tool_nosql::store::DocStore;
                        Outcome::Ok(store.version().to_string())
                    }
                    Err(e) => Outcome::Failed(e.to_string()),
                }
            }))
        }
        "s3" => {
            let f = hs_core::objstore::profile::S3Fields::from_table(fields);
            let config = f.config(secrets).map_err(s3_error)?;
            let client = hs_core::objstore::s3::S3Client::new(config)
                .map_err(|e| Outcome::Failed(e.to_string()))?;
            let bucket = f.default_bucket.clone();
            Ok(Box::pin(async move {
                // A profile scoped to one bucket usually cannot list them
                // all, so ask about the bucket it names instead.
                if bucket.is_empty() {
                    match client.list_buckets().await {
                        Ok(b) => Outcome::Ok(b.len().to_string()),
                        Err(e) => Outcome::Failed(e.to_string()),
                    }
                } else {
                    match client.list(&bucket, "", true, None, 1).await {
                        Ok(_) => Outcome::Ok(bucket),
                        Err(e) => Outcome::Failed(e.to_string()),
                    }
                }
            }))
        }
        // The two HTTP object stores: the cheapest thing either can be
        // asked is what containers it has.
        "webdav" => {
            let f = hs_core::objstore::http_profile::WebdavFields::from_table(fields);
            let config = f.config(secrets).map_err(s3_error)?;
            let client = hs_core::objstore::webdav::WebdavClient::new(config)
                .map_err(|e| Outcome::Failed(e.to_string()))?;
            Ok(Box::pin(async move {
                use hs_core::objstore::store::ObjectStore;
                match client.containers().await {
                    Ok(b) => Outcome::Ok(b.len().to_string()),
                    Err(e) => Outcome::Failed(e.to_string()),
                }
            }))
        }
        "nexus" => {
            let f = hs_core::objstore::http_profile::NexusFields::from_table(fields);
            let config = f.config(secrets).map_err(s3_error)?;
            let client = hs_core::objstore::nexus::NexusClient::new(config)
                .map_err(|e| Outcome::Failed(e.to_string()))?;
            Ok(Box::pin(async move {
                use hs_core::objstore::store::ObjectStore;
                match client.containers().await {
                    Ok(b) => Outcome::Ok(b.len().to_string()),
                    Err(e) => Outcome::Failed(e.to_string()),
                }
            }))
        }
        "qdrant" => {
            let cfg = tool_nosql::profile::NoSqlFields::from_table("qdrant", fields)
                .resolve_qdrant(read_only, secrets, &lookup)
                .map_err(nosql_error)?;
            Ok(Box::pin(async move {
                match tool_nosql::qdrant::QdrantStore::connect(&cfg).await {
                    Ok(store) => {
                        use tool_nosql::store::DocStore;
                        Outcome::Ok(store.version().to_string())
                    }
                    Err(e) => Outcome::Failed(e.to_string()),
                }
            }))
        }
        // Cassandra or ScyllaDB: a real CQL query of `system.local` names
        // the product and release, the cluster and the datacenter the
        // session reached. The session (and the TLS configuration, which
        // reads the CA file) is built inside the future, on the runtime.
        // The same session lists the keyspaces and the datacenters for the
        // form's pick fields.
        "cassandra" => {
            let cfg = tool_nosql::profile::NoSqlFields::from_table("cassandra", fields)
                .resolve_cassandra(read_only, secrets, &lookup)
                .map_err(nosql_error)?;
            let i18n = s.i18n.clone();
            Ok(Box::pin(async move {
                use tool_nosql::store::DocStore;
                match tool_nosql::cassandra::CassandraStore::connect(&cfg).await {
                    Ok(mut store) => {
                        *lists.lock() = ServerLists {
                            keyspaces: store.databases().await.unwrap_or_default(),
                            datacenters: store.datacenters(),
                        };
                        Outcome::Ok(store.describe(&i18n))
                    }
                    Err(e) => Outcome::Failed(e.to_string()),
                }
            }))
        }
        // The tables it can list: the service has no version to say.
        "dynamodb" => {
            let cfg = tool_nosql::profile::NoSqlFields::from_table("dynamodb", fields)
                .resolve_dynamo(read_only, secrets, &lookup)
                .map_err(nosql_error)?;
            Ok(Box::pin(async move {
                match tool_nosql::dynamo::DynamoStore::connect(&cfg).await {
                    Ok(_) => Outcome::Ok(cfg.region),
                    Err(e) => Outcome::Failed(e.to_string()),
                }
            }))
        }
        // Elasticsearch or OpenSearch: `GET /` says which, its version and
        // the cluster's name (docs/tools/elk.md §3).
        "elasticsearch" => {
            let cfg = hs_core::elastic::ElasticFields::from_table(fields)
                .resolve(secrets, &lookup)
                .map_err(|e| match e {
                    // The one refusal the form words itself.
                    hs_core::service_auth::AuthError::Secret(why)
                        if why == hs_core::elastic::SIGN_IN_IN_ADDRESS =>
                    {
                        Outcome::Failed(s.t("conn-elastic-url-sign-in"))
                    }
                    other => elastic_error(other),
                })?;
            Ok(Box::pin(async move {
                // Built here, on the runtime: making the client reads the
                // profile's CA file, and one on a share that does not
                // answer must not hold the window.
                let client = match hs_core::elastic::Elastic::new(cfg) {
                    Ok(client) => client,
                    Err(e) => return Outcome::Failed(e),
                };
                match client.info().await {
                    Ok(info) => Outcome::Ok(info.describe()),
                    Err(e) => Outcome::Failed(e),
                }
            }))
        }
        // An engine answers over its own CLI, which is a blocking process
        // call, so it runs on the blocking pool; the button was disabled
        // for every container kind until 2026-10-29 (owner's report).
        "docker" | "podman" | "wincontainer" => {
            // An SSH host's `docker version` runs on that host through the
            // SSH service, as the tab's do (BUG-0070).
            let f = hs_container::profile::ContainerFields::from_table(fields);
            let engine = hs_container::Engine::new(&profile.kind, f);
            let handle = s.runtime.handle();
            Ok(Box::pin(async move {
                match handle
                    .spawn_blocking(move || hs_container::run::probe(&engine))
                    .await
                {
                    Ok(Ok(v)) => Outcome::Ok(v),
                    Ok(Err(e)) => Outcome::Failed(e.to_string()),
                    Err(e) => Outcome::Failed(e.to_string()),
                }
            }))
        }
        "k8s" => {
            let f = hs_container::profile::ContainerFields::from_table(fields);
            Ok(Box::pin(async move {
                match hs_container::k8s::connect(&f).await {
                    Ok(client) => match hs_container::k8s::version(&client).await {
                        Ok(v) => Outcome::Ok(v),
                        Err(e) => Outcome::Failed(e.to_string()),
                    },
                    Err(e) => Outcome::Failed(e.to_string()),
                }
            }))
        }
        "ssh" => {
            let f = hs_ssh::SshFields::from_table(fields);
            let cfg = hs_ssh::config::config_from_fields(&f, secrets).map_err(ssh_error)?;
            let known_hosts = Arc::new(hs_ssh::KnownHosts::load(&s.paths.known_hosts_file()));
            // The settings page is no place to ask about a host key, so the
            // prompt is captured and declined: an unknown key is reported
            // with its fingerprint, and the user accepts it by opening the
            // connection once.
            let seen: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
            let sink_seen = seen.clone();
            let prompt: hs_ssh::PromptSink = Arc::new(move |p: hs_ssh::HostKeyPrompt| {
                *sink_seen.lock() = Some(p.fingerprint.clone());
            });
            Ok(Box::pin(async move {
                match hs_ssh::SshClient::connect(cfg, known_hosts, Some(prompt)).await {
                    Ok(client) => {
                        let host = client.config.host.clone();
                        Outcome::Ok(host)
                    }
                    Err(e) => match seen.lock().clone() {
                        Some(fingerprint) => Outcome::UnknownHostKey(fingerprint),
                        None => Outcome::Failed(e.to_string()),
                    },
                }
            }))
        }
        _ => Err(Outcome::NotTestable),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_kinds_with_a_driver_are_offered_a_test() {
        for k in [
            "ssh",
            "s3",
            "webdav",
            "nexus",
            "db",
            "redis",
            "valkey",
            "mongodb",
            "couchdb",
            "qdrant",
            "cassandra",
            "dynamodb",
            "elasticsearch",
            "docker",
            "podman",
            "wincontainer",
            "k8s",
            "rabbitmq",
            "kafka",
            "redis-streams",
            "nats",
            "mqtt",
            "jenkins",
            "teamcity",
            "github-actions",
            "gitlab-ci",
            "forgejo-actions",
            "awx",
            "puppet",
            "jira",
            "redmine",
            "github-issues",
            "gitlab-issues",
            "forgejo-issues",
            "confluence",
            "metabase",
            "tableau",
            "sasviya",
            "superset",
            "powerbi",
            "grafana",
            "mailpit",
            "mailcatcher",
            "mailhog",
            "smtp4dev",
            "inbucket",
            "hop-server",
        ] {
            assert!(testable(k), "{k}");
        }
        for k in ["api", "browser", "", "sftp"] {
            assert!(!testable(k), "{k}");
        }
    }

    #[test]
    fn our_own_conditions_are_named_not_stringified() {
        // The page can only word these if they arrive as variants; a
        // `format!("{e:?}")` would put "VaultLocked" on screen.
        assert_eq!(
            db_error(tool_db::profile::ProfileError::VaultLocked),
            Outcome::VaultLocked
        );
        assert_eq!(
            redis_error(tool_redis::profile::ProfileError::MissingVariables(vec![
                "db_host".into(),
                "db_port".into()
            ])),
            Outcome::MissingVariables("db_host, db_port".into())
        );
        assert_eq!(
            s3_error(hs_core::objstore::profile::ProfileError::NoKeys),
            Outcome::NoKeys
        );
        assert_eq!(
            ssh_error(hs_ssh::config::ConfigError::NoPassword),
            Outcome::NoPassword
        );
        assert_eq!(
            nosql_error(tool_nosql::profile::ProfileError::UnknownKind("x".into())),
            Outcome::Failed("x is not a document store".into())
        );
        assert_eq!(
            elastic_error(hs_core::service_auth::AuthError::VaultLocked),
            Outcome::VaultLocked
        );
        assert_eq!(
            elastic_error(hs_core::service_auth::AuthError::MissingVariables(vec![
                "es_url".into()
            ])),
            Outcome::MissingVariables("es_url".into())
        );
    }

    /// Starting a test of an Elasticsearch profile touches no file: the
    /// CA file is read where the client is built, in the future the
    /// runtime runs, so a file that cannot be read is that future's
    /// answer and not something the window waited for.
    #[test]
    fn an_elasticsearch_test_reads_its_ca_file_on_the_runtime() {
        let dir = tempfile::tempdir().unwrap();
        let paths = hs_core::paths::DataDir::resolve(Some(&dir.path().join("data"))).unwrap();
        let boot = crate::bootstrap::services(
            paths,
            Arc::new(hs_core::runtime::NoopWaker),
            hs_core::secrets::KdfParams::FAST,
        )
        .unwrap();
        let elastic = |url: &str| {
            let f = hs_core::elastic::ElasticFields {
                url: url.into(),
                ca_file: dir.path().join("none.pem").to_string_lossy().to_string(),
                ..Default::default()
            };
            let mut profile = ConnectionProfile {
                name: "es".into(),
                kind: "elasticsearch".into(),
                ..Default::default()
            };
            f.write_into(&mut profile.fields);
            profile
        };
        let realms = Arc::new(Mutex::new(Vec::new()));
        let lists = Arc::new(Mutex::new(ServerLists::default()));
        let probe_of =
            |url: &str| probe(&boot.services, &elastic(url), realms.clone(), lists.clone());
        let Ok(future) = probe_of("https://127.0.0.1:9200") else {
            panic!("the profile resolves without its CA file being read");
        };
        let handle = boot.services.runtime.spawn(future);
        let outcome = boot.services.runtime.handle().block_on(handle).unwrap();
        assert!(
            matches!(&outcome, Outcome::Failed(e) if e.contains("could not be read")),
            "{outcome:?}"
        );
        // A sign-in in the address is refused before anything is tried,
        // in the form's own words.
        let Err(refused) = probe_of("https://elastic:changeme@127.0.0.1:9200") else {
            panic!("an address with a sign-in is not tested");
        };
        let Outcome::Failed(why) = refused else {
            panic!("{refused:?}");
        };
        assert!(why.starts_with("Put the sign-in"), "{why}");
        assert!(!why.contains("changeme"));
    }

    #[test]
    fn a_test_starts_out_running() {
        let t = Test {
            profile_id: "x".into(),
            slot: Arc::new(Mutex::new(Outcome::Running)),
            realms: Arc::new(Mutex::new(Vec::new())),
            lists: Arc::new(Mutex::new(ServerLists::default())),
            abort: None,
        };
        assert!(t.running());
        assert!(t.realms().is_empty());
        assert_eq!(t.server_lists(), ServerLists::default());
        *t.slot.lock() = Outcome::Ok(String::new());
        assert!(!t.running());
        assert_eq!(t.outcome(), Outcome::Ok(String::new()));
    }
}
