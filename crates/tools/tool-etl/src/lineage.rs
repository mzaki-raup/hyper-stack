//! Lineage by table (docs/tools/etl.md §4.6a, FEAT-0247): which transforms
//! and actions of a project read or write a table. The tags are the ones
//! Hop's own `*Meta` classes write. What names a connection and cannot be
//! read is kept with the reason, so a missing table is never silent.

use std::collections::BTreeMap;

use roxmltree::Node;

use crate::hopfile::Kind;
use crate::project::Variable;
use crate::{secrets, sql_tables, vars};

/// How a transform or an action uses a table.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct How {
    pub reads: bool,
    pub writes: bool,
}

const READS: How = How {
    reads: true,
    writes: false,
};
const WRITES: How = How {
    reads: false,
    writes: true,
};
const BOTH: How = How {
    reads: true,
    writes: true,
};

/// Why the tables of a transform or an action are not known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// The name or the SQL comes with each row.
    FromField,
    /// The SQL is in a file.
    FromFile,
    /// The names come from the action before it.
    FromResult,
    /// The field that names the table is empty.
    Empty,
    /// The SQL names no table this reading knows of.
    NoTable,
    /// It has a connection, and its type is not one that is read here.
    Type,
    /// The whole file could not be read.
    File,
}

/// One use of a table, as its file has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Use {
    /// The transform's or the action's name.
    pub node: String,
    pub connection: String,
    pub table: String,
    pub how: How,
}

/// What one file uses.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Uses {
    pub known: Vec<Use>,
    pub unread: Vec<(String, Why)>,
}

/// Where a type keeps its table.
enum Source {
    /// `<schema>` and `<table>` of its own, under these names.
    Own(&'static str, &'static str),
    /// The same inside `<lookup>`.
    Lookup,
    Sql,
    /// `<custom_sql>` when `<is_custom_sql>` says so, else its own.
    OwnOrSql,
    /// Every `<field>` of `<fields>`.
    Fields,
    /// Never known before it runs.
    Never(Why),
}

fn known(kind: Kind, id: &str) -> Option<(How, Source)> {
    use Source::*;
    Some(match (kind, id) {
        (Kind::Pipeline, "TableInput" | "DBJoin") => (READS, Sql),
        (Kind::Pipeline, "ExecSql") => (WRITES, Sql),
        (Kind::Pipeline, "ExecSqlRow" | "DynamicSqlRow" | "TableCompare") => {
            (READS, Never(Why::FromField))
        }
        (Kind::Pipeline, "InsertUpdate" | "Update" | "Delete" | "SynchronizeAfterMerge") => {
            (WRITES, Lookup)
        }
        (Kind::Pipeline, "DBLookup") => (READS, Lookup),
        (Kind::Pipeline, "DimensionLookup" | "CombinationLookup") => (BOTH, Own("schema", "table")),
        (
            Kind::Pipeline,
            "TableOutput" | "PGBulkLoader" | "MySqlBulkLoader" | "VerticaBulkLoader"
            | "MonetDBBulkLoader" | "CrateDBBulkLoader",
        ) => (WRITES, Own("schema", "table")),
        // Hop writes the tag without its c.
        (Kind::Pipeline, "OraBulkLoader") => (WRITES, Own("shema", "table")),
        (Kind::Pipeline, "SnowflakeBulkLoader") => (WRITES, Own("target_schema", "target_table")),
        (Kind::Workflow, "SQL") => (WRITES, Sql),
        (Kind::Workflow, "TRUNCATE_TABLES") => (WRITES, Fields),
        (Kind::Workflow, "TABLE_EXISTS" | "COLUMNS_EXIST") => {
            (READS, Own("schemaname", "tablename"))
        }
        (Kind::Workflow, "WAIT_FOR_SQL" | "EVAL_TABLE_CONTENT") => (READS, OwnOrSql),
        _ => return None,
    })
}

fn child<'a, 'i>(n: Node<'a, 'i>, tag: &str) -> Option<Node<'a, 'i>> {
    n.children().find(|c| c.has_tag_name(tag))
}

/// The text of `n`'s child `tag` with the project's variables put in. A
/// secret variable never is, and an encoded password reads as empty (§6).
fn text(n: Node, tag: &str, variables: &[Variable]) -> String {
    let raw = child(n, tag).and_then(|c| c.text()).unwrap_or_default();
    let put_in = vars::resolve(raw.trim(), variables);
    if secrets::holds_encoded(&put_in) {
        return String::new();
    }
    put_in
}

fn yes(n: Node, tag: &str) -> Option<bool> {
    let raw = child(n, tag)?.text()?.trim().to_string();
    Some(raw.eq_ignore_ascii_case("Y") || raw.eq_ignore_ascii_case("true"))
}

/// What the transform or the action `n` uses, added to `out`. `variables`
/// hold no secret ([`open`]).
pub(crate) fn read(kind: Kind, n: Node, variables: &[Variable], out: &mut Uses) {
    let get = |tag: &str| text(n, tag, variables);
    let node = get("name");
    if node.is_empty() {
        return;
    }
    let connection = get("connection");
    let Some((mut how, source)) = known(kind, &get("type")) else {
        if !connection.is_empty() {
            out.unread.push((node, Why::Type));
        }
        return;
    };
    // A dimension is written unless it is only looked up.
    if yes(n, "update") == Some(false) && how == BOTH {
        how = READS;
    }
    let mut unread = |why| out.unread.push((node.clone(), why));
    let mut names: Vec<(String, How)> = Vec::new();
    let named = |holder: Node, schema: &str, table: &str| {
        let (schema, table) = (
            text(holder, schema, variables),
            text(holder, table, variables),
        );
        match (schema.is_empty(), table.is_empty()) {
            (_, true) => None,
            (true, _) => Some(table),
            _ => Some(format!("{schema}.{table}")),
        }
    };
    let source = match source {
        Source::OwnOrSql if yes(n, "is_custom_sql") == Some(true) => Source::Sql,
        Source::OwnOrSql => Source::Own("schemaname", "tablename"),
        other => other,
    };
    match source {
        Source::Never(why) => return unread(why),
        Source::Own(..) | Source::Lookup if yes(n, "tablename_in_field") == Some(true) => {
            return unread(Why::FromField);
        }
        Source::Own(schema, table) => names.extend(named(n, schema, table).map(|t| (t, how))),
        Source::Lookup => names.extend(
            child(n, "lookup")
                .and_then(|l| named(l, "schema", "table"))
                .map(|t| (t, how)),
        ),
        Source::Fields => {
            if yes(n, "arg_from_previous") == Some(true) {
                return unread(Why::FromResult);
            }
            let items = child(n, "fields").into_iter().flat_map(|f| f.children());
            names.extend(
                items
                    .filter(|c| c.has_tag_name("field"))
                    .filter_map(|f| named(f, "schemaname", "name"))
                    .map(|t| (t, how)),
            );
        }
        Source::Sql | Source::OwnOrSql => {
            if yes(n, "sql_from_file").or(yes(n, "sqlfromfile")) == Some(true) {
                return unread(Why::FromFile);
            }
            let sql = match get("sql") {
                s if s.is_empty() => get("custom_sql"),
                s => s,
            };
            if sql.is_empty() {
                return unread(Why::Empty);
            }
            names.extend(
                sql_tables::tables(&sql)
                    .into_iter()
                    .map(|t| (t.table, if t.writes { WRITES } else { READS })),
            );
            if names.is_empty() {
                return unread(Why::NoTable);
            }
        }
    }
    if names.is_empty() {
        return unread(Why::Empty);
    }
    out.known.extend(names.into_iter().map(|(table, how)| Use {
        node: node.clone(),
        connection: connection.clone(),
        table,
        how,
    }));
}

/// The variables that may be put into a name: a secret one's value would
/// otherwise be read on the page.
pub fn open(variables: &[Variable]) -> Vec<Variable> {
    variables
        .iter()
        .filter(|v| !v.withheld && !secrets::is_secret_key(&v.name))
        .cloned()
        .collect()
}

/// One transform or action that uses a table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    /// The file, by its path from the project's folder.
    pub file: String,
    pub node: String,
    pub how: How,
}

/// A table of one connection, with everything that uses it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Table {
    pub name: String,
    pub connection: String,
    pub places: Vec<Place>,
}

/// The whole project's.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Lineage {
    /// By name, then by connection.
    pub tables: Vec<Table>,
    /// The file, the transform or action (none for a whole file), and why.
    pub unread: Vec<(String, String, Why)>,
}

impl Lineage {
    /// Put the files' uses together. A name is one table whatever its case,
    /// and the same name on two connections is two.
    pub(crate) fn of(files: impl Iterator<Item = (String, Option<Uses>)>) -> Lineage {
        let mut tables: BTreeMap<(String, String), Table> = BTreeMap::new();
        let mut unread = Vec::new();
        for (file, uses) in files {
            let Some(uses) = uses else {
                unread.push((file, String::new(), Why::File));
                continue;
            };
            for u in uses.known {
                let table = tables
                    .entry((u.table.to_lowercase(), u.connection.clone()))
                    .or_insert_with(|| Table {
                        name: u.table,
                        connection: u.connection,
                        places: Vec::new(),
                    });
                match table.places.last_mut() {
                    // A SQL text that reads and writes it is one place.
                    Some(p) if p.file == file && p.node == u.node => {
                        p.how.reads |= u.how.reads;
                        p.how.writes |= u.how.writes;
                    }
                    _ => table.places.push(Place {
                        file: file.clone(),
                        node: u.node,
                        how: u.how,
                    }),
                }
            }
            unread.extend(uses.unread.into_iter().map(|(n, w)| (file.clone(), n, w)));
        }
        Lineage {
            tables: tables.into_values().collect(),
            unread,
        }
    }
}

#[cfg(test)]
#[path = "lineage_tests.rs"]
mod tests;
