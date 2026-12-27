//! The Cassandra / ScyllaDB driver of docs/tools/nosql.md (*Cassandra /
//! ScyllaDB*), through the `scylla` crate (ADR-040). The connection
//! (FEAT-0172): contact points, credentials, the default keyspace, the
//! preferred datacenter, TLS through the workspace's own ring-based
//! configuration, the server's release from `system.local`. The data
//! (FEAT-0173): keyspaces, tables and views from the session's schema
//! metadata, rows a page at a time by the driver's paging state, each row
//! a document ([`value`]), and writes as statements ([`cql`]) that the
//! tab reviews before they run.

pub mod console;
pub mod cql;
pub mod value;

use std::collections::HashMap;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use scylla::client::execution_profile::ExecutionProfile;
use scylla::client::session::Session;
use scylla::client::session_builder::SessionBuilder;
use scylla::cluster::ClusterState;
use scylla::frame::response::result::ColumnType;
use scylla::policies::load_balancing::DefaultPolicy;
use scylla::response::{PagingState, PagingStateResponse};
use scylla::statement::Statement;
use scylla::value::Row;
use serde_json::{Map, Value};

use crate::store::{
    BulkSummary, ContainerInfo, ContainerKind, ContainerRef, DocStore, Document, Error,
    FindSummary, IndexInfo, KeyColumns, PutMode, Query, Result, Scope, StoreKind,
};
use cql::TableShape;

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
    /// Address Translation: a node advertised at the address on the left
    /// is reached at the `host:port` on the right, resolved when the
    /// session opens (FEAT-0175).
    pub translations: Vec<(std::net::SocketAddr, String)>,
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
            .field("translations", &self.translations)
            .field("read_only", &self.read_only)
            .finish_non_exhaustive()
    }
}

/// The most rows one page may ask for; the page size is an `i32` to the
/// driver.
pub const MAX_PAGE: i64 = 10_000;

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
    /// A read-only profile: every reviewed write is refused here too, not
    /// only by the tab's guard.
    read_only: bool,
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
        // Address Translation: the reachable names resolved now, on the
        // runtime, as the session opens.
        let map = resolve_translations(&cfg.translations).await?;
        if !map.is_empty() {
            builder = builder.address_translator(std::sync::Arc::new(Translations(map.clone())));
        }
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
                    unreachable_hint(&session, &cfg.contact_points, &map)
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
            read_only: cfg.read_only,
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

    /// A table's (or view's) shape from the session's schema metadata,
    /// read again once when it is not there - made after the session
    /// opened.
    pub async fn shape(&self, c: &ContainerRef) -> Result<TableShape> {
        if let Some(s) = shape_from(&self.session.get_cluster_state(), c) {
            return Ok(s);
        }
        self.refresh().await?;
        shape_from(&self.session.get_cluster_state(), c).ok_or_else(|| {
            Error::msg(format!(
                "{} has no table or view named {}",
                c.database, c.name
            ))
        })
    }

    async fn refresh(&self) -> Result<()> {
        self.session
            .refresh_metadata()
            .await
            .map_err(|e| Error::msg(format!("the schema could not be read: {e}")))
    }

    async fn rows_of(
        &self,
        statement: &str,
        values: (&str, &str),
    ) -> Result<scylla::response::query_result::QueryRowsResult> {
        self.session
            .query_unpaged(statement, values)
            .await
            .map_err(server)?
            .into_rows_result()
            .map_err(server)
    }
}

/// A driver error as the sentence the pane shows: the server's own words,
/// which say why (a filter that needs `ALLOW FILTERING`, a role without
/// `MODIFY`).
fn server(e: impl std::fmt::Display) -> Error {
    Error::msg(server_sentence(&e.to_string()))
}

/// The server's own sentence out of the driver's framing: "Database
/// returned an error: The query is syntactically correct but invalid,
/// Error message: Cannot execute this query …" reads "Cannot execute this
/// query …". Text without that framing (a connection's failure) is kept.
pub fn server_sentence(text: &str) -> String {
    const MARK: &str = "Error message: ";
    match text.find(MARK) {
        Some(i) => text[i + MARK.len()..].trim().to_string(),
        None => text.to_string(),
    }
}

/// The shape of `c` in the schema metadata, a table or a view.
fn shape_from(state: &ClusterState, c: &ContainerRef) -> Option<TableShape> {
    let ks = state.get_keyspace(&c.database)?;
    let (table, view) = match ks.tables.get(&c.name) {
        Some(t) => (t, false),
        None => (&ks.views.get(&c.name)?.view_metadata, true),
    };
    let keys: Vec<&String> = table
        .partition_key
        .iter()
        .chain(table.clustering_key.iter())
        .collect();
    let mut columns: Vec<(String, ColumnType<'static>)> = keys
        .iter()
        .filter_map(|k| {
            table
                .columns
                .get(*k)
                .map(|col| ((*k).clone(), col.typ.clone()))
        })
        .collect();
    let mut rest: Vec<(String, ColumnType<'static>)> = table
        .columns
        .iter()
        .filter(|(n, _)| !keys.contains(n))
        .map(|(n, col)| (n.clone(), col.typ.clone()))
        .collect();
    rest.sort_by(|a, b| a.0.cmp(&b.0));
    columns.extend(rest);
    Some(TableShape {
        keyspace: c.database.clone(),
        table: c.name.clone(),
        partition_key: table.partition_key.clone(),
        clustering_key: table.clustering_key.clone(),
        columns,
        view,
    })
}

/// A page's rows as documents, with the column names in the server's
/// order. A row's id is its key when the table is known, else its number.
fn documents(
    rows: &scylla::response::query_result::QueryRowsResult,
    shape: Option<&TableShape>,
) -> Result<(Vec<Document>, Vec<String>)> {
    let names: Vec<String> = rows
        .column_specs()
        .iter()
        .map(|spec| spec.name().to_string())
        .collect();
    let mut docs = Vec::new();
    for (i, row) in rows.rows::<Row>().map_err(server)?.enumerate() {
        let row = row.map_err(server)?;
        let map: Map<String, Value> = names
            .iter()
            .zip(row.columns.iter())
            .map(|(n, v)| (n.clone(), value::to_json(v.as_ref())))
            .collect();
        let id = match shape {
            Some(s) => key_id(s, &map),
            None => (i + 1).to_string(),
        };
        docs.push(Document::new(Value::Object(map), id, None));
    }
    Ok((docs, names))
}

/// The state the next page starts from, when there is one.
fn next_state(next: PagingStateResponse) -> Option<Vec<u8>> {
    match next {
        PagingStateResponse::HasMorePages { state } => state.as_bytes_slice().map(|b| b.to_vec()),
        PagingStateResponse::NoMorePages => None,
    }
}

/// A row's id: its key values, in key order, `42 · 2026-12-01T… · 6f1c…`.
pub fn key_id(shape: &TableShape, row: &Map<String, Value>) -> String {
    shape
        .keys()
        .map(|k| row.get(k).map(value::display).unwrap_or_default())
        .collect::<Vec<_>>()
        .join(" · ")
}

/// The primary key as the Indexes view names it:
/// `((customer_id), placed_at DESC, order_id ASC)`.
pub fn primary_key_text(partition: &[String], clustering: &[(String, String)]) -> String {
    let mut out = format!("(({})", partition.join(", "));
    for (name, order) in clustering {
        out.push_str(&format!(", {name} {}", order.to_ascii_uppercase()));
    }
    out.push(')');
    out
}

/// A document's JSON as the object the statements read.
fn object(doc: &Document) -> Result<&Map<String, Value>> {
    doc.json
        .as_object()
        .ok_or_else(|| Error::msg("a row must be a JSON object"))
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
fn unreachable_hint(
    session: &Session,
    contact_points: &[String],
    map: &HashMap<std::net::SocketAddr, std::net::SocketAddr>,
) -> String {
    // A translated node's address is the one it is reached at; the map
    // gives back what it advertised.
    let nodes: Vec<(String, Option<String>)> = session
        .get_cluster_state()
        .get_nodes_info()
        .iter()
        .map(|n| {
            // The cluster state may keep a node at the address it
            // advertised or at the one it was translated to: either way
            // both are named.
            let at = std::net::SocketAddr::new(n.address.ip(), n.address.port());
            if let Some(reached) = map.get(&at) {
                return (at.to_string(), Some(reached.to_string()));
            }
            match map.iter().find(|(_, reached)| **reached == at) {
                Some((adv, reached)) => (adv.to_string(), Some(reached.to_string())),
                None => (at.to_string(), None),
            }
        })
        .collect();
    advertised_hint(&nodes, contact_points)
}

/// The words that name the advertised addresses, which Add a Translation
/// reads back ([`advertised_addresses`]).
const ADVERTISES: &str = "The cluster advertises its nodes at ";
const REACHED: &str = " (reached at ";

/// Each node as advertised, and where it was reached when a translation
/// moved it; said when one is not a contact point.
fn advertised_hint(nodes: &[(String, Option<String>)], contact_points: &[String]) -> String {
    let reached = |(a, r): &(String, Option<String>)| r.clone().unwrap_or_else(|| a.clone());
    if nodes.is_empty() || nodes.iter().all(|n| contact_points.contains(&reached(n))) {
        return String::new();
    }
    let list: Vec<String> = nodes
        .iter()
        .map(|(a, r)| match r {
            Some(r) => format!("{a}{REACHED}{r})"),
            None => a.clone(),
        })
        .collect();
    format!(
        ". {ADVERTISES}{}; this machine has to reach those addresses (the server's broadcast_rpc_address, or an Address Translation in the connection)",
        list.join(", ")
    )
}

/// The advertised addresses a connect error names, for Add a Translation:
/// empty when it names none.
pub fn advertised_addresses(message: &str) -> Vec<String> {
    let Some(i) = message.find(ADVERTISES) else {
        return Vec::new();
    };
    let rest = &message[i + ADVERTISES.len()..];
    let list = rest.split(';').next().unwrap_or("");
    list.split(", ")
        .map(|a| a.split(REACHED).next().unwrap_or(a).trim().to_string())
        .filter(|a| a.parse::<std::net::SocketAddr>().is_ok())
        .collect()
}

/// Address Translation as the driver takes it: a node whose advertised
/// address is in the map is reached at its value; any other is reached as
/// it advertises (the driver's own map would refuse it).
#[derive(Debug)]
struct Translations(HashMap<std::net::SocketAddr, std::net::SocketAddr>);

#[async_trait]
impl scylla::policies::address_translator::AddressTranslator for Translations {
    async fn translate_address(
        &self,
        peer: &scylla::policies::address_translator::UntranslatedPeer,
    ) -> std::result::Result<std::net::SocketAddr, scylla::errors::TranslationError> {
        Ok(translate(&self.0, peer.untranslated_address()))
    }
}

fn translate(
    map: &HashMap<std::net::SocketAddr, std::net::SocketAddr>,
    advertised: std::net::SocketAddr,
) -> std::net::SocketAddr {
    map.get(&advertised).copied().unwrap_or(advertised)
}

/// The reachable side of each row resolved (an IPv4 address first, where
/// a name has both: `localhost` must not become `::1` on a machine that
/// forwards only 127.0.0.1).
async fn resolve_translations(
    rows: &[(std::net::SocketAddr, String)],
) -> Result<HashMap<std::net::SocketAddr, std::net::SocketAddr>> {
    let mut map = HashMap::with_capacity(rows.len());
    for (adv, reach) in rows {
        let found: Vec<std::net::SocketAddr> = tokio::net::lookup_host(reach.as_str())
            .await
            .map_err(|e| {
                Error::msg(format!(
                    "the reachable address {reach} could not be resolved: {e}"
                ))
            })?
            .collect();
        let pick = found
            .iter()
            .find(|a| a.is_ipv4())
            .or_else(|| found.first())
            .copied()
            .ok_or_else(|| {
                Error::msg(format!("the reachable address {reach} resolves to nothing"))
            })?;
        map.insert(*adv, pick);
    }
    Ok(map)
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

/// Cassandra's own keyspaces: `system` and `system_…` (`system_auth`,
/// `system_schema`, …). A user's `systems` is not one of them.
pub fn is_system_keyspace(name: &str) -> bool {
    name == "system" || name.starts_with("system_")
}

/// The keyspaces, the user's by name and then the `system*` ones, so the
/// tree leads with what was made here (nosql.md: "the `system*` ones
/// after the user's").
pub fn order_keyspaces(mut names: Vec<String>) -> Vec<String> {
    names.sort_by(|a, b| {
        (is_system_keyspace(a), a.as_str()).cmp(&(is_system_keyspace(b), b.as_str()))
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

    async fn containers(&mut self, scope: &Scope) -> Result<Vec<ContainerInfo>> {
        let state = match self.session.get_cluster_state() {
            st if st.get_keyspace(&scope.database).is_some() => st,
            _ => {
                self.refresh().await?;
                self.session.get_cluster_state()
            }
        };
        let ks = state
            .get_keyspace(&scope.database)
            .ok_or_else(|| Error::msg(format!("there is no keyspace named {}", scope.database)))?;
        let keys = |t: &scylla::cluster::metadata::Table| {
            Some(KeyColumns {
                partition: t.partition_key.clone(),
                clustering: t.clustering_key.clone(),
            })
        };
        let mut out: Vec<ContainerInfo> = ks
            .tables
            .iter()
            .map(|(name, t)| ContainerInfo {
                name: name.clone(),
                kind: ContainerKind::Table,
                count: None,
                size_bytes: None,
                keys: keys(t),
            })
            .chain(ks.views.iter().map(|(name, v)| ContainerInfo {
                name: name.clone(),
                kind: ContainerKind::View,
                count: None,
                size_bytes: None,
                keys: keys(&v.view_metadata),
            }))
            .collect();
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    async fn read_batch(
        &mut self,
        c: &ContainerRef,
        q: &Query,
        from: Option<serde_json::Value>,
        size: usize,
    ) -> Result<(Vec<Document>, Option<serde_json::Value>)> {
        let page = match from {
            Some(state) => {
                Some(serde_json::from_value(state).map_err(|e| Error::msg(e.to_string()))?)
            }
            None => None,
        };
        let q = Query {
            limit: size as i64,
            page,
            ..q.clone()
        };
        let (docs, summary) = self.find(c, &q).await?;
        Ok((
            docs,
            summary.next_page.map(|state| serde_json::json!(state)),
        ))
    }

    async fn find(&mut self, c: &ContainerRef, q: &Query) -> Result<(Vec<Document>, FindSummary)> {
        let shape = self.shape(c).await?;
        let text = cql::select(&c.database, &c.name, &q.filter).map_err(Error::msg)?;
        let size = q.limit.clamp(1, MAX_PAGE) as i32;
        let statement = Statement::new(text).with_page_size(size);
        let state = match &q.page {
            Some(bytes) => PagingState::new_from_raw_bytes(bytes.as_slice()),
            None => PagingState::default(),
        };
        let started = Instant::now();
        let (result, next) = self
            .session
            .query_single_page(statement, (), state)
            .await
            .map_err(server)?;
        let rows = result.into_rows_result().map_err(server)?;
        let (docs, names) = documents(&rows, Some(&shape))?;
        // An empty page still has its columns, for the table's header.
        let names = if names.is_empty() {
            shape.columns.iter().map(|(n, _)| n.clone()).collect()
        } else {
            names
        };
        let next_page = next_state(next);
        let summary = FindSummary {
            returned: docs.len(),
            elapsed: started.elapsed(),
            more: next_page.is_some(),
            next_page,
            columns: names,
            keys: shape.keys().cloned().collect(),
            how: None,
        };
        Ok((docs, summary))
    }

    async fn run_statement(
        &mut self,
        statement: &str,
        limit: i64,
        page: Option<Vec<u8>>,
    ) -> Result<(Vec<Document>, FindSummary)> {
        console::one_statement(statement).map_err(Error::msg)?;
        // The tab has asked first; a read-only profile's session still
        // runs nothing but reads.
        if self.read_only && console::classify(statement).class != console::Class::Read {
            return Err(Error::msg("this connection is read-only"));
        }
        let size = limit.clamp(1, MAX_PAGE) as i32;
        let st = Statement::new(statement.trim().trim_end_matches(';')).with_page_size(size);
        let state = match &page {
            Some(bytes) => PagingState::new_from_raw_bytes(bytes.as_slice()),
            None => PagingState::default(),
        };
        let started = Instant::now();
        let (result, next) = self
            .session
            .query_single_page(st, (), state)
            .await
            .map_err(server)?;
        let (docs, names) = match result.into_rows_result() {
            Ok(rows) => documents(&rows, None)?,
            // A write or a schema change answers with no rows.
            Err(scylla::response::query_result::IntoRowsResultError::ResultNotRows(_)) => {
                (Vec::new(), Vec::new())
            }
            Err(e) => return Err(server(e)),
        };
        let next_page = next_state(next);
        let summary = FindSummary {
            returned: docs.len(),
            elapsed: started.elapsed(),
            more: next_page.is_some(),
            next_page,
            columns: names,
            keys: Vec::new(),
            how: None,
        };
        Ok((docs, summary))
    }

    /// Every keyspace's tables and views with their columns, the key first,
    /// from the session's schema metadata (refreshed first, so a table the
    /// console just made is there).
    async fn catalog(&mut self) -> Result<console::Catalog> {
        self.refresh().await?;
        let state = self.session.get_cluster_state();
        let mut out = console::Catalog::new();
        for (ks, keyspace) in state.keyspaces_iter() {
            let names = keyspace.tables.keys().chain(keyspace.views.keys());
            let tables = out.entry(ks.to_string()).or_default();
            for name in names {
                if let Some(shape) = shape_from(&state, &ContainerRef::new(ks, name.as_str())) {
                    tables.insert(
                        name.clone(),
                        shape.columns.into_iter().map(|(n, _)| n).collect(),
                    );
                }
            }
        }
        Ok(out)
    }

    async fn count(&mut self, c: &ContainerRef, filter: &str) -> Result<u64> {
        let text = cql::count(&c.database, &c.name, filter).map_err(Error::msg)?;
        let rows = self
            .session
            .query_unpaged(text, ())
            .await
            .map_err(server)?
            .into_rows_result()
            .map_err(server)?;
        let (n,) = rows
            .maybe_first_row::<(i64,)>()
            .map_err(server)?
            .unwrap_or((0,));
        Ok(n.max(0) as u64)
    }

    /// A row is saved through its review ([`DocStore::plan_put`] and
    /// [`DocStore::run_reviewed`]), never directly.
    async fn put(
        &mut self,
        _c: &ContainerRef,
        _doc: &Document,
        _mode: PutMode,
    ) -> Result<Document> {
        Err(Error::msg("a Cassandra row is saved through its review"))
    }

    async fn delete(&mut self, _c: &ContainerRef, _doc: &Document) -> Result<()> {
        Err(Error::msg("a Cassandra row is deleted through its review"))
    }

    async fn delete_many(
        &mut self,
        _c: &ContainerRef,
        _filter: &str,
        _dry_run: bool,
    ) -> Result<BulkSummary> {
        Err(Error::msg(
            "Delete Matching is not offered for Cassandra: counting what a filter matches is itself a full scan",
        ))
    }

    /// The primary key (partition and clustering columns, in order, with
    /// their clustering order) and the secondary indexes with their target
    /// and kind.
    async fn indexes(&mut self, c: &ContainerRef) -> Result<Vec<IndexInfo>> {
        let shape = self.shape(c).await?;
        let orders = self
            .rows_of(
                "SELECT column_name, clustering_order FROM system_schema.columns WHERE keyspace_name = ? AND table_name = ?",
                (&c.database, &c.name),
            )
            .await?;
        let mut order_of = std::collections::HashMap::new();
        for r in orders.rows::<(String, Option<String>)>().map_err(server)? {
            let (name, order) = r.map_err(server)?;
            order_of.insert(name, order.unwrap_or_else(|| "asc".into()));
        }
        let clustering: Vec<(String, String)> = shape
            .clustering_key
            .iter()
            .map(|k| {
                (
                    k.clone(),
                    order_of.get(k).cloned().unwrap_or_else(|| "asc".into()),
                )
            })
            .collect();
        let mut out = vec![IndexInfo {
            name: "PRIMARY KEY".into(),
            definition: primary_key_text(&shape.partition_key, &clustering),
            unique: Some(true),
            handle: None,
        }];
        let indexes = self
            .rows_of(
                "SELECT index_name, kind, options FROM system_schema.indexes WHERE keyspace_name = ? AND table_name = ?",
                (&c.database, &c.name),
            )
            .await?;
        type IndexRow = (
            String,
            Option<String>,
            Option<std::collections::HashMap<String, String>>,
        );
        let mut secondary = Vec::new();
        for r in indexes.rows::<IndexRow>().map_err(server)? {
            let (name, kind, options) = r.map_err(server)?;
            let options = options.unwrap_or_default();
            let target = options.get("target").cloned().unwrap_or_default();
            // A custom index names its class; the last part is the kind
            // (`sai` for a storage-attached index on Cassandra 5).
            let kind = match options.get("class_name") {
                Some(class) => class.rsplit('.').next().unwrap_or(class).to_string(),
                None => kind.unwrap_or_default(),
            };
            secondary.push(IndexInfo {
                handle: Some(name.clone()),
                name,
                definition: format!("{target} · {kind}"),
                unique: Some(false),
            });
        }
        secondary.sort_by(|a, b| a.name.cmp(&b.name));
        out.extend(secondary);
        Ok(out)
    }

    async fn create_index(
        &mut self,
        c: &ContainerRef,
        spec: &crate::indexes::IndexSpec,
    ) -> Result<()> {
        if self.read_only {
            return Err(Error::msg("this connection is read-only"));
        }
        // The dialog names the problem in the app's language first.
        let statement = crate::indexes::cassandra_statement(spec, c)
            .map_err(|p| Error::msg(format!("{p:?}")))?;
        self.session
            .query_unpaged(statement, ())
            .await
            .map_err(server)?;
        Ok(())
    }

    async fn drop_index(&mut self, c: &ContainerRef, handle: &str) -> Result<()> {
        if self.read_only {
            return Err(Error::msg("this connection is read-only"));
        }
        let statement = format!(
            "DROP INDEX {}.{}",
            cql::ident(&c.database),
            cql::ident(handle)
        );
        self.session
            .query_unpaged(statement, ())
            .await
            .map_err(server)?;
        Ok(())
    }

    async fn plan_put(
        &mut self,
        c: &ContainerRef,
        original: Option<&Document>,
        edited: &Document,
    ) -> Result<String> {
        let shape = self.shape(c).await?;
        let edited = object(edited)?;
        match original {
            None => cql::insert(&shape, edited),
            Some(o) => cql::update(&shape, object(o)?, edited),
        }
        .map_err(Error::msg)
    }

    async fn plan_delete(&mut self, c: &ContainerRef, doc: &Document) -> Result<String> {
        let shape = self.shape(c).await?;
        cql::delete(&shape, object(doc)?).map_err(Error::msg)
    }

    async fn run_reviewed(&mut self, _c: &ContainerRef, statement: &str) -> Result<()> {
        if self.read_only {
            return Err(Error::msg("this connection is read-only"));
        }
        // Only the three row writes the review makes; TRUNCATE, DROP and
        // the rest never pass through here.
        if !cql::is_row_write(statement) {
            return Err(Error::msg(
                "only an INSERT, UPDATE or DELETE of one row runs from a review",
            ));
        }
        self.session
            .query_unpaged(statement, ())
            .await
            .map_err(server)?;
        Ok(())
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
                "zoo",
                "systems",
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
                "systems",
                "zoo",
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
        let node = |a: &str, r: Option<&str>| (a.to_string(), r.map(str::to_string));
        let hint = advertised_hint(&[node("172.19.0.9:9042", None)], &points);
        assert!(hint.contains("172.19.0.9:9042"), "{hint}");
        assert!(hint.contains("broadcast_rpc_address"), "{hint}");
        assert_eq!(advertised_addresses(&hint), ["172.19.0.9:9042"]);
        assert_eq!(
            advertised_hint(&[node("127.0.0.1:9042", None)], &points),
            ""
        );
        assert_eq!(advertised_hint(&[], &points), "");
        // Translated: both named; Add a Translation reads the advertised.
        let hint = advertised_hint(&[node("127.0.0.1:9042", Some("127.0.0.1:1"))], &points);
        assert!(
            hint.contains("127.0.0.1:9042 (reached at 127.0.0.1:1)"),
            "{hint}"
        );
        assert_eq!(
            advertised_addresses(&format!("x{hint}")),
            ["127.0.0.1:9042"]
        );
        // A translation that reaches a contact point says nothing.
        assert_eq!(
            advertised_hint(&[node("172.19.0.9:9042", Some("127.0.0.1:9042"))], &points),
            ""
        );
        assert!(advertised_addresses("Connect timeout elapsed").is_empty());
    }

    /// A node in the list is reached at its translation; any other as it
    /// advertises (FEAT-0175).
    #[test]
    fn the_translator_maps_only_the_nodes_in_its_list() {
        let a = |s: &str| s.parse::<std::net::SocketAddr>().unwrap();
        let map = HashMap::from([(a("172.19.0.9:9042"), a("127.0.0.1:9042"))]);
        assert_eq!(translate(&map, a("172.19.0.9:9042")), a("127.0.0.1:9042"));
        assert_eq!(
            translate(&map, a("172.19.0.10:9042")),
            a("172.19.0.10:9042")
        );
        // The same IP on another port is another node.
        assert_eq!(translate(&map, a("172.19.0.9:9043")), a("172.19.0.9:9043"));
        assert_eq!(
            translate(&HashMap::new(), a("10.0.0.1:9042")),
            a("10.0.0.1:9042")
        );
    }

    /// The reachable side is resolved when the session opens, IPv4 first.
    #[test]
    fn a_reachable_name_is_resolved_ipv4_first() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let adv: std::net::SocketAddr = "172.19.0.9:9042".parse().unwrap();
        let map = rt
            .block_on(resolve_translations(&[(adv, "localhost:9042".into())]))
            .unwrap();
        assert_eq!(map[&adv], "127.0.0.1:9042".parse().unwrap());
        let e = rt
            .block_on(resolve_translations(&[(
                adv,
                "no-such-host.invalid:9042".into(),
            )]))
            .unwrap_err();
        assert!(e.message.contains("no-such-host.invalid"), "{e}");
    }

    #[test]
    fn a_refusal_is_the_servers_own_sentence() {
        assert_eq!(
            server_sentence(
                "Database returned an error: The query is syntactically correct but invalid, Error message: Cannot execute this query as it might involve data filtering. use ALLOW FILTERING"
            ),
            "Cannot execute this query as it might involve data filtering. use ALLOW FILTERING"
        );
        assert_eq!(
            server_sentence("Connect timeout elapsed"),
            "Connect timeout elapsed"
        );
    }

    #[test]
    fn a_rows_id_and_the_primary_key_read_in_key_order() {
        use scylla::frame::response::result::NativeType;
        let shape = TableShape {
            keyspace: "shop".into(),
            table: "orders_by_customer".into(),
            partition_key: vec!["customer_id".into()],
            clustering_key: vec!["placed_at".into(), "order_id".into()],
            columns: vec![
                ("customer_id".into(), ColumnType::Native(NativeType::Int)),
                (
                    "placed_at".into(),
                    ColumnType::Native(NativeType::Timestamp),
                ),
                ("order_id".into(), ColumnType::Native(NativeType::Uuid)),
            ],
            view: false,
        };
        let row = serde_json::json!({
            "order_id": "6f1c", "customer_id": 42, "placed_at": "2026-12-01T00:00:00.000Z"
        });
        assert_eq!(
            key_id(&shape, row.as_object().unwrap()),
            "42 · 2026-12-01T00:00:00.000Z · 6f1c"
        );
        assert_eq!(
            primary_key_text(
                &["customer_id".to_string()],
                &[
                    ("placed_at".into(), "desc".into()),
                    ("order_id".into(), "asc".into())
                ]
            ),
            "((customer_id), placed_at DESC, order_id ASC)"
        );
        assert_eq!(primary_key_text(&["id".to_string()], &[]), "((id))");
    }
}
