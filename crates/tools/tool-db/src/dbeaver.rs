//! Database connections out of a DBeaver `data-sources.json` (FEAT-0264).
//!
//! Only what that file says in the clear is read: a name, a folder, the
//! engine, host, port, database and, where DBeaver wrote one, the user.
//! DBeaver keeps passwords in another file, encrypted; it is never
//! opened, so an imported connection asks for its password when it is
//! first edited or used. A connection of an engine HyperStack has no
//! driver for is counted and left out.

use serde_json::Value;

use crate::driver::Engine;
use crate::profile::DbFields;

/// More connections than this in one file are left out.
pub const MAX_CONNECTIONS: usize = 2000;
/// A `data-sources.json` larger than this is not one.
pub const MAX_BYTES: u64 = 4 * 1024 * 1024;

/// One connection read from the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub name: String,
    /// DBeaver's folder path, as written (`Dev/Shop`), or empty.
    pub folder: String,
    pub fields: DbFields,
}

/// What a file held.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Import {
    pub connections: Vec<Found>,
    /// Connections of an engine there is no driver for, or with no name.
    pub skipped: usize,
}

/// Read the connections of a `data-sources.json`. An error is a file that
/// is not JSON or has no `connections` object.
pub fn parse(text: &str) -> Result<Import, String> {
    let root: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let all = root
        .get("connections")
        .and_then(Value::as_object)
        .ok_or_else(|| "no \"connections\" in the file".to_string())?;
    let mut out = Import::default();
    for c in all.values() {
        match found(c) {
            Some(f) if out.connections.len() < MAX_CONNECTIONS => out.connections.push(f),
            _ => out.skipped += 1,
        }
    }
    out.connections
        .sort_by_key(|f| (f.folder.to_lowercase(), f.name.to_lowercase()));
    Ok(out)
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("").trim()
}

/// The engine a provider and driver name: DBeaver's ids, not ours.
fn engine(provider: &str, driver: &str, url: &str) -> Option<Engine> {
    let all = format!("{provider} {driver} {url}").to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| all.contains(w));
    Some(if has(&["postgres"]) {
        Engine::Postgres
    } else if has(&["mysql", "mariadb"]) {
        Engine::Mysql
    } else if has(&["sqlserver", "mssql"]) {
        Engine::Mssql
    } else if has(&["clickhouse"]) {
        Engine::ClickHouse
    } else if has(&["duckdb"]) {
        Engine::DuckDb
    } else if has(&["sqlite"]) {
        Engine::Sqlite
    } else if has(&["oracle"]) {
        Engine::Oracle
    } else if has(&["db2"]) {
        Engine::Db2
    } else {
        return None;
    })
}

fn found(c: &Value) -> Option<Found> {
    let name = text(c, "name");
    let conf = c.get("configuration")?;
    let url = text(conf, "url");
    let engine = engine(text(c, "provider"), text(c, "driver"), url)?;
    if name.is_empty() {
        return None;
    }
    let mut fields = DbFields {
        engine: engine.id().to_string(),
        user: text(conf, "user").to_string(),
        ..Default::default()
    };
    // MariaDB is its own choice in the form, on the MySQL driver.
    if format!("{} {}", text(c, "provider"), text(c, "driver"))
        .to_lowercase()
        .contains("mariadb")
    {
        fields.engine = "mariadb".into();
    }
    let database = text(conf, "database");
    if engine.is_file() {
        fields.host.clear();
        fields.port = 0;
        fields.path = database.to_string();
        if fields.path.is_empty() {
            return None;
        }
    } else {
        let host = text(conf, "host");
        if host.is_empty() {
            return None;
        }
        fields.host = host.to_string();
        // DBeaver writes the port as text.
        fields.port = conf
            .get("port")
            .and_then(|p| match p {
                Value::String(s) => s.trim().parse().ok(),
                Value::Number(n) => n.as_u64().and_then(|n| u16::try_from(n).ok()),
                _ => None,
            })
            .unwrap_or_else(|| engine.default_port());
        fields.database = database.to_string();
    }
    Some(Found {
        name: name.to_string(),
        folder: text(c, "folder").to_string(),
        fields,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = r#"{
      "folders": { "Dev": {} },
      "connections": {
        "postgres-jdbc-1": {
          "provider": "postgresql", "driver": "postgres-jdbc", "name": "Shop",
          "save-password": true, "folder": "Dev",
          "configuration": { "host": "db.example.com", "port": "5433", "database": "shop",
            "url": "jdbc:postgresql://db.example.com:5433/shop", "user": "app",
            "password": "zq7-never-read", "auth-model": "native" }
        },
        "mariaDB-2": {
          "provider": "mysql", "driver": "mariaDB", "name": "Blog",
          "configuration": { "host": "localhost", "database": "blog",
            "url": "jdbc:mariadb://localhost:3306/blog" }
        },
        "sqlite_jdbc-3": {
          "provider": "generic", "driver": "sqlite_jdbc", "name": "Notes",
          "configuration": { "database": "D:/data/notes.db", "url": "jdbc:sqlite:D:/data/notes.db" }
        },
        "microsoft-4": {
          "provider": "sqlserver", "driver": "microsoft", "name": "Ledger",
          "configuration": { "host": "sql.example.com", "port": 1444, "database": "ledger" }
        },
        "mongo-5": {
          "provider": "mongodb", "driver": "mongo", "name": "Docs",
          "configuration": { "host": "localhost", "port": "27017" }
        },
        "postgres-jdbc-6": {
          "provider": "postgresql", "driver": "postgres-jdbc", "name": "",
          "configuration": { "host": "localhost" }
        }
      }
    }"#;

    #[test]
    fn a_file_of_several_engines_is_read_and_the_rest_counted() {
        let got = parse(FILE).unwrap();
        assert_eq!(got.skipped, 2, "MongoDB, and one with no name");
        let by = |n: &str| {
            got.connections
                .iter()
                .find(|f| f.name == n)
                .unwrap_or_else(|| panic!("{n} is read"))
        };
        let shop = by("Shop");
        assert_eq!(shop.folder, "Dev");
        assert_eq!(shop.fields.engine, "postgres");
        assert_eq!(shop.fields.host, "db.example.com");
        assert_eq!(shop.fields.port, 5433);
        assert_eq!(shop.fields.database, "shop");
        assert_eq!(shop.fields.user, "app");
        assert_eq!(shop.fields.password, "", "a password is never read");

        let blog = by("Blog");
        assert_eq!(blog.fields.engine, "mariadb");
        assert_eq!(blog.fields.port, 3306, "the engine's own port when none");

        let notes = by("Notes");
        assert_eq!(notes.fields.engine, "sqlite");
        assert_eq!(notes.fields.path, "D:/data/notes.db");
        assert_eq!((notes.fields.host.as_str(), notes.fields.port), ("", 0));

        let ledger = by("Ledger");
        assert_eq!(ledger.fields.engine, "mssql");
        assert_eq!(ledger.fields.port, 1444, "a port written as a number");

        assert_eq!(got.connections[0].name, "Blog", "by folder, then name");
    }

    #[test]
    fn what_is_not_a_data_sources_file_is_an_error_and_an_empty_one_is_empty() {
        assert!(parse("Host web").is_err());
        assert!(parse(r#"{"folders": {}}"#).is_err());
        assert_eq!(parse(r#"{"connections": {}}"#).unwrap(), Import::default());
    }
}
