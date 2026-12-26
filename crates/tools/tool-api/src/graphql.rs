//! GraphQL (docs/tools/api-client.md, the GraphQL addendum): the body a
//! query and its variables make, the introspection query, and the schema
//! it answers with, indexed for the explorer.

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

/// What Fetch Schema asks. `TypeRef` goes seven deep, which is a
/// non-null list of non-null lists of a non-null type.
pub const INTROSPECTION: &str = "query IntrospectionQuery {
  __schema {
    queryType { name } mutationType { name } subscriptionType { name }
    types {
      kind name description
      fields(includeDeprecated: true) {
        name description isDeprecated deprecationReason
        args { name description defaultValue type { ...TypeRef } }
        type { ...TypeRef }
      }
      inputFields { name description defaultValue type { ...TypeRef } }
      enumValues(includeDeprecated: true) { name description isDeprecated deprecationReason }
      possibleTypes { name }
    }
  }
}
fragment TypeRef on __Type {
  kind name ofType { kind name ofType { kind name ofType { kind name ofType {
    kind name ofType { kind name ofType { kind name } }
  } } } }
}";

/// The JSON a GraphQL server takes. Empty variables are none; ones that
/// are not a JSON object are an error, with the parser's words.
pub fn body(query: &str, variables: &str) -> Result<String, String> {
    let mut out = Map::new();
    out.insert("query".into(), query.into());
    if !variables.trim().is_empty() {
        let v: Value = serde_json::from_str(variables).map_err(|e| e.to_string())?;
        if !v.is_object() {
            return Err("not a JSON object".into());
        }
        out.insert("variables".into(), v);
    }
    Ok(Value::Object(out).to_string())
}

/// The request body of Fetch Schema.
pub fn introspection_body() -> String {
    json!({ "operationName": "IntrospectionQuery", "query": INTROSPECTION }).to_string()
}

/// The messages in an answer's `errors`, which a server sends with a 200.
pub fn errors(answer: &Value) -> Vec<String> {
    let Some(list) = answer.get("errors").and_then(Value::as_array) else {
        return Vec::new();
    };
    list.iter()
        .map(|e| {
            let said = e.get("message").and_then(Value::as_str).unwrap_or_default();
            let path: Vec<String> = e
                .get("path")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .map(|p| p.as_str().map_or_else(|| p.to_string(), str::to_string))
                .collect();
            if path.is_empty() {
                said.to_string()
            } else {
                format!("{}: {said}", path.join("."))
            }
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Object,
    Interface,
    Union,
    Enum,
    Input,
    Scalar,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    pub name: String,
    /// As written in a schema: `[Order!]!`. Empty for an enum's value.
    pub ty: String,
    /// The type at its core, to open: `Order`.
    pub named: String,
    pub args: Vec<Field>,
    pub description: String,
    pub default: Option<String>,
    /// Why it should not be used; `Some("")` when no reason is given.
    pub deprecated: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Type {
    pub kind: Kind,
    pub description: String,
    /// Fields, an input's fields, an enum's values, or the types of a
    /// union or that implement an interface with no fields of its own.
    pub fields: Vec<Field>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Schema {
    /// Query, Mutation, Subscription, as far as there are any.
    pub roots: Vec<String>,
    /// The rest by name, the `__` types of introspection left out.
    pub types: BTreeMap<String, Type>,
}

fn text(v: &Value, key: &str) -> String {
    v.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .into()
}

fn list<'a>(v: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    v.get(key).and_then(Value::as_array).into_iter().flatten()
}

/// A type reference as written, and the name at its core.
fn type_ref(v: &Value) -> (String, String) {
    match v.get("kind").and_then(Value::as_str) {
        Some("NON_NULL") => {
            let (ty, named) = type_ref(&v["ofType"]);
            (format!("{ty}!"), named)
        }
        Some("LIST") => {
            let (ty, named) = type_ref(&v["ofType"]);
            (format!("[{ty}]"), named)
        }
        _ => {
            let name = text(v, "name");
            (name.clone(), name)
        }
    }
}

fn field(v: &Value) -> Field {
    let (ty, named) = type_ref(&v["type"]);
    Field {
        name: text(v, "name"),
        ty,
        named,
        args: list(v, "args").map(field).collect(),
        description: text(v, "description"),
        default: v
            .get("defaultValue")
            .and_then(Value::as_str)
            .map(str::to_string),
        deprecated: (v.get("isDeprecated") == Some(&Value::Bool(true)))
            .then(|| text(v, "deprecationReason")),
    }
}

impl Schema {
    /// Read an introspection answer. `None` when it holds no schema.
    pub fn read(answer: &Value) -> Option<Self> {
        let schema = answer.pointer("/data/__schema").filter(|s| s.is_object())?;
        let roots = ["queryType", "mutationType", "subscriptionType"]
            .iter()
            .filter_map(|k| schema.get(k)?.get("name")?.as_str().map(str::to_string))
            .collect();
        let types = list(schema, "types")
            .filter_map(|t| {
                let name = text(t, "name");
                let kind = match t.get("kind")?.as_str()? {
                    "OBJECT" => Kind::Object,
                    "INTERFACE" => Kind::Interface,
                    "UNION" => Kind::Union,
                    "ENUM" => Kind::Enum,
                    "INPUT_OBJECT" => Kind::Input,
                    _ => Kind::Scalar,
                };
                let from = match kind {
                    Kind::Input => "inputFields",
                    Kind::Enum => "enumValues",
                    Kind::Union => "possibleTypes",
                    _ => "fields",
                };
                let mut fields: Vec<Field> = list(t, from).map(field).collect();
                if kind == Kind::Union {
                    // Its members are types to open, not fields.
                    for f in &mut fields {
                        f.named = f.name.clone();
                    }
                }
                (!name.is_empty() && !name.starts_with("__")).then(|| {
                    let description = text(t, "description");
                    (
                        name,
                        Type {
                            kind,
                            description,
                            fields,
                        },
                    )
                })
            })
            .collect();
        Some(Self { roots, types })
    }

    /// The names of the types that match `needle` by their own name or a
    /// field's: the type of that name, then the names that hold it, then
    /// the types with such a field, roots first in each; all of them for an
    /// empty one.
    pub fn matching(&self, needle: &str) -> Vec<&str> {
        let needle = needle.trim().to_lowercase();
        let hit = |name: &str| {
            needle.is_empty()
                || name.to_lowercase().contains(&needle)
                || self.types.get(name).is_some_and(|t| {
                    t.fields
                        .iter()
                        .any(|f| f.name.to_lowercase().contains(&needle))
                })
        };
        let roots = self.roots.iter().map(String::as_str);
        let rest = self
            .types
            .keys()
            .map(String::as_str)
            .filter(|n| !self.roots.iter().any(|r| r == n));
        let mut out: Vec<&str> = roots.chain(rest).filter(|n| hit(n)).collect();
        out.sort_by_key(|n| {
            let name = n.to_lowercase();
            (name != needle, !name.contains(&needle))
        });
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_query_and_its_variables_make_the_body() {
        let made: Value =
            serde_json::from_str(&body("{ me { id } }", r#"{"n": 3}"#).expect("a body"))
                .expect("JSON");
        assert_eq!(
            made,
            json!({"query": "{ me { id } }", "variables": {"n": 3}})
        );
        assert_eq!(body("{a}", "  "), Ok(r#"{"query":"{a}"}"#.into()));
        assert!(body("{a}", "[1]").is_err() && body("{a}", "{n: 3}").is_err());
    }

    #[test]
    fn errors_say_where() {
        let answer = json!({"data": null, "errors": [
            {"message": "no such order", "path": ["orders", 2, "total"]},
            {"message": "slow down"}
        ]});
        assert_eq!(
            errors(&answer),
            ["orders.2.total: no such order", "slow down"]
        );
        assert!(errors(&json!({"data": {}})).is_empty());
    }

    #[test]
    fn an_introspection_answer_becomes_a_schema() {
        let named = |kind: &str, name: &str| json!({"kind": kind, "name": name});
        let not_null = |of: Value| json!({"kind": "NON_NULL", "name": null, "ofType": of});
        let many = |of: Value| json!({"kind": "LIST", "name": null, "ofType": of});
        let answer = json!({"data": {"__schema": {
            "queryType": {"name": "Root"}, "mutationType": null,
            "types": [
                {"kind": "OBJECT", "name": "Root", "fields": [{
                    "name": "orders", "description": "Newest first.",
                    "isDeprecated": true, "deprecationReason": "use feed",
                    "args": [{"name": "first", "defaultValue": "10", "type": named("SCALAR", "Int")}],
                    "type": not_null(many(not_null(named("OBJECT", "Order"))))
                }]},
                {"kind": "OBJECT", "name": "Order", "fields": []},
                {"kind": "UNION", "name": "Hit", "possibleTypes": [{"name": "Order"}]},
                {"kind": "ENUM", "name": "State", "enumValues": [{"name": "PAID"}]},
                {"kind": "INPUT_OBJECT", "name": "By", "inputFields": [
                    {"name": "id", "type": named("SCALAR", "ID")}]},
                {"kind": "OBJECT", "name": "__Type", "fields": []}
            ]
        }}});
        let s = Schema::read(&answer).expect("a schema");
        assert_eq!(s.roots, ["Root"]);
        let orders = &s.types["Root"].fields[0];
        assert_eq!(
            (orders.ty.as_str(), orders.named.as_str()),
            ("[Order!]!", "Order")
        );
        assert_eq!(orders.deprecated.as_deref(), Some("use feed"));
        assert_eq!(orders.args[0].default.as_deref(), Some("10"));
        assert_eq!(s.types["Hit"].fields[0].named, "Order");
        assert_eq!(s.types["State"].fields[0].name, "PAID");
        assert_eq!(s.types["By"].fields[0].ty, "ID");
        assert!(!s.types.contains_key("__Type"));
        assert_eq!(s.matching(""), ["Root", "By", "Hit", "Order", "State"]);
        assert_eq!(s.matching("paid"), ["State"]);
        // The type itself comes before a root with a field of that name.
        assert_eq!(s.matching("order").first(), Some(&"Order"));
        // Introspection switched off: errors, and no schema.
        assert!(Schema::read(&json!({"data": null, "errors": [{"message": "off"}]})).is_none());
    }
}
