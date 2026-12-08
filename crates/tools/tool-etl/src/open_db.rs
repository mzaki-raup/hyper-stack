//! Open in Database (docs/tools/etl.md §4.5, §6): which saved Database
//! connection a Hop connection is. Identity only - engine, host, port and
//! database, with the project's variables put in - so neither Hop's
//! username nor its password is read here.

use hs_core::connections::ConnectionProfile;

use crate::metadata::Connection;
use crate::project::Variable;
use crate::vars;

/// The Database tool's engine names a Hop database plugin can be.
fn engines(plugin: &str) -> &'static [&'static str] {
    match plugin.trim().to_ascii_uppercase().as_str() {
        "POSTGRESQL" | "POSTGRES" => &["postgres"],
        "MYSQL" | "MARIADB" => &["mysql", "mariadb"],
        "MSSQL" | "MSSQLNATIVE" => &["mssql"],
        "ORACLE" => &["oracle"],
        "CLICKHOUSE" => &["clickhouse"],
        "SQLITE" => &["sqlite"],
        "DUCKDB" => &["duckdb"],
        "DB2" => &["db2"],
        _ => &[],
    }
}

/// The ids of the saved `db` connections that are `connection`, in the
/// order they are saved. One is the match; none or several leaves the
/// choice to the Database tab's picker.
pub fn candidates(
    connection: &Connection,
    variables: &[Variable],
    profiles: &[ConnectionProfile],
) -> Vec<String> {
    let put_in = |text: &str| vars::resolve(text, variables);
    hs_core::connections::matching_db(
        engines(&connection.engine),
        &put_in(&connection.host),
        &put_in(&connection.port),
        &put_in(&connection.database),
        profiles,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(id: &str, engine: &str, host: &str, port: i64, database: &str) -> ConnectionProfile {
        let mut db = toml::Table::new();
        db.insert("engine".into(), engine.into());
        db.insert("host".into(), host.into());
        db.insert("port".into(), port.into());
        db.insert("database".into(), database.into());
        let mut fields = toml::Table::new();
        fields.insert("db".into(), toml::Value::Table(db));
        ConnectionProfile {
            id: id.into(),
            name: id.into(),
            kind: "db".into(),
            fields,
            ..ConnectionProfile::default()
        }
    }

    fn hop(engine: &str, host: &str, port: &str, database: &str) -> Connection {
        Connection {
            engine: engine.into(),
            host: host.into(),
            port: port.into(),
            database: database.into(),
            username: "hop".into(),
        }
    }

    #[test]
    fn the_host_is_compared_without_case_and_loopback_is_localhost() {
        let profiles = [
            profile("a", "postgres", "db.example.com", 5432, "sales"),
            profile("b", "postgres", "127.0.0.1", 5432, "hop"),
        ];
        assert_eq!(
            candidates(
                &hop("POSTGRESQL", "DB.Example.COM", "5432", "sales"),
                &[],
                &profiles
            ),
            ["a"]
        );
        assert_eq!(
            candidates(
                &hop("POSTGRESQL", "localhost", "5432", "hop"),
                &[],
                &profiles
            ),
            ["b"]
        );
    }

    #[test]
    fn none_and_several_are_both_told() {
        let profiles = [
            profile("a", "postgres", "h", 5432, "sales"),
            profile("b", "postgres", "h", 5432, ""),
            profile("c", "mysql", "h", 3306, "sales"),
        ];
        assert_eq!(
            candidates(&hop("POSTGRESQL", "h", "5432", "sales"), &[], &profiles),
            ["a", "b"],
            "a profile with no database name fits any"
        );
        assert!(candidates(&hop("POSTGRESQL", "h", "5433", "sales"), &[], &profiles).is_empty());
        assert!(
            candidates(&hop("POSTGRESQL", "other", "5432", "sales"), &[], &profiles).is_empty()
        );
        // A plugin the Database tool has no engine for, and a connection
        // with no host (a manual URL), match nothing.
        assert!(candidates(&hop("NEO4J", "h", "5432", "sales"), &[], &profiles).is_empty());
        assert!(candidates(&hop("POSTGRESQL", "", "5432", "sales"), &[], &profiles).is_empty());
        assert_eq!(
            candidates(&hop("MARIADB", "h", "3306", "sales"), &[], &profiles),
            ["c"]
        );
    }

    #[test]
    fn the_projects_variables_are_put_in_before_matching() {
        let profiles = [profile("a", "postgres", "db.example.com", 5432, "sales")];
        let variables = [
            Variable {
                name: "DB_HOST".into(),
                value: "db.example.com".into(),
                ..Variable::default()
            },
            Variable {
                name: "DB_PORT".into(),
                value: "5432".into(),
                ..Variable::default()
            },
        ];
        let c = hop("POSTGRESQL", "${DB_HOST}", "${DB_PORT}", "sales");
        assert_eq!(candidates(&c, &variables, &profiles), ["a"]);
        // An unset variable is no host anyone saved.
        assert!(candidates(&c, &[], &profiles).is_empty());
    }
}
