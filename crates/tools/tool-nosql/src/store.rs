//! The `DocStore` abstraction of docs/tools/nosql.md §5: one trait over the
//! document stores, so the UI shows containers, runs the store's own query
//! language and edits documents the same way whichever is behind it.
//!
//! Documents travel as JSON. MongoDB's types survive the trip as **Extended
//! JSON** (`{"$oid": …}`, `{"$date": …}`), which is what the editor shows and
//! parses back, so an ObjectId stays an ObjectId after a save.

use std::time::Duration;

use async_trait::async_trait;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StoreKind {
    Mongo,
    Couch,
    /// Qdrant: collections of points. A vector database, but the shapes
    /// line up - a point is a document with an id (2026-10-24).
    Qdrant,
    /// Apache Cassandra and ScyllaDB, one kind: both speak CQL over the
    /// same native protocol through the `scylla` driver (ADR-040). A
    /// keyspace is a database, a table a container, a row a document.
    Cassandra,
    /// Amazon DynamoDB, and DynamoDB Local: a region is the one database, a
    /// table a container, an item a document.
    Dynamo,
}

impl StoreKind {
    /// The connection kind id this store reads.
    pub fn connection_kind(self) -> &'static str {
        match self {
            StoreKind::Mongo => "mongodb",
            StoreKind::Couch => "couchdb",
            StoreKind::Qdrant => "qdrant",
            StoreKind::Cassandra => "cassandra",
            StoreKind::Dynamo => "dynamodb",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            StoreKind::Mongo => "MongoDB",
            StoreKind::Couch => "CouchDB",
            StoreKind::Qdrant => "Qdrant",
            StoreKind::Cassandra => "Cassandra",
            StoreKind::Dynamo => "DynamoDB",
        }
    }

    /// What the query box holds for this store.
    pub fn query_label(self) -> &'static str {
        match self {
            StoreKind::Mongo => "filter",
            StoreKind::Couch => "selector",
            // Qdrant's own word, and it is a different shape from the
            // other two: `{"must":[{"key":..,"match":{..}}]}`.
            StoreKind::Qdrant => "filter",
            // What follows `WHERE` in a CQL `SELECT` (nosql.md, Cassandra).
            StoreKind::Cassandra => "where",
            StoreKind::Dynamo => "filter",
        }
    }

    /// An example of what the filter box takes, which is **not** the
    /// same language in each store: a Mongo filter shown over a Qdrant
    /// box is an instruction that does not work.
    pub fn filter_example(self) -> &'static str {
        match self {
            StoreKind::Mongo => r#"{"status": "failed"}"#,
            StoreKind::Couch => r#"{"status": {"$eq": "failed"}}"#,
            StoreKind::Qdrant => r#"{"must": [{"key": "author", "match": {"value": "ada"}}]}"#,
            StoreKind::Cassandra => "customer_id = 42 AND day >= '2026-12-01'",
            StoreKind::Dynamo => r#"{"customer": "c-1", "total": {"$gte": 10}}"#,
        }
    }

    /// Qdrant has neither a projection nor a sort: its scroll returns
    /// whole points in id order. Showing those boxes with Mongo
    /// examples would invite input the store ignores. Cassandra reads
    /// `SELECT *` in key order: neither box means anything to it either.
    pub fn has_projection_and_sort(self) -> bool {
        !matches!(self, StoreKind::Qdrant | StoreKind::Cassandra)
    }

    /// CQL has no skip: it pages forwards by the page state the last page
    /// returned (nosql.md, *Cassandra*: "There is no skip").
    /// DynamoDB goes on from the key the last page ended at.
    pub fn pages_by_state(self) -> bool {
        matches!(self, StoreKind::Cassandra | StoreKind::Dynamo)
    }

    /// Delete Matching counts first; for Cassandra that count is itself a
    /// full scan, so it is not offered.
    pub fn has_delete_matching(self) -> bool {
        !matches!(self, StoreKind::Cassandra | StoreKind::Dynamo)
    }

    /// The server picks a random sample by itself.
    pub fn samples_at_random(self) -> bool {
        matches!(self, StoreKind::Mongo)
    }

    /// Whether a file can be imported into this store's containers.
    pub fn has_import(self) -> bool {
        matches!(self, StoreKind::Mongo | StoreKind::Couch)
    }

    /// The server says how it would run a query.
    pub fn has_explain(self) -> bool {
        matches!(self, StoreKind::Mongo | StoreKind::Couch)
    }

    /// A save or delete is turned into a statement, shown in a review, and
    /// that statement is what runs.
    pub fn reviews_writes(self) -> bool {
        matches!(self, StoreKind::Cassandra)
    }

    /// New Index and Drop on the Indexes tab.
    pub fn edits_indexes(self) -> bool {
        !matches!(self, StoreKind::Qdrant | StoreKind::Dynamo)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub message: String,
    /// The store's own code ("NamespaceNotFound", "not_found", "409").
    pub code: Option<String>,
}

impl Error {
    pub fn msg(m: impl Into<String>) -> Self {
        Self {
            message: m.into(),
            code: None,
        }
    }

    pub fn coded(code: impl Into<String>, m: impl Into<String>) -> Self {
        Self {
            message: m.into(),
            code: Some(code.into()),
        }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.code {
            Some(c) => write!(f, "{c}: {}", self.message),
            None => f.write_str(&self.message),
        }
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// What a container is called in the store it comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContainerKind {
    Collection,
    View,
    /// A CouchDB database: it holds documents directly.
    Database,
    /// A Cassandra table.
    Table,
}

/// A Cassandra or DynamoDB table's key, for the tree's tooltip.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KeyColumns {
    pub partition: Vec<String>,
    pub clustering: Vec<String>,
}

/// One database (Mongo) or one database's worth of documents (Couch).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scope {
    pub database: String,
}

/// A container the UI can open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContainerInfo {
    pub name: String,
    pub kind: ContainerKind,
    /// Documents, exact or estimated depending on the store.
    pub count: Option<u64>,
    pub size_bytes: Option<u64>,
    /// The partition key and clustering columns (Cassandra); `None` for
    /// the stores whose containers have no such thing.
    pub keys: Option<KeyColumns>,
}

/// Where a document lives.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct ContainerRef {
    pub database: String,
    pub name: String,
}

impl ContainerRef {
    pub fn new(database: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            database: database.into(),
            name: name.into(),
        }
    }

    /// "shop.orders" for Mongo, "orders" for Couch (whose database is the
    /// container).
    pub fn display(&self) -> String {
        if self.database.is_empty() || self.database == self.name {
            self.name.clone()
        } else {
            format!("{}.{}", self.database, self.name)
        }
    }
}

/// One document, with the identity the store needs to write it back.
#[derive(Debug, Clone, PartialEq)]
pub struct Document {
    /// Extended JSON for Mongo, plain JSON for Couch.
    pub json: serde_json::Value,
    /// `_id` rendered for display and for addressing the document again.
    pub id: String,
    /// CouchDB's `_rev`; the item as it was read for DynamoDB, which has no
    /// revision to compare; `None` elsewhere.
    pub rev: Option<String>,
}

impl Document {
    pub fn new(json: serde_json::Value, id: impl Into<String>, rev: Option<String>) -> Self {
        Self {
            json,
            id: id.into(),
            rev,
        }
    }
}

/// What an import does with a document that is already there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WriteMode {
    /// The server refuses it, and it is a bad row.
    Insert,
    /// It takes the place of the one with the same value in `key`.
    Upsert { key: String },
}

impl WriteMode {
    /// Why this document cannot be written this way, before it is sent.
    pub fn check(&self, doc: &serde_json::Value) -> std::result::Result<(), String> {
        match self {
            WriteMode::Upsert { key } if value_at(doc, key).is_none_or(|v| v.is_null()) => {
                Err(format!("it has no {key} to match on"))
            }
            _ => Ok(()),
        }
    }
}

/// The value at a dotted path.
pub fn value_at<'a>(doc: &'a serde_json::Value, path: &str) -> Option<&'a serde_json::Value> {
    path.split('.').try_fold(doc, |v, key| v.get(key))
}

/// Whether a server takes this as a new container's name.
pub fn container_name_ok(kind: StoreKind, name: &str) -> bool {
    match kind {
        StoreKind::Couch => {
            name.starts_with(|c: char| c.is_ascii_lowercase())
                && name
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "_$()+-".contains(c))
        }
        _ => {
            !name.is_empty()
                && !name.starts_with("system.")
                && !name.starts_with('.')
                && !name.ends_with('.')
                && !name.contains(['$', '\0'])
        }
    }
}

/// The query a `Find` runs, as the user typed it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Query {
    /// Mongo filter or Couch Mango selector, as JSON text. Empty means all.
    pub filter: String,
    /// Mongo projection / Couch `fields`, as JSON text.
    pub projection: String,
    /// Mongo sort / Couch `sort`, as JSON text.
    pub sort: String,
    pub limit: i64,
    pub skip: i64,
    /// Where the page starts, for a store that pages by state
    /// ([`StoreKind::pages_by_state`]): the state the previous page
    /// returned, `None` for the first page. Never persisted.
    pub page: Option<Vec<u8>>,
}

impl Query {
    pub fn with_limit(limit: i64) -> Self {
        Self {
            limit,
            ..Default::default()
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct FindSummary {
    pub returned: usize,
    pub elapsed: Duration,
    /// The limit cut the result short, so there is probably more.
    pub more: bool,
    /// The state the next page starts from, when there is one (a store
    /// that pages by state).
    pub next_page: Option<Vec<u8>>,
    /// The columns in the store's own order, when it has one (Cassandra:
    /// the key columns first); the view sorts its columns by it.
    pub columns: Vec<String>,
    /// The primary key's columns, which the view marks.
    pub keys: Vec<String>,
    /// How the store read it, where that is what it is paid by (DynamoDB).
    pub how: Option<How>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct How {
    /// The table was read from its start; else a key was looked up.
    pub scan: bool,
    pub index: Option<String>,
    /// Read capacity units.
    pub units: f64,
}

/// How a write is applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PutMode {
    Insert,
    /// Replace the whole document; `rev` is CouchDB's conflict check.
    Replace {
        rev: Option<String>,
    },
}

/// What a bulk change would do, before it does it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BulkSummary {
    pub matched: u64,
    pub changed: u64,
    /// Nothing was written: this was the count that the dialog shows.
    pub dry_run: bool,
}

/// One index on a container.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexInfo {
    pub name: String,
    /// "{ createdAt: -1 }" or the Mango definition.
    pub definition: String,
    /// `None` for a store whose indexes have no such thing.
    pub unique: Option<bool>,
    /// What [`DocStore::drop_index`] takes; `None` for one that cannot be
    /// dropped (`_id_`, `_all_docs`, a primary key) and for a store that
    /// drops none here.
    pub handle: Option<String>,
}

/// Keyspace (database) → table (container) → its columns, the key first:
/// what the CQL console completes from.
pub type Catalog =
    std::collections::BTreeMap<String, std::collections::BTreeMap<String, Vec<String>>>;

/// A future that opens a store: the connection is made on the runtime, and
/// the tool hands this to the runner.
pub type Opening = std::pin::Pin<
    Box<dyn std::future::Future<Output = std::result::Result<Box<dyn DocStore>, String>> + Send>,
>;

#[async_trait]
pub trait DocStore: Send {
    fn kind(&self) -> StoreKind;

    /// Server version, for the toolbar.
    fn version(&self) -> &str;

    /// Databases, for the tree's first level.
    async fn databases(&mut self) -> Result<Vec<String>>;

    /// Containers inside one database.
    async fn containers(&mut self, scope: &Scope) -> Result<Vec<ContainerInfo>>;

    /// Run a query and return the documents it matched.
    async fn find(&mut self, c: &ContainerRef, q: &Query) -> Result<(Vec<Document>, FindSummary)>;

    /// Everything `q` matches, `size` documents at a time and however many
    /// there are: `from` is where the batch before said to go on, `None` to
    /// start; `None` back is the end. The query's limit, skip and page are
    /// not its own. A store that has documents about the data (CouchDB's
    /// design documents) leaves them out.
    async fn read_batch(
        &mut self,
        c: &ContainerRef,
        q: &Query,
        from: Option<serde_json::Value>,
        size: usize,
    ) -> Result<(Vec<Document>, Option<serde_json::Value>)>;

    /// Every document in the order of its `_id`, `size` at a time: the ones
    /// after `after`, or the first. What a copy that stopped goes on with.
    async fn read_after(
        &mut self,
        _c: &ContainerRef,
        _after: Option<&serde_json::Value>,
        _size: usize,
    ) -> Result<Vec<Document>> {
        Err(Error::msg("this store copies nothing"))
    }

    /// Write a batch of documents, and say which were refused: each one's
    /// place in the batch, and why. An error is the whole batch's.
    async fn write_batch(
        &mut self,
        _c: &ContainerRef,
        _docs: Vec<serde_json::Value>,
        _mode: &WriteMode,
    ) -> Result<Vec<(usize, String)>> {
        Err(Error::msg("this store takes no import"))
    }

    /// Make the container a batch is about to go to, where the first write
    /// does not make it. One that is there already is left as it is.
    async fn make_container(&mut self, _c: &ContainerRef) -> Result<()> {
        Ok(())
    }

    /// Count what a filter matches, which can be expensive and is asked for
    /// separately.
    async fn count(&mut self, c: &ContainerRef, filter: &str) -> Result<u64>;

    /// Write one document.
    async fn put(&mut self, c: &ContainerRef, doc: &Document, mode: PutMode) -> Result<Document>;

    /// Delete one document.
    async fn delete(&mut self, c: &ContainerRef, doc: &Document) -> Result<()>;

    /// Delete everything a filter matches; `dry_run` only counts.
    async fn delete_many(
        &mut self,
        c: &ContainerRef,
        filter: &str,
        dry_run: bool,
    ) -> Result<BulkSummary>;

    /// The container's indexes.
    async fn indexes(&mut self, c: &ContainerRef) -> Result<Vec<IndexInfo>>;

    /// Create an index from its form ([`crate::indexes`]).
    async fn create_index(
        &mut self,
        _c: &ContainerRef,
        _spec: &crate::indexes::IndexSpec,
    ) -> Result<()> {
        Err(Error::msg("this store creates no index here"))
    }

    /// Drop an index by its [`IndexInfo::handle`].
    async fn drop_index(&mut self, _c: &ContainerRef, _handle: &str) -> Result<()> {
        Err(Error::msg("this store drops no index here"))
    }

    /// An aggregation pipeline (Mongo) or a Mango explain (Couch), as JSON
    /// text. `None` when the store has no such thing.
    async fn aggregate(
        &mut self,
        _c: &ContainerRef,
        _pipeline: &str,
        _limit: i64,
    ) -> Result<Vec<Document>> {
        Err(Error::msg("this store has no aggregation pipeline"))
    }

    /// The plan for a query, rendered as JSON.
    async fn explain(&mut self, _c: &ContainerRef, _q: &Query) -> Result<serde_json::Value> {
        Err(Error::msg("this store cannot explain a query"))
    }

    /// The statement that would save `edited` ([`StoreKind::reviews_writes`]):
    /// an insert when `original` is `None`, else what changed since it was
    /// read. Nothing is written.
    async fn plan_put(
        &mut self,
        _c: &ContainerRef,
        _original: Option<&Document>,
        _edited: &Document,
    ) -> Result<String> {
        Err(Error::msg("this store saves without a review"))
    }

    /// The statement that would delete `doc`. Nothing is written.
    async fn plan_delete(&mut self, _c: &ContainerRef, _doc: &Document) -> Result<String> {
        Err(Error::msg("this store deletes without a review"))
    }

    /// Run a statement the review showed, as it was shown.
    async fn run_reviewed(&mut self, _c: &ContainerRef, _statement: &str) -> Result<()> {
        Err(Error::msg("this store saves without a review"))
    }

    /// The console: run one statement of the store's own language, a page
    /// of its rows at a time (`page` as [`Query::page`]). The tab has
    /// classified it and asked first where the guards say so.
    async fn run_statement(
        &mut self,
        _statement: &str,
        _limit: i64,
        _page: Option<Vec<u8>>,
    ) -> Result<(Vec<Document>, FindSummary)> {
        Err(Error::msg("this store has no console"))
    }

    /// Let [`crate::dynamo::LARGE_SCAN`] through for this table from here on.
    fn agree_to_scan(&mut self, _c: &ContainerRef) {}

    /// What a scan of the table reads.
    fn scan_bytes(&self, _c: &ContainerRef) -> u64 {
        0
    }

    /// The CouchDB session behind this, for what only CouchDB is asked
    /// ([`crate::couch_run`]).
    fn as_couch(&mut self) -> Option<&mut crate::couch::CouchStore> {
        None
    }

    /// The schema, for the console's completion.
    async fn catalog(&mut self) -> Result<Catalog> {
        Ok(Catalog::new())
    }
}

/// Parse a JSON object the user typed, with a clear message when it is not
/// one. An empty box is an empty object, which every store reads as "all".
pub fn parse_object(text: &str, what: &str) -> Result<serde_json::Map<String, serde_json::Value>> {
    let t = text.trim();
    if t.is_empty() {
        return Ok(serde_json::Map::new());
    }
    match serde_json::from_str::<serde_json::Value>(t) {
        Ok(serde_json::Value::Object(m)) => Ok(m),
        Ok(_) => Err(Error::msg(format!("the {what} must be a JSON object"))),
        Err(e) => Err(Error::msg(format!("the {what} is not valid JSON: {e}"))),
    }
}

/// Parse a JSON array (an aggregation pipeline).
pub fn parse_array(text: &str, what: &str) -> Result<Vec<serde_json::Value>> {
    let t = text.trim();
    if t.is_empty() {
        return Ok(Vec::new());
    }
    match serde_json::from_str::<serde_json::Value>(t) {
        Ok(serde_json::Value::Array(a)) => Ok(a),
        Ok(_) => Err(Error::msg(format!("the {what} must be a JSON array"))),
        Err(e) => Err(Error::msg(format!("the {what} is not valid JSON: {e}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_container_reads_as_database_dot_name_where_that_makes_sense() {
        assert_eq!(ContainerRef::new("shop", "orders").display(), "shop.orders");
        // CouchDB's database is the container, so it is not repeated.
        assert_eq!(ContainerRef::new("orders", "orders").display(), "orders");
        assert_eq!(ContainerRef::new("", "orders").display(), "orders");
    }

    #[test]
    fn an_empty_query_box_means_everything() {
        assert!(parse_object("", "filter").unwrap().is_empty());
        assert!(parse_object("   ", "filter").unwrap().is_empty());
        assert!(parse_array("", "pipeline").unwrap().is_empty());
    }

    #[test]
    fn a_broken_filter_says_what_is_wrong_with_it() {
        let e = parse_object("{oops", "filter").unwrap_err();
        assert!(e.message.contains("not valid JSON"), "{}", e.message);
        let e = parse_object("[1, 2]", "filter").unwrap_err();
        assert!(e.message.contains("must be a JSON object"), "{}", e.message);
        let e = parse_array("{}", "pipeline").unwrap_err();
        assert!(e.message.contains("must be a JSON array"), "{}", e.message);
        assert_eq!(
            parse_object(r#"{"status":"failed"}"#, "filter")
                .unwrap()
                .get("status")
                .and_then(|v| v.as_str()),
            Some("failed")
        );
    }

    #[test]
    fn store_kinds_name_their_connection_and_their_query_box() {
        assert_eq!(StoreKind::Mongo.connection_kind(), "mongodb");
        assert_eq!(StoreKind::Couch.connection_kind(), "couchdb");
        assert_eq!(StoreKind::Mongo.query_label(), "filter");
        assert_eq!(StoreKind::Couch.query_label(), "selector");
        assert_eq!(StoreKind::Couch.label(), "CouchDB");
        assert_eq!(StoreKind::Cassandra.connection_kind(), "cassandra");
        assert_eq!(StoreKind::Cassandra.label(), "Cassandra");
        // Its filter is CQL after WHERE, not JSON; it pages by state, has
        // no Delete Matching and reviews its writes.
        assert!(!StoreKind::Cassandra.filter_example().starts_with('{'));
        assert!(StoreKind::Cassandra.pages_by_state() && !StoreKind::Mongo.pages_by_state());
        assert!(
            !StoreKind::Cassandra.has_delete_matching() && StoreKind::Couch.has_delete_matching()
        );
        assert!(StoreKind::Cassandra.reviews_writes() && !StoreKind::Qdrant.reviews_writes());
        assert!(!StoreKind::Cassandra.has_projection_and_sort());
    }
}
