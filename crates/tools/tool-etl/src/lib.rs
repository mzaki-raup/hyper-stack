//! The ETL activity (`docs/tools/etl.md`): Apache Hop projects read from
//! their folder. A tab per project; read-only, with no server and no
//! credential in phase 1. There is no provider trait (ADR-035): one product
//! needs no abstraction.

pub mod project;
mod ui;

pub use ui::{DESCRIPTOR, EtlFactory, project_uri};
