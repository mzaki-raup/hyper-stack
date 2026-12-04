//! The CQL console's statement handling (docs/tools/nosql.md, *Cassandra /
//! ScyllaDB*: the CQL console): one statement, classified by its first
//! keyword before it is sent, the name a typed confirmation asks for, the
//! text History keeps, and completion from the schema.

pub use crate::store::Catalog;

/// What a statement does, by its first keyword.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    /// `SELECT`, `DESCRIBE`, `LIST`, `USE`: run at once.
    Read,
    /// `INSERT`, `UPDATE`, `DELETE`, `BATCH`: asked first.
    Write,
    /// `ALTER`, `CREATE`, `GRANT`, `REVOKE` and any keyword not known here:
    /// asked with a typed confirmation.
    Schema,
    /// `TRUNCATE`, `DROP`: a typed confirmation, and refused outright on a
    /// protected environment.
    Destroy,
}

/// A statement classified: its class, its first keyword, and the name a
/// typed confirmation asks for (the keyspace's or table's, as written).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Classified {
    pub class: Class,
    pub keyword: String,
    pub target: Option<String>,
}

/// The statement with its comments taken out (`--`, `//`, `/* … */`) and
/// strings kept whole, as the tokens the classifier reads.
fn tokens(statement: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut chars = statement.chars().peekable();
    let flush = |cur: &mut String, out: &mut Vec<String>| {
        if !cur.is_empty() {
            out.push(std::mem::take(cur));
        }
    };
    while let Some(c) = chars.next() {
        match c {
            '-' if chars.peek() == Some(&'-') => {
                flush(&mut cur, &mut out);
                for n in chars.by_ref() {
                    if n == '\n' {
                        break;
                    }
                }
            }
            '/' if chars.peek() == Some(&'/') => {
                flush(&mut cur, &mut out);
                for n in chars.by_ref() {
                    if n == '\n' {
                        break;
                    }
                }
            }
            '/' if chars.peek() == Some(&'*') => {
                flush(&mut cur, &mut out);
                chars.next();
                let mut prev = ' ';
                for n in chars.by_ref() {
                    if prev == '*' && n == '/' {
                        break;
                    }
                    prev = n;
                }
            }
            '\'' | '"' => {
                flush(&mut cur, &mut out);
                let mut s = String::from(c);
                while let Some(n) = chars.next() {
                    s.push(n);
                    if n == c {
                        // A doubled quote is one quote inside the string.
                        if chars.peek() == Some(&c) {
                            s.push(c);
                            chars.next();
                        } else {
                            break;
                        }
                    }
                }
                out.push(s);
            }
            c if c.is_whitespace() => flush(&mut cur, &mut out),
            ';' | '(' | ')' | ',' | '=' => {
                flush(&mut cur, &mut out);
                out.push(c.to_string());
            }
            c => cur.push(c),
        }
    }
    flush(&mut cur, &mut out);
    out
}

/// Exactly one statement: a `;` may end it, but nothing may follow.
pub fn one_statement(statement: &str) -> Result<(), String> {
    let t = tokens(statement);
    if t.is_empty() {
        return Err("there is no statement to run".into());
    }
    // A batch holds its statements' ; between BEGIN BATCH and APPLY BATCH.
    if t[0].eq_ignore_ascii_case("BEGIN") {
        return Ok(());
    }
    if let Some(i) = t.iter().position(|x| x == ";")
        && i + 1 < t.len()
    {
        return Err("the console runs one statement at a time: remove what follows the ;".into());
    }
    Ok(())
}

/// Classify a statement by its first keyword (comments and leading
/// whitespace skipped).
pub fn classify(statement: &str) -> Classified {
    let t = tokens(statement);
    let upper: Vec<String> = t.iter().map(|x| x.to_ascii_uppercase()).collect();
    let keyword = upper.first().cloned().unwrap_or_default();
    let class = match keyword.as_str() {
        "SELECT" | "DESCRIBE" | "DESC" | "LIST" | "USE" => Class::Read,
        "INSERT" | "UPDATE" | "DELETE" | "BATCH" | "BEGIN" | "APPLY" => Class::Write,
        "TRUNCATE" | "DROP" => Class::Destroy,
        _ => Class::Schema,
    };
    let target = match class {
        Class::Schema | Class::Destroy => target(&t, &upper),
        _ => None,
    };
    Classified {
        class,
        keyword,
        target,
    }
}

/// The object a DDL, `TRUNCATE`, `GRANT` or `REVOKE` names: after
/// `ON [KEYSPACE|TABLE]` for a permission, else the first word after the
/// verb, its kind (`TABLE`, `KEYSPACE`, …) and `IF [NOT] EXISTS`.
fn target(t: &[String], upper: &[String]) -> Option<String> {
    const KINDS: &[&str] = &[
        "TABLE",
        "COLUMNFAMILY",
        "KEYSPACE",
        "SCHEMA",
        "INDEX",
        "CUSTOM",
        "MATERIALIZED",
        "VIEW",
        "TYPE",
        "FUNCTION",
        "AGGREGATE",
        "ROLE",
        "USER",
        "TRIGGER",
        "ALL",
        "KEYSPACES",
        "OR",
        "REPLACE",
    ];
    let start = match upper.first().map(String::as_str) {
        Some("GRANT" | "REVOKE") => upper.iter().position(|w| w == "ON")? + 1,
        _ => 1,
    };
    let mut i = start;
    while let Some(w) = upper.get(i) {
        if KINDS.contains(&w.as_str()) || matches!(w.as_str(), "IF" | "NOT" | "EXISTS") {
            i += 1;
            continue;
        }
        break;
    }
    let name = t.get(i)?;
    if name == ";" || name == "(" {
        return None;
    }
    Some(name.replace('"', ""))
}

/// The statement as History keeps it: a `PASSWORD '…'` (a role's) is
/// masked, and every value the vault holds that appears in it.
pub fn for_history(statement: &str, secrets: &[String]) -> String {
    let masked = hs_core::secrets::redact(statement.trim(), secrets);
    let t = tokens(&masked);
    let upper: Vec<String> = t.iter().map(|x| x.to_ascii_uppercase()).collect();
    let mut out = masked.clone();
    for (i, w) in upper.iter().enumerate() {
        if w == "PASSWORD"
            && let Some(lit) = t.get(i + 1).filter(|x| x.starts_with('\''))
        {
            out = out.replace(lit.as_str(), "'***'");
        }
        if w == "PASSWORD"
            && t.get(i + 1).is_some_and(|x| x == "=")
            && let Some(lit) = t.get(i + 2).filter(|x| x.starts_with('\''))
        {
            out = out.replace(lit.as_str(), "'***'");
        }
    }
    out
}

/// What kind of thing a completion offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Column,
    Table,
    Keyspace,
    Function,
    Keyword,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub label: String,
    /// Text inserted (a quoted identifier when the name needs it).
    pub insert: String,
    pub kind: Kind,
    /// The table a column is in, the keyspace a table is in.
    pub detail: String,
}

/// The byte range of the word being typed (replaced on accept) and what
/// can go there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Completion {
    pub start: usize,
    pub end: usize,
    pub items: Vec<Candidate>,
}

pub const KEYWORDS: &[&str] = &[
    "SELECT",
    "FROM",
    "WHERE",
    "AND",
    "IN",
    "CONTAINS",
    "KEY",
    "LIMIT",
    "PER PARTITION LIMIT",
    "ORDER BY",
    "ASC",
    "DESC",
    "ALLOW FILTERING",
    "DISTINCT",
    "JSON",
    "INSERT",
    "INTO",
    "VALUES",
    "IF NOT EXISTS",
    "IF EXISTS",
    "UPDATE",
    "SET",
    "DELETE",
    "USING TTL",
    "USING TIMESTAMP",
    "BEGIN BATCH",
    "APPLY BATCH",
    "TRUNCATE",
    "DROP",
    "CREATE",
    "ALTER",
    "TABLE",
    "KEYSPACE",
    "INDEX",
    "TYPE",
    "MATERIALIZED VIEW",
    "PRIMARY KEY",
    "WITH",
    "GRANT",
    "REVOKE",
    "ON",
    "TO",
    "DESCRIBE",
    "LIST",
    "USE",
    "NULL",
    "TOKEN",
];

pub const FUNCTIONS: &[&str] = &[
    "now()",
    "uuid()",
    "toTimestamp(",
    "toDate(",
    "toUnixTimestamp(",
    "currentTimestamp()",
    "currentDate()",
    "dateOf(",
    "minTimeuuid(",
    "maxTimeuuid(",
    "token(",
    "ttl(",
    "writetime(",
    "count(*)",
    "min(",
    "max(",
    "sum(",
    "avg(",
    "blobAsText(",
    "textAsBlob(",
    "toJson(",
    "fromJson(",
    "cast(",
];

/// A name as it is typed: bare when CQL reads it unquoted to itself
/// (lowercase letters, digits, `_`), quoted otherwise.
pub fn name_for_cql(name: &str) -> String {
    let plain = name.chars().next().is_some_and(|c| c.is_ascii_lowercase())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    if plain {
        name.to_string()
    } else {
        super::cql::ident(name)
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '"'
}

/// The table a statement reads or writes: the name after `FROM`, `INTO`
/// or `UPDATE`, as `(keyspace, table)` (the keyspace `None` when not
/// written).
fn statement_table(statement: &str) -> Option<(Option<String>, String)> {
    let t = tokens(statement);
    let i = t
        .iter()
        .position(|w| matches!(w.to_ascii_uppercase().as_str(), "FROM" | "INTO" | "UPDATE"))?;
    let name = t.get(i + 1)?.replace('"', "");
    Some(match name.split_once('.') {
        Some((ks, table)) => (Some(ks.to_string()), table.to_string()),
        None => (None, name),
    })
}

/// What can go at `cursor` (a byte offset) in `statement`: after `FROM`,
/// `INTO`, `UPDATE`, `TABLE` or `TRUNCATE` the tables of the default
/// keyspace and the keyspaces; after `ks.` that keyspace's tables; after
/// `KEYSPACE` or `USE` the keyspaces; elsewhere the columns of the
/// statement's table, then functions and keywords. Matched by prefix,
/// ignoring case.
pub fn complete(statement: &str, cursor: usize, catalog: &Catalog, keyspace: &str) -> Completion {
    let cursor = cursor.min(statement.len());
    let before = &statement[..cursor];
    let start = before
        .char_indices()
        .rev()
        .take_while(|(_, c)| is_word(*c))
        .last()
        .map_or(cursor, |(i, _)| i);
    let word = before[start..].trim_matches('"').to_ascii_lowercase();
    let head = &before[..start];
    let mut items = Vec::new();
    let tables_of = |ks: &str, items: &mut Vec<Candidate>| {
        if let Some(tables) = catalog.get(ks) {
            for t in tables.keys() {
                items.push(Candidate {
                    label: t.clone(),
                    insert: name_for_cql(t),
                    kind: Kind::Table,
                    detail: ks.to_string(),
                });
            }
        }
    };
    let keyspaces = |items: &mut Vec<Candidate>| {
        for ks in catalog.keys() {
            items.push(Candidate {
                label: ks.clone(),
                insert: name_for_cql(ks),
                kind: Kind::Keyspace,
                detail: String::new(),
            });
        }
    };
    if let Some(q) = head.strip_suffix('.') {
        // `ks.` - the keyspace's tables.
        let ks: String = q
            .chars()
            .rev()
            .take_while(|c| is_word(*c))
            .collect::<String>()
            .chars()
            .rev()
            .collect::<String>()
            .replace('"', "");
        tables_of(&ks, &mut items);
    } else {
        let prev = head
            .split_whitespace()
            .last()
            .unwrap_or("")
            .to_ascii_uppercase();
        match prev.as_str() {
            "FROM" | "INTO" | "UPDATE" | "TABLE" | "TRUNCATE" => {
                tables_of(keyspace, &mut items);
                keyspaces(&mut items);
            }
            "KEYSPACE" | "USE" => keyspaces(&mut items),
            _ => {
                if let Some((ks, table)) = statement_table(statement) {
                    let ks = ks.unwrap_or_else(|| keyspace.to_string());
                    if let Some(cols) = catalog.get(&ks).and_then(|t| t.get(&table)) {
                        for c in cols {
                            items.push(Candidate {
                                label: c.clone(),
                                insert: name_for_cql(c),
                                kind: Kind::Column,
                                detail: table.clone(),
                            });
                        }
                    }
                }
                for f in FUNCTIONS {
                    items.push(Candidate {
                        label: (*f).to_string(),
                        insert: (*f).to_string(),
                        kind: Kind::Function,
                        detail: String::new(),
                    });
                }
                for k in KEYWORDS {
                    items.push(Candidate {
                        label: (*k).to_string(),
                        insert: (*k).to_string(),
                        kind: Kind::Keyword,
                        detail: String::new(),
                    });
                }
            }
        }
    }
    items.retain(|c| {
        c.label.to_ascii_lowercase().starts_with(&word) && c.label.to_ascii_lowercase() != word
    });
    Completion {
        start,
        end: cursor,
        items,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn class(s: &str) -> Class {
        classify(s).class
    }

    #[test]
    fn each_keyword_class_is_told_apart() {
        for s in [
            "SELECT * FROM t",
            "describe tables",
            "LIST ROLES",
            "use shop",
        ] {
            assert_eq!(class(s), Class::Read, "{s}");
        }
        for s in [
            "INSERT INTO t (k) VALUES (1)",
            "update t set a = 1 where k = 1",
            "DELETE FROM t WHERE k = 1",
            "BEGIN BATCH INSERT INTO t (k) VALUES (1); APPLY BATCH",
        ] {
            assert_eq!(class(s), Class::Write, "{s}");
        }
        for s in ["TRUNCATE t", "drop table t", "DROP KEYSPACE hstest"] {
            assert_eq!(class(s), Class::Destroy, "{s}");
        }
        for s in [
            "CREATE TABLE t (k int PRIMARY KEY)",
            "ALTER TABLE t ADD c int",
            "GRANT SELECT ON KEYSPACE shop TO reader",
            "REVOKE SELECT ON shop.t FROM reader",
            "UNKNOWNVERB x",
        ] {
            assert_eq!(class(s), Class::Schema, "{s}");
        }
    }

    #[test]
    fn comments_and_leading_whitespace_are_not_the_first_keyword() {
        assert_eq!(class("  \n\t SELECT 1"), Class::Read);
        assert_eq!(class("-- read it\nSELECT * FROM t"), Class::Read);
        assert_eq!(class("// SELECT\nDROP TABLE t"), Class::Destroy);
        assert_eq!(class("/* SELECT */ TRUNCATE t"), Class::Destroy);
        assert_eq!(
            class("/* a\n * b */\n  insert into t (k) values (1)"),
            Class::Write
        );
        // A keyword inside a string is text.
        assert_eq!(class("SELECT * FROM t WHERE a = 'DROP'"), Class::Read);
    }

    #[test]
    fn a_typed_confirmation_asks_for_the_object_named() {
        let t = |s: &str| classify(s).target;
        assert_eq!(t("TRUNCATE hstest.scratch"), Some("hstest.scratch".into()));
        assert_eq!(t("TRUNCATE TABLE scratch;"), Some("scratch".into()));
        assert_eq!(
            t("DROP TABLE IF EXISTS hstest.scratch"),
            Some("hstest.scratch".into())
        );
        assert_eq!(t("drop keyspace \"Hs\""), Some("Hs".into()));
        assert_eq!(
            t("CREATE TABLE IF NOT EXISTS hstest.s (k int PRIMARY KEY)"),
            Some("hstest.s".into())
        );
        assert_eq!(t("CREATE OR REPLACE FUNCTION f (x int)"), Some("f".into()));
        assert_eq!(
            t("GRANT SELECT ON KEYSPACE shop TO reader"),
            Some("shop".into())
        );
        assert_eq!(
            t("REVOKE MODIFY ON TABLE shop.t FROM reader"),
            Some("shop.t".into())
        );
        assert_eq!(t("SELECT * FROM t"), None);
    }

    #[test]
    fn the_console_runs_one_statement() {
        assert!(one_statement("SELECT * FROM t;").is_ok());
        assert!(one_statement("SELECT * FROM t WHERE a = 'x;y'").is_ok());
        assert!(one_statement("SELECT * FROM t; DROP TABLE t").is_err());
        assert!(one_statement("  -- nothing\n").is_err());
        // A batch is one statement, with a ; inside it.
        assert!(one_statement("BEGIN BATCH INSERT INTO t (k) VALUES (1); APPLY BATCH").is_ok());
    }

    #[test]
    fn history_keeps_the_statement_but_not_a_password() {
        let h = for_history(
            "  CREATE ROLE ops WITH PASSWORD = 'hunter2' AND LOGIN = true;",
            &[],
        );
        assert!(!h.contains("hunter2"), "{h}");
        assert!(h.contains("'***'"), "{h}");
        let h = for_history("ALTER ROLE ops WITH PASSWORD 'p@ss'", &[]);
        assert!(!h.contains("p@ss"), "{h}");
        let h = for_history(
            "SELECT * FROM t WHERE token = 'vault-value-123'",
            &["vault-value-123".into()],
        );
        assert!(!h.contains("vault-value-123"), "{h}");
    }

    fn catalog() -> Catalog {
        let mut c = Catalog::new();
        c.entry("shop".into()).or_default().insert(
            "orders_by_customer".into(),
            vec!["customer_id".into(), "placed_at".into(), "status".into()],
        );
        c.entry("shop".into())
            .or_default()
            .insert("products".into(), vec!["id".into(), "Name".into()]);
        c.entry("hstest".into())
            .or_default()
            .insert("orders".into(), vec!["customer_id".into()]);
        c
    }

    fn labels(s: &str, ks: &str) -> Vec<String> {
        complete(s, s.len(), &catalog(), ks)
            .items
            .into_iter()
            .map(|c| c.label)
            .collect()
    }

    #[test]
    fn completion_offers_keyspaces_tables_and_columns_by_position() {
        // A table after FROM: the default keyspace's tables, and keyspaces.
        let l = labels("SELECT * FROM ", "shop");
        assert!(l.contains(&"orders_by_customer".to_string()) && l.contains(&"hstest".to_string()));
        assert_eq!(labels("SELECT * FROM pro", "shop"), ["products"]);
        // After `ks.` that keyspace's tables.
        assert_eq!(labels("INSERT INTO hstest.", "shop"), ["orders"]);
        // After KEYSPACE or USE, keyspaces.
        assert_eq!(labels("USE hs", "shop"), ["hstest"]);
        // A column of the statement's table, by prefix.
        let s = "SELECT * FROM shop.orders_by_customer WHERE sta";
        assert_eq!(labels(s, "hstest"), ["status"]);
        // Functions and keywords where no table name is expected.
        assert!(
            labels("SELECT * FROM t WHERE x = to", "shop").contains(&"toTimestamp(".to_string())
        );
        assert!(labels("SEL", "shop").contains(&"SELECT".to_string()));
        // A name CQL would fold is offered quoted.
        let c = complete("SELECT N", 8, &Catalog::new(), "shop");
        assert!(
            c.items
                .iter()
                .all(|i| i.kind == Kind::Keyword || i.kind == Kind::Function)
        );
        let s = "SELECT * FROM products WHERE Na";
        let got = complete(s, s.len(), &catalog(), "shop");
        assert_eq!(got.items[0].insert, "\"Name\"");
        assert_eq!(got.start, s.len() - 2);
    }
}
