//! NoSQL tool (docs/tools/nosql.md): one tab per document-store connection,
//! with its own session owned by a task on the runtime. An Elasticsearch
//! or OpenSearch connection opens in a tab of its own shape, the Search
//! tab (docs/tools/elk.md §6), which reads and never writes.
//!
//! Safety (docs/06-security.md §3-4): a read-only profile, and a protected
//! environment until the tab unlocks writes, refuse every write; deleting
//! what a filter matches counts first and asks for the environment typed.

pub mod cassandra;
mod compare_ui;
pub mod copy;
mod copy_ui;
pub mod couch;
pub mod couch_run;
mod cql_ui;
pub mod dynamo;
pub mod export;
mod export_ui;
pub mod flatten;
pub mod health;
pub mod import;
mod import_ui;
mod index_ui;
pub mod indexes;
pub mod mongo;
mod open;
pub mod plan;
mod plan_ui;
pub mod profile;
pub mod qdrant;
pub mod replication;
mod replication_ui;
pub mod runner;
pub mod sample;
pub mod schema;
mod schema_ui;
pub mod search;
mod search_ui;
pub mod store;
pub mod transfer;
pub mod ui;
pub mod views;
mod views_ui;

pub use ui::{DESCRIPTOR, NoSqlFactory, NoSqlTool, State};
