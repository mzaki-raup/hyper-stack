//! The ETL activity (`docs/tools/etl.md`): Apache Hop projects read from
//! their folder. A tab per project; read-only, with no server and no
//! credential in phase 1. There is no provider trait (ADR-035): one product
//! needs no abstraction.

pub mod context;
pub mod fields;
pub mod graph;
pub mod hopfile;
pub mod lineage;
pub mod metadata;
pub mod open_db;
pub mod project;
pub mod recent;
pub mod search;
pub mod secrets;
pub mod server;
mod sql_tables;
pub mod tree;
mod ui;
pub mod vars;

pub use ui::{DESCRIPTOR, EtlFactory, project_uri};
