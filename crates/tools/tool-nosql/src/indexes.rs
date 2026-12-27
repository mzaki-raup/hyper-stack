//! New Index and Drop (docs/tools/nosql.md, the FEAT-0207 addendum): one
//! form for every store, and the command each store makes of it. The
//! dialog shows that command before it runs, from the same functions.

use serde_json::json;

use crate::cassandra::cql;
use crate::store::{ContainerRef, StoreKind};

/// One field of an index, in its place.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IndexField {
    pub name: String,
    pub descending: bool,
}

/// What the New Index form holds. A store reads only what it has:
/// [`StoreKind`]'s form shows no other field.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IndexSpec {
    /// Empty for the name the store gives.
    pub name: String,
    pub fields: Vec<IndexField>,
    pub unique: bool,
    pub sparse: bool,
    /// Seconds after which a document whose date field is older goes.
    pub ttl_secs: Option<u32>,
    /// A filter as JSON; empty for every document.
    pub partial: String,
}

/// Why a form makes no command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    NoField,
    /// CouchDB sorts an index one way.
    OneDirection,
    /// MongoDB expires documents by one date field.
    TtlOneField,
    /// The partial filter is not a JSON object; the reason.
    Partial(String),
}

impl Problem {
    pub fn key(&self) -> &'static str {
        match self {
            Problem::NoField => "nosql-index-needs-field",
            Problem::OneDirection => "nosql-index-one-direction",
            Problem::TtlOneField => "nosql-index-ttl-one-field",
            Problem::Partial(_) => "nosql-index-bad-partial",
        }
    }
}

impl IndexSpec {
    /// The fields with a name, trimmed.
    fn named(&self) -> Result<Vec<(&str, bool)>, Problem> {
        let out: Vec<_> = self
            .fields
            .iter()
            .map(|f| (f.name.trim(), f.descending))
            .filter(|(n, _)| !n.is_empty())
            .collect();
        if out.is_empty() {
            return Err(Problem::NoField);
        }
        Ok(out)
    }

    /// The name typed, else one of the fields and their direction, as
    /// MongoDB's shell makes it: `status_1_at_-1`. CouchDB's own is a hash,
    /// which nobody could type to drop it.
    fn name_or_made(&self, fields: &[(&str, bool)]) -> String {
        match self.name.trim() {
            "" => fields
                .iter()
                .map(|(n, down)| format!("{n}_{}", if *down { -1 } else { 1 }))
                .collect::<Vec<_>>()
                .join("_"),
            name => name.to_string(),
        }
    }

    fn partial(&self) -> Result<Option<serde_json::Value>, Problem> {
        if self.partial.trim().is_empty() {
            return Ok(None);
        }
        crate::store::parse_object(&self.partial, "partial filter")
            .map(|m| Some(m.into()))
            .map_err(|e| Problem::Partial(e.message))
    }

    /// The command the store runs, as its own shell or console would take
    /// it.
    pub fn preview(&self, kind: StoreKind, c: &ContainerRef) -> Result<String, Problem> {
        match kind {
            StoreKind::Mongo => {
                let (keys, options) = mongo_parts(self)?;
                // By hand: the order of the fields is the index's meaning,
                // and a JSON map may sort them.
                let keys: Vec<String> = keys
                    .iter()
                    .map(|(n, d)| format!("{}: {d}", json!(n)))
                    .collect();
                let options: Vec<String> =
                    options.iter().map(|(k, v)| format!("{k}: {v}")).collect();
                Ok(format!(
                    "db.getCollection({}).createIndex({{ {} }}, {{ {} }})",
                    json!(c.name),
                    keys.join(", "),
                    options.join(", ")
                ))
            }
            StoreKind::Couch => Ok(format!("POST /{}/_index\n{}", c.name, couch_body(self)?)),
            StoreKind::Cassandra => cassandra_statement(self, c),
            StoreKind::Qdrant | StoreKind::Dynamo => Err(Problem::NoField),
        }
    }
}

type MongoKeys = Vec<(String, i32)>;
type MongoOptions = Vec<(&'static str, serde_json::Value)>;

/// The keys in their order, and the options with the name first.
pub fn mongo_parts(spec: &IndexSpec) -> Result<(MongoKeys, MongoOptions), Problem> {
    let fields = spec.named()?;
    // The server wants a name.
    let name = spec.name_or_made(&fields);
    let keys: MongoKeys = fields
        .into_iter()
        .map(|(n, down)| (n.to_string(), if down { -1 } else { 1 }))
        .collect();
    if spec.ttl_secs.is_some() && keys.len() > 1 {
        return Err(Problem::TtlOneField);
    }
    let mut options: MongoOptions = vec![("name", json!(name))];
    if spec.unique {
        options.push(("unique", json!(true)));
    }
    if spec.sparse {
        options.push(("sparse", json!(true)));
    }
    if let Some(secs) = spec.ttl_secs {
        options.push(("expireAfterSeconds", json!(secs)));
    }
    if let Some(filter) = spec.partial()? {
        options.push(("partialFilterExpression", filter));
    }
    Ok((keys, options))
}

/// The body of `POST /<db>/_index`.
pub fn couch_body(spec: &IndexSpec) -> Result<serde_json::Value, Problem> {
    let fields = spec.named()?;
    let down = fields[0].1;
    if fields.iter().any(|(_, d)| *d != down) {
        return Err(Problem::OneDirection);
    }
    let order = if down { "desc" } else { "asc" };
    let name = spec.name_or_made(&fields);
    let fields: Vec<_> = fields.iter().map(|(n, _)| json!({ *n: order })).collect();
    let mut body = json!({ "index": { "fields": fields }, "name": name, "type": "json" });
    if let Some(filter) = spec.partial()? {
        body["index"]["partial_filter_selector"] = filter;
    }
    Ok(body)
}

/// What drops a Mango index: its design document and its name. `None` for
/// `_all_docs`, which is the database itself.
pub fn couch_handle(index: &serde_json::Value) -> Option<String> {
    let text = |key: &str| index.get(key).and_then(|v| v.as_str());
    let ddoc = text("ddoc")?;
    let ddoc = ddoc.strip_prefix("_design/").unwrap_or(ddoc);
    let part = |s: &str| crate::couch::encode_id(s);
    Some(format!(
        "{}/{}/{}",
        part(ddoc),
        text("type").unwrap_or("json"),
        part(text("name")?)
    ))
}

/// `CREATE INDEX` on one column.
pub fn cassandra_statement(spec: &IndexSpec, c: &ContainerRef) -> Result<String, Problem> {
    let (column, _) = spec.named()?[0];
    let name = match spec.name.trim() {
        "" => String::new(),
        name => format!("{} ", cql::ident(name)),
    };
    Ok(format!(
        "CREATE INDEX {name}ON {}.{} ({})",
        cql::ident(&c.database),
        cql::ident(&c.name),
        cql::ident(column)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(fields: &[(&str, bool)]) -> IndexSpec {
        IndexSpec {
            fields: fields
                .iter()
                .map(|(n, d)| IndexField {
                    name: n.to_string(),
                    descending: *d,
                })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn a_mongo_index_keeps_its_fields_in_order() {
        let c = ContainerRef::new("shop", "orders");
        let mut s = spec(&[("status", false), ("createdAt", true), (" ", false)]);
        s.unique = true;
        s.sparse = true;
        assert_eq!(
            s.preview(StoreKind::Mongo, &c).unwrap(),
            r#"db.getCollection("orders").createIndex({ "status": 1, "createdAt": -1 }, { name: "status_1_createdAt_-1", unique: true, sparse: true })"#
        );
        s.ttl_secs = Some(60);
        assert_eq!(mongo_parts(&s), Err(Problem::TtlOneField));
        s.fields.truncate(1);
        s.partial = r#"{"total": {"$gt": 5}}"#.into();
        let (_, options) = mongo_parts(&s).unwrap();
        assert_eq!(options[3], ("expireAfterSeconds", json!(60)));
        assert_eq!(options[4].1, json!({"total": {"$gt": 5}}));
        s.partial = "[1]".into();
        assert!(matches!(mongo_parts(&s), Err(Problem::Partial(_))));
        assert_eq!(mongo_parts(&spec(&[("", false)])), Err(Problem::NoField));
    }

    #[test]
    fn a_mango_index_sorts_one_way() {
        let mut s = spec(&[("status", true), ("at", true)]);
        s.name = "by-status".into();
        assert_eq!(
            couch_body(&s).unwrap(),
            json!({
                "index": {"fields": [{"status": "desc"}, {"at": "desc"}]},
                "name": "by-status",
                "type": "json"
            })
        );
        // With no name typed, one that can be typed to drop it.
        s.name.clear();
        assert_eq!(couch_body(&s).unwrap()["name"], "status_-1_at_-1");
        s.fields[1].descending = false;
        assert_eq!(couch_body(&s), Err(Problem::OneDirection));
    }

    #[test]
    fn the_database_itself_is_no_index_to_drop() {
        let all = json!({"ddoc": null, "name": "_all_docs", "type": "special"});
        assert_eq!(couch_handle(&all), None);
        let one = json!({"ddoc": "_design/a1", "name": "by status", "type": "json"});
        assert_eq!(couch_handle(&one).as_deref(), Some("a1/json/by%20status"));
    }

    #[test]
    fn a_cassandra_index_quotes_every_name() {
        let c = ContainerRef::new("shop", "Orders");
        let mut s = spec(&[("we\"ird", false)]);
        assert_eq!(
            cassandra_statement(&s, &c).unwrap(),
            r#"CREATE INDEX ON "shop"."Orders" ("we""ird")"#
        );
        s.name = "by_it".into();
        assert!(
            cassandra_statement(&s, &c)
                .unwrap()
                .starts_with(r#"CREATE INDEX "by_it" ON "#)
        );
    }
}
