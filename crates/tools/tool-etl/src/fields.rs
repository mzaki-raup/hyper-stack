//! A node's or a metadata entry's own fields, read generically (docs/tools/
//! etl.md §4.4, §4.5): every leaf of its XML or JSON as a name and a value,
//! so a type this activity has never heard of still shows what it carries.
//! The secret rules (§6) are applied here, while the file is parsed: a
//! value holding Hop's encoded password is dropped and only its place is
//! kept, so it never reaches the model the screens, the assistant or a
//! cache hold.

use crate::secrets;

/// The most fields one node or entry keeps; the rest are counted. A data
/// grid can carry thousands of cells.
pub const MAX_FIELDS: usize = 400;

/// A field's value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Text(String),
    /// A value that is never shown: Hop's encoded password, or a
    /// connection's password whatever it holds. It was dropped in parsing.
    Withheld,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    /// The path of names to the leaf: `fields.field[2].name`.
    pub key: String,
    pub value: Value,
    /// The key names a secret by the whole-word rule: masked until revealed.
    pub secret: bool,
}

/// The fields in the file's order, and how many were left out past
/// [`MAX_FIELDS`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Fields {
    pub list: Vec<Field>,
    pub left_out: usize,
}

impl Fields {
    fn push(&mut self, key: String, text: &str, withhold: bool) {
        if self.list.len() >= MAX_FIELDS {
            self.left_out += 1;
            return;
        }
        let value = if withhold || secrets::holds_encoded(text) {
            Value::Withheld
        } else {
            Value::Text(text.to_string())
        };
        self.list.push(Field {
            secret: secrets::is_secret_key(&key),
            key,
            value,
        });
    }

    /// The text of the field `key`, when it is there and shown.
    pub fn text(&self, key: &str) -> Option<&str> {
        self.list
            .iter()
            .find(|f| f.key == key)
            .and_then(|f| match &f.value {
                Value::Text(t) => Some(t.as_str()),
                Value::Withheld => None,
            })
    }
}

fn join(prefix: &str, name: &str) -> String {
    if prefix.is_empty() {
        name.to_string()
    } else {
        format!("{prefix}.{name}")
    }
}

fn xml_walk(node: roxmltree::Node, prefix: &str, skip: &[&str], out: &mut Fields) {
    use std::collections::HashMap;
    // How many siblings share each name, counted once: a data grid has
    // thousands of rows of one name.
    let mut total: HashMap<&str, usize> = HashMap::new();
    for child in node.children().filter(|c| c.is_element()) {
        *total.entry(child.tag_name().name()).or_default() += 1;
    }
    let mut seen: HashMap<&str, usize> = HashMap::new();
    for child in node.children().filter(|c| c.is_element()) {
        let tag = child.tag_name().name();
        if prefix.is_empty() && skip.contains(&tag) {
            continue;
        }
        // A name used by several siblings is numbered, from one.
        let nth = seen.entry(tag).or_default();
        *nth += 1;
        let name = if total.get(tag).copied().unwrap_or(1) > 1 {
            format!("{tag}[{nth}]")
        } else {
            tag.to_string()
        };
        let key = join(prefix, &name);
        if child.children().any(|c| c.is_element()) {
            xml_walk(child, &key, skip, out);
        } else if let Some(text) = child.text().map(str::trim).filter(|t| !t.is_empty()) {
            out.push(key, text, false);
        }
    }
}

/// Every leaf under `node` that holds text, by its path. `skip` names the
/// node's own children that are shown elsewhere (its name, its type, its
/// place).
pub fn from_xml(node: roxmltree::Node, skip: &[&str]) -> Fields {
    let mut out = Fields::default();
    xml_walk(node, "", skip, &mut out);
    out
}

fn json_walk(
    value: &serde_json::Value,
    prefix: &str,
    withhold: &dyn Fn(&str) -> bool,
    out: &mut Fields,
) {
    use serde_json::Value as J;
    match value {
        J::Object(map) => {
            for (name, v) in map {
                json_walk(v, &join(prefix, name), withhold, out);
            }
        }
        J::Array(items) => {
            for (i, v) in items.iter().enumerate() {
                json_walk(v, &format!("{prefix}[{}]", i + 1), withhold, out);
            }
        }
        J::Null => {}
        J::String(text) => {
            if !text.trim().is_empty() {
                out.push(prefix.to_string(), text.trim(), withhold(prefix));
            }
        }
        other => out.push(prefix.to_string(), &other.to_string(), withhold(prefix)),
    }
}

/// Every scalar of a JSON document by its path. `withhold` says which keys
/// are never shown whatever they hold (a connection's `password`).
pub fn from_json(value: &serde_json::Value, withhold: &dyn Fn(&str) -> bool) -> Fields {
    let mut out = Fields::default();
    json_walk(value, "", withhold, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const ENCODED: &str = "Encrypted 2be98afc86aa7f2e4cb79ce10df81abdc";

    fn keys(f: &Fields) -> Vec<&str> {
        f.list.iter().map(|x| x.key.as_str()).collect()
    }

    #[test]
    fn a_transforms_fields_are_its_leaves_by_their_path() {
        let text = format!(
            r#"<transform>
  <name>Read</name><type>SomethingNew</type><description/>
  <connection>warehouse</connection>
  <sql>SELECT 1</sql>
  <fields>
    <field><name>id</name><type>Integer</type></field>
    <field><name>desc</name><type>String</type><format/></field>
  </fields>
  <auth_password>{ENCODED}</auth_password>
  <proxy_password>${{PROXY_PASSWORD}}</proxy_password>
  <GUI><xloc>1</xloc><yloc>2</yloc></GUI>
</transform>"#
        );
        let doc = roxmltree::Document::parse(&text).expect("xml");
        let f = from_xml(doc.root_element(), &["name", "type", "description", "GUI"]);
        assert_eq!(
            keys(&f),
            [
                "connection",
                "sql",
                "fields.field[1].name",
                "fields.field[1].type",
                "fields.field[2].name",
                "fields.field[2].type",
                "auth_password",
                "proxy_password"
            ],
            "the node's own name, type and place are left out; a field's own name is kept"
        );
        assert_eq!(f.text("sql"), Some("SELECT 1"));
        // The encoded password is dropped; a reference is kept and masked.
        let auth = &f.list[6];
        assert_eq!(auth.value, Value::Withheld);
        assert_eq!(f.text("auth_password"), None);
        let proxy = &f.list[7];
        assert!(proxy.secret);
        assert_eq!(proxy.value, Value::Text("${PROXY_PASSWORD}".into()));
        assert!(!f.list[0].secret);
        assert!(!format!("{f:?}").contains("2be98afc"));
    }

    #[test]
    fn a_json_documents_scalars_are_its_fields() {
        let v: serde_json::Value = serde_json::from_str(&format!(
            r#"{{ "name": "warehouse", "rdbms": {{ "POSTGRESQL": {{
                "hostname": "localhost", "port": "5432", "accessType": 0,
                "password": "{ENCODED}", "manualUrl": "", "attributes": {{ "a": null }},
                "extra": [ "x", true ] }} }} }}"#
        ))
        .expect("json");
        let f = from_json(&v, &|key| key.ends_with(".password"));
        assert_eq!(f.text("rdbms.POSTGRESQL.hostname"), Some("localhost"));
        assert_eq!(f.text("rdbms.POSTGRESQL.accessType"), Some("0"));
        assert_eq!(f.text("rdbms.POSTGRESQL.extra[2]"), Some("true"));
        assert!(
            !keys(&f).contains(&"rdbms.POSTGRESQL.manualUrl"),
            "an empty value is left out"
        );
        let password = f
            .list
            .iter()
            .find(|x| x.key == "rdbms.POSTGRESQL.password")
            .expect("its place is kept");
        assert_eq!(password.value, Value::Withheld);
        assert!(!format!("{f:?}").contains("2be98afc"));
        // A password that is not encoded is withheld all the same.
        let plain: serde_json::Value =
            serde_json::from_str(r#"{ "rdbms": { "X": { "password": "hunter2" } } }"#).unwrap();
        let f = from_json(&plain, &|key| key.ends_with(".password"));
        assert!(!format!("{f:?}").contains("hunter2"));
    }

    #[test]
    fn fields_past_the_limit_are_counted_not_kept() {
        let mut text = String::from("<transform><data>");
        for i in 0..(MAX_FIELDS + 25) {
            text.push_str(&format!("<line><item>{i}</item></line>"));
        }
        text.push_str("</data></transform>");
        let doc = roxmltree::Document::parse(&text).expect("xml");
        let f = from_xml(doc.root_element(), &[]);
        assert_eq!(f.list.len(), MAX_FIELDS);
        assert_eq!(f.left_out, 25);
    }
}
