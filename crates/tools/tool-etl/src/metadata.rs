//! A project's metadata (docs/tools/etl.md §4.5): each kind's entries, one
//! `.json` file each, read into a row of its kind's table and the entry's
//! own fields. Read in the walk's Job, never on the UI thread. A
//! connection's `password` is never kept, whatever it holds (§6).

use std::path::Path;

use serde_json::Value as Json;

use crate::fields::{self, Fields};
use crate::secrets;

/// The largest metadata file read; a larger one is listed with the reason.
const MAX_BYTES: u64 = 4 * 1024 * 1024;

pub const CONNECTIONS: &str = "rdbms";
pub const PIPELINE_RUN: &str = "pipeline-run-configuration";
pub const WORKFLOW_RUN: &str = "workflow-run-configuration";
pub const DATASETS: &str = "dataset";
pub const UNIT_TESTS: &str = "unit-test";

/// A database connection's identity. No password is ever read into this.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Connection {
    /// Hop's plugin id (`POSTGRESQL`).
    pub engine: String,
    pub host: String,
    pub port: String,
    pub database: String,
    pub username: String,
}

/// One entry of a kind: one `.json` file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    /// The file's name in its kind's folder.
    pub file: String,
    /// The cells of its kind's table after the name ([`columns`]).
    pub cells: Vec<String>,
    pub fields: Fields,
    /// Set for a connection.
    pub connection: Option<Connection>,
    /// Why the file could not be read, with any encoded password taken out.
    pub problem: Option<String>,
}

/// What a project's metadata folder holds: each kind's folder name with
/// its entries, by name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Metadata {
    pub kinds: Vec<(String, Vec<Entry>)>,
}

impl Metadata {
    pub fn entries(&self, folder: &str) -> &[Entry] {
        self.kinds
            .iter()
            .find(|(kind, _)| kind == folder)
            .map_or(&[], |(_, entries)| entries.as_slice())
    }
}

/// The Fluent keys of a kind's table columns after Name.
pub fn columns(folder: &str) -> &'static [&'static str] {
    match folder {
        CONNECTIONS => &[
            "etl-col-engine",
            "etl-col-host",
            "etl-col-port",
            "etl-col-database",
            "etl-col-username",
        ],
        PIPELINE_RUN | WORKFLOW_RUN => &["etl-col-engine-type", "etl-col-description"],
        DATASETS => &["etl-col-file", "etl-col-columns"],
        UNIT_TESTS => &[
            "etl-col-pipeline",
            "etl-col-test-type",
            "etl-col-tweaks",
            "etl-col-golden",
        ],
        _ => &["etl-col-file"],
    }
}

fn text(v: &Json, key: &str) -> String {
    match v.get(key) {
        Some(Json::String(t)) => t.trim().to_string(),
        Some(Json::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

fn count(v: &Json, key: &str) -> String {
    v.get(key)
        .and_then(Json::as_array)
        .map_or(0, Vec::len)
        .to_string()
}

/// `UNIT_TEST` as "Unit Test"; an unknown word is shown the same way.
fn title(word: &str) -> String {
    word.split('_')
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut letters = w.chars();
            match letters.next() {
                Some(first) => first
                    .to_uppercase()
                    .chain(letters.flat_map(char::to_lowercase))
                    .collect::<String>(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// A connection's identity: the first plugin under `rdbms`.
fn connection(v: &Json) -> Option<Connection> {
    let (plugin, c) = v.get("rdbms")?.as_object()?.iter().next()?;
    let id = text(c, "pluginId");
    Some(Connection {
        engine: if id.is_empty() { plugin.clone() } else { id },
        host: text(c, "hostname"),
        port: text(c, "port"),
        database: text(c, "databaseName"),
        username: text(c, "username"),
    })
}

/// Read one entry's text. `file` is its file's name, used when the entry
/// has no name of its own.
pub fn entry(folder: &str, file: &str, text_in: &str) -> Entry {
    let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
    let v: Json = match serde_json::from_str(text_in.trim_start_matches('\u{feff}')) {
        Ok(v) => v,
        Err(e) => {
            return Entry {
                name: stem.to_string(),
                file: file.to_string(),
                cells: vec![String::new(); columns(folder).len()],
                problem: Some(secrets::redact(&format!(
                    "The file {file} is not valid JSON: {e}"
                ))),
                ..Entry::default()
            };
        }
    };
    let name = match text(&v, "name") {
        n if n.is_empty() => stem.to_string(),
        n => n,
    };
    let conn = (folder == CONNECTIONS).then(|| connection(&v)).flatten();
    let cells = match folder {
        CONNECTIONS => {
            let c = conn.clone().unwrap_or_default();
            vec![c.engine, c.host, c.port, c.database, c.username]
        }
        PIPELINE_RUN | WORKFLOW_RUN => vec![
            v.get("engineRunConfiguration")
                .and_then(Json::as_object)
                .and_then(|o| o.keys().next().cloned())
                .unwrap_or_default(),
            text(&v, "description"),
        ],
        DATASETS => vec![
            text(&v, "base_filename"),
            v.get("dataset_fields")
                .and_then(Json::as_array)
                .map(|fields| {
                    fields
                        .iter()
                        .map(|f| text(f, "field_name"))
                        .filter(|n| !n.is_empty())
                        .collect::<Vec<_>>()
                        .join(", ")
                })
                .unwrap_or_default(),
        ],
        UNIT_TESTS => vec![
            text(&v, "pipeline_filename"),
            title(&text(&v, "test_type")),
            count(&v, "trans_test_tweaks"),
            count(&v, "golden_data_sets"),
        ],
        _ => vec![file.to_string()],
    };
    // A connection's password is never kept, encoded or not (§6).
    let is_connection = folder == CONNECTIONS;
    let withhold = |key: &str| is_connection && key.rsplit('.').next() == Some("password");
    Entry {
        // No cell and no name is a password's place, but nothing read
        // from a file is kept in the encoded form (§6).
        name: secrets::redact(&name),
        file: file.to_string(),
        cells: cells.iter().map(|c| secrets::redact(c)).collect(),
        fields: fields::from_json(&v, &withhold),
        connection: conn,
        problem: None,
    }
}

/// Read every kind under `folder`. `cancelled` is asked before every file.
/// Blocking: it runs inside the walk's Job.
pub fn read(folder: &Path, cancelled: &dyn Fn() -> bool) -> Result<Metadata, String> {
    let mut kinds = Vec::new();
    let Ok(dirs) = std::fs::read_dir(folder) else {
        return Ok(Metadata::default());
    };
    let mut names: Vec<String> = dirs
        .flatten()
        .filter(|d| d.file_type().is_ok_and(|t| t.is_dir()))
        .map(|d| d.file_name().to_string_lossy().to_string())
        .collect();
    names.sort();
    for kind in names {
        let mut entries = Vec::new();
        let Ok(files) = std::fs::read_dir(folder.join(&kind)) else {
            continue;
        };
        for file in files.flatten() {
            if cancelled() {
                return Err("Cancelled".into());
            }
            let path = file.path();
            if !path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("json"))
            {
                continue;
            }
            let name = file.file_name().to_string_lossy().to_string();
            let failed = |why: String| Entry {
                name: name
                    .rsplit_once('.')
                    .map_or(name.as_str(), |(s, _)| s)
                    .to_string(),
                file: name.clone(),
                cells: vec![String::new(); columns(&kind).len()],
                problem: Some(secrets::redact(&why)),
                ..Entry::default()
            };
            let size = file.metadata().map(|m| m.len()).unwrap_or(0);
            entries.push(if size > MAX_BYTES {
                failed(format!(
                    "{name} is larger than {} MB and was not read",
                    MAX_BYTES / 1024 / 1024
                ))
            } else {
                match std::fs::read_to_string(&path) {
                    Ok(text) => entry(&kind, &name, &text),
                    Err(e) => failed(format!("{name} could not be read: {e}")),
                }
            });
        }
        entries.sort_by_key(|e| e.name.to_lowercase());
        kinds.push((kind, entries));
    }
    Ok(Metadata { kinds })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_connection_is_its_identity_and_never_its_password() {
        let e = entry(
            CONNECTIONS,
            "warehouse.json",
            r#"{ "name": "warehouse", "rdbms": { "POSTGRESQL": {
                "databaseName": "sales", "pluginId": "POSTGRESQL", "accessType": 0,
                "hostname": "db.example.com", "port": "5432", "username": "hop",
                "password": "Encrypted 2be98afc86aa7f2e4cb79ce10df81abdc" } } }"#,
        );
        assert_eq!(e.name, "warehouse");
        assert_eq!(
            e.cells,
            ["POSTGRESQL", "db.example.com", "5432", "sales", "hop"]
        );
        assert_eq!(e.cells.len(), columns(CONNECTIONS).len());
        let c = e.connection.as_ref().expect("a connection");
        assert_eq!(
            (c.host.as_str(), c.port.as_str()),
            ("db.example.com", "5432")
        );
        assert!(
            !format!("{e:?}").contains("2be98afc"),
            "the encoded password is not kept"
        );
    }

    #[test]
    fn each_kind_fills_its_own_columns() {
        let run = entry(
            PIPELINE_RUN,
            "local.json",
            r#"{ "engineRunConfiguration": { "Local": { "rowset_size": "10000" } },
                 "name": "local", "description": "Runs here" }"#,
        );
        assert_eq!(run.cells, ["Local", "Runs here"]);
        assert_eq!(
            run.fields.text("engineRunConfiguration.Local.rowset_size"),
            Some("10000")
        );
        let set = entry(
            DATASETS,
            "customers.json",
            r#"{ "name": "customers", "base_filename": "customers.csv", "dataset_fields": [
                 { "field_name": "id" }, { "field_name": "name" } ] }"#,
        );
        assert_eq!(set.cells, ["customers.csv", "id, name"]);
        let test = entry(
            UNIT_TESTS,
            "load-test.json",
            r#"{ "name": "load test", "pipeline_filename": "./load.hpl", "test_type": "UNIT_TEST",
                 "trans_test_tweaks": [ { "tweak": "BYPASS_TRANSFORM" } ],
                 "golden_data_sets": [ {}, {} ] }"#,
        );
        assert_eq!(test.cells, ["./load.hpl", "Unit Test", "1", "2"]);
        // A kind this reader does not know is its file and its fields.
        let other = entry(
            "neo4j-connection",
            "graph.json",
            r#"{ "boltPort": "7687" }"#,
        );
        assert_eq!(other.name, "graph", "no name of its own: the file's");
        assert_eq!(other.cells, ["graph.json"]);
        assert_eq!(other.fields.text("boltPort"), Some("7687"));
    }

    #[test]
    fn a_broken_entry_is_listed_with_the_reason_and_no_password() {
        let e = entry(
            CONNECTIONS,
            "broken.json",
            r#"{ "password": "Encrypted 2be98afc86aa7f2e4cb79ce10df81abdc", "#,
        );
        assert_eq!(e.name, "broken");
        let why = e.problem.as_deref().expect("a reason");
        assert!(why.contains("not valid JSON"), "{why}");
        assert!(!format!("{e:?}").contains("2be98afc"));
        assert_eq!(e.cells.len(), columns(CONNECTIONS).len());
    }

    #[test]
    fn the_folder_is_read_kind_by_kind_and_entries_by_name() {
        let dir = tempfile::tempdir().expect("tempdir");
        let write = |rel: &str, text: &str| {
            let path = dir.path().join(rel);
            std::fs::create_dir_all(path.parent().expect("a parent")).expect("mkdir");
            std::fs::write(path, text).expect("write");
        };
        write("rdbms/zeta.json", r#"{ "name": "zeta" }"#);
        write("rdbms/Alpha.json", r#"{ "name": "Alpha" }"#);
        write("rdbms/notes.txt", "not an entry");
        write("dataset/.keep", "");
        let m = read(dir.path(), &|| false).expect("reads");
        let kinds: Vec<&str> = m.kinds.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(kinds, ["dataset", "rdbms"]);
        let names: Vec<&str> = m.entries("rdbms").iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["Alpha", "zeta"]);
        assert!(m.entries("dataset").is_empty());
        assert!(m.entries("nowhere").is_empty());
        assert_eq!(read(dir.path(), &|| true), Err("Cancelled".to_string()));
        // No metadata folder is no metadata, not an error.
        assert_eq!(
            read(&dir.path().join("none"), &|| false),
            Ok(Metadata::default())
        );
    }
}
