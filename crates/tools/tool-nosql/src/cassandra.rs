//! The Cassandra / ScyllaDB driver of docs/tools/nosql.md (*Cassandra /
//! ScyllaDB*), through the `scylla` crate (ADR-040). FEAT-0172 is the
//! connection: the session (contact points, credentials, the default
//! keyspace, the preferred datacenter, TLS through the workspace's own
//! ring-based configuration), the server's release from `system.local`,
//! and the keyspaces for the tree's first level. Tables, rows, paging and
//! the CQL console come with FEAT-0173 and FEAT-0174; until then the
//! other `DocStore` methods answer that in words.

use std::time::Duration;

use async_trait::async_trait;
use scylla::client::execution_profile::ExecutionProfile;
use scylla::client::session::Session;
use scylla::client::session_builder::SessionBuilder;
use scylla::policies::load_balancing::DefaultPolicy;

use crate::store::{
    BulkSummary, ContainerInfo, ContainerRef, DocStore, Document, Error, FindSummary, IndexInfo,
    PutMode, Query, Result, Scope, StoreKind,
};

/// Everything needed to open a session, with secrets already resolved.
#[derive(Clone, Default)]
pub struct ConnectConfig {
    /// `host:port` each (`[::1]:9042` for IPv6), at least one.
    pub contact_points: Vec<String>,
    pub user: String,
    pub password: Option<String>,
    /// Opened first when set (`USE`); empty opens none.
    pub keyspace: String,
    /// The datacenter the driver prefers; empty takes the first contact
    /// point's.
    pub datacenter: String,
    pub tls: bool,
    pub tls_verify: bool,
    /// A PEM file of extra roots; read when the session is built.
    pub ca_file: String,
    pub read_only: bool,
    pub connect_timeout: Duration,
    /// How long one statement may take before the driver gives up.
    pub request_timeout: Duration,
}

impl std::fmt::Debug for ConnectConfig {
    /// Never prints the password.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConnectConfig")
            .field("contact_points", &self.contact_points)
            .field("user", &self.user)
            .field(
                "password",
                &if self.password.is_some() { "<set>" } else { "" },
            )
            .field("keyspace", &self.keyspace)
            .field("datacenter", &self.datacenter)
            .field("tls", &self.tls)
            .field("tls_verify", &self.tls_verify)
            .field("ca_file", &self.ca_file)
            .field("read_only", &self.read_only)
            .finish_non_exhaustive()
    }
}

/// What FEAT-0172 does not do yet, in words, for every `DocStore` method
/// that FEAT-0173 fills in.
const NOT_YET: &str = "Cassandra tables and rows cannot be browsed in this version yet: the connection, its version and its keyspaces can";

fn not_yet<T>() -> Result<T> {
    Err(Error::msg(NOT_YET))
}

/// Which product answered: Cassandra, or ScyllaDB (which reports a
/// Cassandra-compatible `release_version` and its own version in
/// `system.versions`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Product {
    Cassandra,
    Scylla,
}

pub struct CassandraStore {
    session: Session,
    product: Product,
    /// The product's own version: Cassandra's `release_version`, or
    /// ScyllaDB's from `system.versions`.
    version: String,
    cluster: String,
    /// The datacenter of the node that answered `system.local`.
    datacenter: String,
}

impl CassandraStore {
    pub async fn connect(cfg: &ConnectConfig) -> Result<CassandraStore> {
        if cfg.contact_points.is_empty() {
            return Err(Error::msg(
                "name at least one contact point (a host, or host:port)",
            ));
        }
        // The profile's datacenter only: a remote one is not a fallback
        // it asked for.
        let named = (!cfg.datacenter.is_empty()).then(|| cfg.datacenter.clone());
        let mut handle = execution_profile(named, false, cfg.request_timeout).into_handle();
        let mut builder = SessionBuilder::new()
            .known_nodes(&cfg.contact_points)
            .connection_timeout(cfg.connect_timeout)
            .default_execution_profile_handle(handle.clone());
        if !cfg.user.is_empty() {
            builder = builder.user(cfg.user.clone(), cfg.password.clone().unwrap_or_default());
        }
        if !cfg.keyspace.is_empty() {
            // As CQL reads an unquoted name: `Shop` is `shop`.
            builder = builder.use_keyspace(cfg.keyspace.clone(), false);
        }
        if cfg.tls {
            // The workspace's own rustls configuration, with the ring
            // provider named explicitly: no process-default provider is
            // asked for, so a second one compiled in cannot panic here
            // (GOTCHAS, the ring / aws-lc double provider).
            let tls =
                hs_core::tls::client_config(cfg.tls_verify, &cfg.ca_file).map_err(Error::msg)?;
            builder = builder.tls_context(Some(tls));
        }
        let session = builder
            .build()
            .await
            .map_err(|e| Error::msg(format!("the session could not be opened: {e}")))?;
        if !cfg.datacenter.is_empty() {
            check_datacenter(&session, &cfg.datacenter)?;
        }
        let local = session
            .query_unpaged(
                "SELECT release_version, cluster_name, data_center FROM system.local",
                (),
            )
            .await
            .map_err(|e| {
                Error::msg(format!(
                    "system.local could not be read: {e}{}",
                    unreachable_hint(&session, &cfg.contact_points)
                ))
            })?;
        let rows = local
            .into_rows_result()
            .map_err(|e| Error::msg(format!("system.local could not be read: {e}")))?;
        let (release, cluster, datacenter) = rows
            .maybe_first_row::<(Option<String>, Option<String>, Option<String>)>()
            .map_err(|e| Error::msg(format!("system.local could not be read: {e}")))?
            .ok_or_else(|| Error::msg("system.local returned no row"))?;
        // No datacenter named: the one of the node that answered (a
        // contact point) becomes the local one, with the others as a
        // fallback, since none was asked to be left out.
        if cfg.datacenter.is_empty()
            && let Some(dc) = datacenter.clone().filter(|d| !d.is_empty())
        {
            handle.map_to_another_profile(execution_profile(Some(dc), true, cfg.request_timeout));
        }
        let (product, version) = match scylla_version(&session).await {
            Some(v) => (Product::Scylla, v),
            None => (Product::Cassandra, release.unwrap_or_default()),
        };
        Ok(CassandraStore {
            session,
            product,
            version,
            cluster: cluster.unwrap_or_default(),
            datacenter: datacenter.unwrap_or_default(),
        })
    }

    pub fn product(&self) -> &Product {
        &self.product
    }

    pub fn cluster(&self) -> &str {
        &self.cluster
    }

    pub fn datacenter(&self) -> &str {
        &self.datacenter
    }

    /// The product's name, as Test Connection says it.
    pub fn product_name(&self) -> &'static str {
        match self.product {
            Product::Cassandra => "Cassandra",
            Product::Scylla => "ScyllaDB",
        }
    }

    /// What Test Connection shows after "Connected.": the product and its
    /// release, the cluster and the datacenter (`Cassandra 5.0.9 ·
    /// hs-bench · dc1`), worded by Fluent as the other kinds' details read.
    pub fn describe(&self, i18n: &hs_core::i18n::I18n) -> String {
        detail_line(
            i18n,
            self.product_name(),
            &self.version,
            &self.cluster,
            &self.datacenter,
        )
    }

    /// The datacenters the cluster reported (the driver reads them from
    /// `system.local` and `system.peers` when the session opens), for the
    /// form's Datacenter picker. No round trip.
    pub fn datacenters(&self) -> Vec<String> {
        datacenter_list(
            self.session
                .get_cluster_state()
                .get_nodes_info()
                .iter()
                .map(|n| n.datacenter.clone()),
        )
    }
}

/// The session's execution profile: token-aware, preferring `datacenter`
/// when there is one, with the request timeout.
fn execution_profile(
    datacenter: Option<String>,
    failover: bool,
    request_timeout: Duration,
) -> ExecutionProfile {
    let mut policy = DefaultPolicy::builder().token_aware(true);
    if let Some(dc) = datacenter {
        policy = policy.prefer_datacenter(dc).permit_dc_failover(failover);
    }
    ExecutionProfile::builder()
        .load_balancing_policy(policy.build())
        .request_timeout(Some(request_timeout))
        .build()
}

/// A preferred datacenter the cluster does not have leaves the driver no
/// node to send to, and every query would then fail with the driver's
/// "empty plan". Refused here, naming both, before anything is asked.
fn check_datacenter(session: &Session, wanted: &str) -> Result<()> {
    let known = datacenter_list(
        session
            .get_cluster_state()
            .get_nodes_info()
            .iter()
            .map(|n| n.datacenter.clone()),
    );
    datacenter_known(wanted, &known)
}

/// The nodes' datacenters, each once, by name; a node with none is left
/// out.
fn datacenter_list(nodes: impl IntoIterator<Item = Option<String>>) -> Vec<String> {
    let mut known: Vec<String> = nodes
        .into_iter()
        .flatten()
        .filter(|d| !d.is_empty())
        .collect();
    known.sort();
    known.dedup();
    known
}

/// Test Connection's line from its parts, through Fluent.
fn detail_line(
    i18n: &hs_core::i18n::I18n,
    product: &str,
    version: &str,
    cluster: &str,
    datacenter: &str,
) -> String {
    i18n.t_args(
        "conn-test-cassandra",
        &[
            ("product", product),
            ("version", version),
            ("cluster", cluster),
            ("datacenter", datacenter),
        ],
    )
}

/// `wanted` among the datacenters the cluster reported; a cluster that
/// reported none is let through, as the driver does.
fn datacenter_known(wanted: &str, known: &[String]) -> Result<()> {
    if known.is_empty() || known.iter().any(|d| d == wanted) {
        return Ok(());
    }
    Err(Error::msg(format!(
        "the cluster has no datacenter named {wanted}; it has {}",
        known.join(", ")
    )))
}

/// The driver talks to each node at the address the node advertises
/// (`broadcast_rpc_address`), not at the contact point it was found
/// through. A node in a container advertises its container address, which
/// the machine outside may not reach: the session opens (the contact
/// point answered) and then every query fails with "no connections in the
/// pool". When the advertised addresses are not the contact points, the
/// sentence names them.
fn unreachable_hint(session: &Session, contact_points: &[String]) -> String {
    let advertised: Vec<String> = session
        .get_cluster_state()
        .get_nodes_info()
        .iter()
        .map(|n| n.address.to_string())
        .collect();
    advertised_hint(&advertised, contact_points)
}

fn advertised_hint(advertised: &[String], contact_points: &[String]) -> String {
    if advertised.is_empty() || advertised.iter().all(|a| contact_points.contains(a)) {
        return String::new();
    }
    format!(
        ". The cluster advertises its nodes at {}; this machine has to reach those addresses (the server's broadcast_rpc_address)",
        advertised.join(", ")
    )
}

/// ScyllaDB keeps its own version in `system.versions`, a table
/// Cassandra does not have: a refusal there means Cassandra.
async fn scylla_version(session: &Session) -> Option<String> {
    let result = session
        .query_unpaged(
            "SELECT version FROM system.versions WHERE key = 'local'",
            (),
        )
        .await
        .ok()?;
    let rows = result.into_rows_result().ok()?;
    let (version,) = rows.maybe_first_row::<(Option<String>,)>().ok()??;
    version.filter(|v| !v.is_empty())
}

/// The keyspaces, the user's by name and then the `system*` ones, so the
/// tree leads with what was made here (nosql.md: "the `system*` ones
/// after the user's").
pub fn order_keyspaces(mut names: Vec<String>) -> Vec<String> {
    names.sort_by(|a, b| {
        (a.starts_with("system"), a.as_str()).cmp(&(b.starts_with("system"), b.as_str()))
    });
    names.dedup();
    names
}

#[async_trait]
impl DocStore for CassandraStore {
    fn kind(&self) -> StoreKind {
        StoreKind::Cassandra
    }

    fn version(&self) -> &str {
        &self.version
    }

    async fn databases(&mut self) -> Result<Vec<String>> {
        let result = self
            .session
            .query_unpaged("SELECT keyspace_name FROM system_schema.keyspaces", ())
            .await
            .map_err(|e| Error::msg(format!("the keyspaces could not be listed: {e}")))?;
        let rows = result
            .into_rows_result()
            .map_err(|e| Error::msg(format!("the keyspaces could not be listed: {e}")))?;
        let names = rows
            .rows::<(String,)>()
            .map_err(|e| Error::msg(format!("the keyspaces could not be listed: {e}")))?
            .map(|r| r.map(|(name,)| name))
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|e| Error::msg(format!("the keyspaces could not be listed: {e}")))?;
        Ok(order_keyspaces(names))
    }

    async fn containers(&mut self, _scope: &Scope) -> Result<Vec<ContainerInfo>> {
        not_yet()
    }

    async fn find(
        &mut self,
        _c: &ContainerRef,
        _q: &Query,
    ) -> Result<(Vec<Document>, FindSummary)> {
        not_yet()
    }

    async fn count(&mut self, _c: &ContainerRef, _filter: &str) -> Result<u64> {
        not_yet()
    }

    async fn put(
        &mut self,
        _c: &ContainerRef,
        _doc: &Document,
        _mode: PutMode,
    ) -> Result<Document> {
        not_yet()
    }

    async fn delete(&mut self, _c: &ContainerRef, _doc: &Document) -> Result<()> {
        not_yet()
    }

    async fn delete_many(
        &mut self,
        _c: &ContainerRef,
        _filter: &str,
        _dry_run: bool,
    ) -> Result<BulkSummary> {
        not_yet()
    }

    async fn indexes(&mut self, _c: &ContainerRef) -> Result<Vec<IndexInfo>> {
        not_yet()
    }
}

/// The session's TLS context from the workspace's configuration, for the
/// test below and nothing else: `connect` hands the configuration to the
/// builder the same way.
#[cfg(test)]
fn tls_context(verify: bool) -> std::result::Result<scylla::client::session::TlsContext, String> {
    let config = hs_core::tls::client_config(verify, "")?;
    Ok(config.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_debug_form_never_prints_the_password() {
        let cfg = ConnectConfig {
            contact_points: vec!["cass:9042".into()],
            user: "dev".into(),
            password: Some("pw-7c1e44a0".into()),
            ..Default::default()
        };
        let shown = format!("{cfg:?}");
        assert!(!shown.contains("pw-7c1e44a0"), "{shown}");
        assert!(shown.contains("<set>"), "{shown}");
        assert!(shown.contains("cass:9042"), "{shown}");
    }

    /// The double-provider panic (GOTCHAS) is a runtime one: building the
    /// driver's TLS context from the workspace's configuration, both ways,
    /// must neither panic nor ask for a process-default provider.
    #[test]
    fn the_drivers_tls_context_builds_from_the_workspace_config() {
        assert!(tls_context(true).is_ok());
        assert!(tls_context(false).is_ok());
    }

    #[test]
    fn the_users_keyspaces_come_before_the_system_ones() {
        let ordered = order_keyspaces(
            [
                "system_schema",
                "shop",
                "system",
                "audit",
                "system_auth",
                "hstest",
            ]
            .map(String::from)
            .to_vec(),
        );
        assert_eq!(
            ordered,
            [
                "audit",
                "hstest",
                "shop",
                "system",
                "system_auth",
                "system_schema"
            ]
        );
    }

    #[test]
    fn a_datacenter_the_cluster_lacks_is_refused_naming_both() {
        let known = vec!["dc1".to_string(), "dc2".to_string()];
        assert!(datacenter_known("dc1", &known).is_ok());
        let e = datacenter_known("eu-west", &known).unwrap_err();
        assert!(e.message.contains("eu-west"), "{}", e.message);
        assert!(e.message.contains("dc1, dc2"), "{}", e.message);
        assert!(datacenter_known("dc9", &[]).is_ok());
    }

    /// Test Connection names the product before its release, as the
    /// Elasticsearch line does (`Elasticsearch 8.15.3 · docker-cluster`).
    #[test]
    fn test_connection_names_the_product() {
        let en = hs_core::i18n::I18n::load("en");
        assert_eq!(
            detail_line(&en, "Cassandra", "5.0.9", "hs-bench", "dc1"),
            "Cassandra 5.0.9 · hs-bench · dc1"
        );
        assert_eq!(
            detail_line(&en, "ScyllaDB", "2025.1.0", "prod", "eu-west"),
            "ScyllaDB 2025.1.0 · prod · eu-west"
        );
        let connected = en.t_args(
            "conn-test-ok-detail",
            &[(
                "detail",
                &detail_line(&en, "Cassandra", "5.0.9", "hs-bench", "dc1"),
            )],
        );
        assert_eq!(connected, "Connected. Cassandra 5.0.9 · hs-bench · dc1");
    }

    /// The form's Datacenter picker: each datacenter once, by name.
    #[test]
    fn the_datacenter_list_names_each_once() {
        assert_eq!(
            datacenter_list([
                Some("dc2".to_string()),
                Some("dc1".to_string()),
                None,
                Some("dc2".to_string()),
                Some(String::new()),
            ]),
            ["dc1", "dc2"]
        );
        assert!(datacenter_list([None]).is_empty());
    }

    #[test]
    fn a_node_advertised_at_another_address_is_named() {
        let points = vec!["127.0.0.1:9042".to_string()];
        let hint = advertised_hint(&["172.19.0.9:9042".to_string()], &points);
        assert!(hint.contains("172.19.0.9:9042"), "{hint}");
        assert!(hint.contains("broadcast_rpc_address"), "{hint}");
        assert_eq!(advertised_hint(&points, &points), "");
        assert_eq!(advertised_hint(&[], &points), "");
    }

    #[test]
    fn the_methods_not_built_yet_say_so_in_words() {
        // No server is needed to see the sentence: it is the constant.
        let e: Result<u64> = not_yet();
        let e = e.unwrap_err();
        assert!(e.message.contains("cannot be browsed"), "{}", e.message);
        assert!(e.code.is_none());
    }
}
