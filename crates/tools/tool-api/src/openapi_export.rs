//! A collection, or one folder of it, as an OpenAPI 3.0.3 document
//! (docs/tools/api-client.md, the FEAT-0225 addendum, which has the table
//! of what maps to what and what is left out).
//!
//! No secret goes out: a credential is never written, only its scheme, and
//! a value whose key names a secret goes out empty or as `***`.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use hs_core::secrets::{SecretRef, looks_secret};
use regex::Regex;
use serde_json::{Map, Value, json};

use crate::model::{Auth, AuthKind, BodyKind, Collection, Example, Folder, Item, Kv, Request};

/// The methods OpenAPI 3.0 has a place for.
const METHODS: [&str; 8] = [
    "GET", "PUT", "POST", "DELETE", "OPTIONS", "HEAD", "PATCH", "TRACE",
];

/// `{{name}}`, `{name}` and a `/:name` segment, as one pattern.
static PATH_PARAM: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\{\{\s*([^{}]+?)\s*\}\}|\{([^{}]+)\}|/:([A-Za-z_][\w-]*)")
        .expect("a valid pattern")
});
static VARIABLE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\{\{\s*([^{}]+?)\s*\}\}").expect("a valid pattern"));

pub struct Export {
    pub document: Value,
    /// Requests OpenAPI has no place for: WebSocket and other methods.
    pub left_out: usize,
    /// Requests put into the operation of another with the same method and
    /// path.
    pub merged: usize,
}

impl Export {
    /// JSON for a `.json` path, else YAML.
    pub fn text(&self, path: &std::path::Path) -> Result<String, String> {
        if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("json"))
        {
            serde_json::to_string_pretty(&self.document).map_err(|e| e.to_string())
        } else {
            serde_norway::to_string(&self.document).map_err(|e| e.to_string())
        }
    }
}

/// One request with where it sits: the folders above it, outermost first.
struct Row<'a> {
    folders: Vec<&'a Folder>,
    request: &'a Request,
    base: String,
    path: String,
    /// The query typed into the URL itself.
    query: Vec<Kv>,
}

/// The document of `c`, or of its folder `folder` alone.
pub fn export(c: &Collection, folder: Option<&str>) -> Export {
    let mut rows = Vec::new();
    collect(&c.items, &mut Vec::new(), &mut rows);
    let mut above = 0;
    let mut root = None;
    if let Some(id) = folder {
        rows.retain(|r| r.folders.iter().any(|f| f.id == id));
        root = find_folder(&c.items, id);
        above = rows
            .first()
            .and_then(|r| r.folders.iter().position(|f| f.id == id))
            .map_or(0, |i| i + 1);
    }
    let all = rows.len();
    rows.retain(|r| METHODS.contains(&r.request.method.to_ascii_uppercase().as_str()));
    let left_out = all - rows.len();

    // The base most requests start with is the document's server.
    let mut bases: Vec<(&str, usize)> = Vec::new();
    for r in &rows {
        match bases.iter_mut().find(|(b, _)| *b == r.base) {
            Some((_, n)) => *n += 1,
            None => bases.push((&r.base, 1)),
        }
    }
    let common = bases
        .iter()
        .rev()
        .max_by_key(|(_, n)| *n)
        .map(|(b, _)| b.to_string())
        .unwrap_or_default();

    let (title, docs) = root.map_or((&c.name, &c.docs), |f| (&f.name, &f.docs));
    let mut info = json!({ "title": title });
    if !docs.is_empty() {
        info["description"] = json!(docs);
    }
    info["version"] = json!("1.0.0");
    let mut doc = json!({ "openapi": "3.0.3", "info": info });
    if !common.is_empty() {
        doc["servers"] = json!([server(&common, &c.variables)]);
    }

    let mut schemes = Map::new();
    let mut tags: Vec<Value> = Vec::new();
    let mut paths = Map::new();
    // A path's shape, its parameters unnamed, to the way it is written:
    // two templates that differ only in their names are one path.
    let mut shapes: HashMap<String, String> = HashMap::new();
    let mut ids: HashSet<String> = HashSet::new();
    let mut merged = 0;
    for r in &rows {
        let (template, names) = template_of(&r.path);
        let shape = PATH_PARAM.replace_all(&template, "{}").into_owned();
        let written = shapes.entry(shape).or_insert(template).clone();
        // Another request's names for the same places.
        let renamed = template_of(&written).1;
        let method = r.request.method.to_ascii_lowercase();
        let item = paths.entry(written).or_insert_with(|| json!({}));
        let first = item.get(&method).is_none();
        if first {
            item[&method] = operation(r, above, &mut ids, &mut tags);
            if r.base != common && !r.base.is_empty() {
                item[&method]["servers"] = json!([server(&r.base, &c.variables)]);
            }
            let auth = effective_auth(c, r);
            if let Some(need) = security(auth, &mut schemes) {
                item[&method]["security"] = need;
            }
        } else {
            merged += 1;
            // The same call on another host: the operation has both.
            if !r.base.is_empty() {
                let said = item[&method].get("servers").or(doc.get("servers"));
                let mut hosts = said.and_then(Value::as_array).cloned();
                let hosts = hosts.get_or_insert_default();
                let own = server(&r.base, &c.variables);
                if !hosts.contains(&own) {
                    hosts.push(own);
                    item[&method]["servers"] = json!(hosts);
                }
            }
        }
        let op = &mut item[&method];
        parameters(op, r, &names, &renamed, &c.variables);
        body(op, r.request);
        responses(op, &r.request.examples);
    }
    if !tags.is_empty() {
        doc["tags"] = json!(tags);
    }
    doc["paths"] = Value::Object(paths);
    if !schemes.is_empty() {
        doc["components"] = json!({ "securitySchemes": schemes });
    }
    Export {
        document: doc,
        left_out,
        merged,
    }
}

fn collect<'a>(items: &'a [Item], above: &mut Vec<&'a Folder>, out: &mut Vec<Row<'a>>) {
    for it in items {
        match it {
            Item::Request(r) => {
                let (base, path, query) = split_url(&r.url);
                out.push(Row {
                    folders: above.clone(),
                    request: r,
                    base,
                    path,
                    query,
                });
            }
            Item::Folder(f) => {
                above.push(f);
                collect(&f.items, above, out);
                above.pop();
            }
        }
    }
}

fn find_folder<'a>(items: &'a [Item], id: &str) -> Option<&'a Folder> {
    items.iter().find_map(|it| match it {
        Item::Folder(f) if f.id == id => Some(f),
        Item::Folder(f) => find_folder(&f.items, id),
        Item::Request(_) => None,
    })
}

/// `{{base}}/orders/:id?x=1` as its base, its path and its query.
pub(crate) fn split_url(url: &str) -> (String, String, Vec<Kv>) {
    let url = url.trim().split('#').next().unwrap_or_default();
    let (url, query) = url.split_once('?').unwrap_or((url, ""));
    let after = url.find("://").map_or(0, |i| i + 3);
    let cut = url[after..].find('/').map_or(url.len(), |i| after + i);
    let (base, path) = url.split_at(cut);
    let query = query
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            Kv::new(k, v)
        })
        .collect();
    let path = if path.is_empty() { "/" } else { path };
    // A send takes an address without a scheme for https.
    let base = if base.is_empty() || base.contains("://") || base.starts_with("{{") {
        base.to_string()
    } else {
        format!("https://{base}")
    };
    (base, path.to_string(), query)
}

/// A path as OpenAPI writes it, with its parameters' names in order.
pub(crate) fn template_of(path: &str) -> (String, Vec<String>) {
    let mut names = Vec::new();
    let out = PATH_PARAM
        .replace_all(path, |m: &regex::Captures| {
            let segment = m.get(3).is_some();
            let name = m
                .get(1)
                .or(m.get(2))
                .or(m.get(3))
                .map_or("", |g| g.as_str().trim());
            names.push(name.to_string());
            format!("{}{{{name}}}", if segment { "/" } else { "" })
        })
        .into_owned();
    (out, names)
}

/// A collection variable's value, when it may be written into a document.
fn plain_value<'a>(name: &str, vars: &'a [Kv]) -> Option<&'a str> {
    vars.iter()
        .find(|v| v.enabled && v.key == name)
        .map(|v| v.value.trim())
        .filter(|v| !v.is_empty() && !looks_secret(name) && SecretRef::parse(v).is_none())
}

fn server(base: &str, vars: &[Kv]) -> Value {
    let mut url = base.to_string();
    // A variable may hold another; a few rounds settle any sane nesting.
    for _ in 0..5 {
        let next = VARIABLE
            .replace_all(&url, |m: &regex::Captures| {
                plain_value(&m[1], vars).map_or_else(|| m[0].to_string(), str::to_string)
            })
            .into_owned();
        if next == url {
            break;
        }
        url = next;
    }
    let mut unknown = Map::new();
    for m in VARIABLE.captures_iter(&url) {
        unknown.insert(m[1].to_string(), json!({ "default": "" }));
    }
    let url = VARIABLE.replace_all(&url, "{$1}");
    let url = url.trim_end_matches('/');
    if unknown.is_empty() {
        json!({ "url": url })
    } else {
        json!({ "url": url, "variables": unknown })
    }
}

fn operation(r: &Row, above: usize, ids: &mut HashSet<String>, tags: &mut Vec<Value>) -> Value {
    let mut op = Map::new();
    let names: Vec<&str> = r.folders[above..].iter().map(|f| f.name.as_str()).collect();
    if let Some(last) = r.folders[above..].last() {
        let tag = names.join(" / ");
        if !tags.iter().any(|t| t["name"] == tag.as_str()) {
            let mut t = json!({ "name": tag });
            if !last.docs.is_empty() {
                t["description"] = json!(last.docs);
            }
            tags.push(t);
        }
        op.insert("tags".into(), json!([tag]));
    }
    op.insert("summary".into(), json!(r.request.name));
    if !r.request.docs.is_empty() {
        op.insert("description".into(), json!(r.request.docs));
    }
    let id = operation_id(&r.request.name, &r.request.method, &r.path);
    let mut unique = id.clone();
    let mut n = 2;
    while !ids.insert(unique.clone()) {
        unique = format!("{id}{n}");
        n += 1;
    }
    op.insert("operationId".into(), json!(unique));
    Value::Object(op)
}

/// `List all orders!` as `listAllOrders`; a name with no letter or digit
/// takes the method and the path.
fn operation_id(name: &str, method: &str, path: &str) -> String {
    let camel = |text: &str| {
        let mut out = String::new();
        for word in text
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|w| !w.is_empty())
        {
            let (head, tail) = word.split_at(1);
            if out.is_empty() {
                out.push_str(&head.to_ascii_lowercase());
            } else {
                out.push_str(&head.to_ascii_uppercase());
            }
            out.push_str(tail);
        }
        out
    };
    let id = camel(name);
    let method = method.to_ascii_lowercase();
    // Client generators make a function of it, which starts with a letter.
    match id.chars().next() {
        Some(c) if c.is_ascii_alphabetic() => id,
        Some(_) => camel(&format!("{method} {name}")),
        None => camel(&format!("{method} {path}")),
    }
}

/// A typed value and its schema: `10` is an integer, `007` is text.
fn typed(v: &str) -> (Value, Value) {
    if let Ok(n) = v.parse::<i64>()
        && n.to_string() == v
    {
        return (json!({ "type": "integer" }), json!(n));
    }
    if v == "true" || v == "false" {
        return (json!({ "type": "boolean" }), json!(v == "true"));
    }
    (json!({ "type": "string" }), json!(v))
}

/// Whether `value` under `key` may be written: a secret's may only as the
/// `{{variable}}` that stands for it.
fn may_write(key: &str, value: &str) -> bool {
    SecretRef::parse(value.trim()).is_none()
        && (!looks_secret(key) || value.trim().starts_with("{{"))
}

fn parameter(place: &str, kv: &Kv, required: bool) -> Value {
    let mut p = json!({ "name": kv.key, "in": place, "required": required });
    if !kv.description.is_empty() {
        p["description"] = json!(kv.description);
    }
    let (schema, example) = typed(&kv.value);
    if kv.value.is_empty() || !may_write(&kv.key, &kv.value) {
        p["schema"] = json!({ "type": "string" });
    } else {
        p["schema"] = schema;
        p["example"] = example;
    }
    p
}

fn parameters(op: &mut Value, r: &Row, names: &[String], written: &[String], vars: &[Kv]) {
    let mut add: Vec<Value> = Vec::new();
    for (name, written) in names.iter().zip(written) {
        let value = plain_value(name, vars).unwrap_or_default();
        add.push(parameter("path", &Kv::new(written, value), true));
    }
    for kv in r.query.iter().chain(&r.request.params) {
        if !kv.key.trim().is_empty() {
            add.push(parameter("query", kv, kv.enabled));
        }
    }
    for kv in r.request.headers.iter().filter(|h| h.enabled) {
        let said_elsewhere = ["accept", "authorization", "content-type", "cookie"]
            .contains(&kv.key.trim().to_ascii_lowercase().as_str());
        if !kv.key.trim().is_empty() && !said_elsewhere {
            add.push(parameter("header", kv, true));
        }
    }
    if add.is_empty() {
        return;
    }
    let list = entry(op, "parameters", json!([]));
    let list = list.as_array_mut().expect("made as a list");
    for p in add {
        if !list
            .iter()
            .any(|q| q["name"] == p["name"] && q["in"] == p["in"])
        {
            list.push(p);
        }
    }
}

fn entry<'a>(v: &'a mut Value, key: &str, default: Value) -> &'a mut Value {
    v.as_object_mut()
        .expect("made as an object")
        .entry(key)
        .or_insert(default)
}

/// A schema for a value: its shape, read from the example.
fn schema_of(v: &Value) -> Value {
    match v {
        Value::Null => json!({ "nullable": true }),
        Value::Bool(_) => json!({ "type": "boolean" }),
        Value::Number(n) if n.is_f64() => json!({ "type": "number" }),
        Value::Number(_) => json!({ "type": "integer" }),
        Value::String(_) => json!({ "type": "string" }),
        Value::Array(a) => {
            json!({ "type": "array", "items": a.first().map_or_else(|| json!({}), schema_of) })
        }
        Value::Object(o) => {
            let props: Map<String, Value> =
                o.iter().map(|(k, v)| (k.clone(), schema_of(v))).collect();
            json!({ "type": "object", "properties": props })
        }
    }
}

/// A body's text as its example: parsed and with its secrets masked when
/// it is JSON, else as it is.
fn example_value(mime: &str, text: &str) -> Value {
    if mime.to_ascii_lowercase().contains("json")
        && let Ok(mut v) = serde_json::from_str::<Value>(text)
    {
        crate::model::mask_secrets(&mut v);
        return v;
    }
    Value::String(text.to_string())
}

/// Put a named example into a media type, whose schema is read from the
/// first one.
fn add_example(media: &mut Value, name: &str, value: Value) {
    entry(media, "schema", schema_of(&value));
    let named = entry(media, "examples", json!({}));
    let named = named.as_object_mut().expect("made as an object");
    if named.values().any(|e| e["value"] == value) {
        return;
    }
    let mut key = name.to_string();
    let mut n = 2;
    while named.contains_key(&key) {
        key = format!("{name} {n}");
        n += 1;
    }
    named.insert(key, json!({ "value": value }));
}

fn body(op: &mut Value, r: &Request) {
    let b = &r.body;
    if b.kind == BodyKind::None {
        return;
    }
    let mime = r
        .headers
        .iter()
        .find(|h| h.enabled && h.key.trim().eq_ignore_ascii_case("content-type"))
        .map(|h| media_type(&h.value))
        .filter(|m| !m.is_empty() && !m.contains("{{"))
        .unwrap_or_else(|| {
            b.kind
                .content_type()
                .unwrap_or(match b.kind {
                    BodyKind::Multipart => "multipart/form-data",
                    _ => "application/octet-stream",
                })
                .to_string()
        });
    let content = entry(op, "requestBody", json!({ "content": {} }));
    let media = entry(&mut content["content"], &mime, json!({}));
    match b.kind {
        BodyKind::Binary => {
            entry(
                media,
                "schema",
                json!({ "type": "string", "format": "binary" }),
            );
        }
        BodyKind::Form | BodyKind::Multipart => {
            let (mut props, mut values) = (Map::new(), Map::new());
            for kv in b.form.iter().filter(|k| k.enabled && !k.key.is_empty()) {
                let file = b.kind == BodyKind::Multipart && kv.description.starts_with("file:");
                let (schema, value) = if file {
                    // The path of a file on this computer says nothing to
                    // another.
                    let schema = json!({ "type": "string", "format": "binary" });
                    (schema, json!(""))
                } else if may_write(&kv.key, &kv.value) {
                    typed(&kv.value)
                } else {
                    (json!({ "type": "string" }), json!(""))
                };
                props.insert(kv.key.clone(), schema);
                values.insert(kv.key.clone(), value);
            }
            entry(
                media,
                "schema",
                json!({ "type": "object", "properties": props }),
            );
            add_example(media, &r.name, Value::Object(values));
        }
        BodyKind::GraphQl => {
            let mut v = json!({ "query": b.text });
            if let Ok(vars) = serde_json::from_str::<Value>(&b.variables) {
                v["variables"] = vars;
                crate::model::mask_secrets(&mut v);
            }
            add_example(media, &r.name, v);
        }
        _ => add_example(media, &r.name, example_value(&mime, &b.text)),
    }
}

/// `application/json; charset=utf-8` as `application/json`.
fn media_type(header: &str) -> String {
    let m = header.split(';').next().unwrap_or_default();
    m.trim().to_ascii_lowercase()
}

fn responses(op: &mut Value, examples: &[Example]) {
    let all = entry(op, "responses", json!({}));
    for e in examples {
        let reason = reqwest::StatusCode::from_u16(e.status)
            .ok()
            .and_then(|s| s.canonical_reason())
            .unwrap_or("Response");
        let r = entry(all, &e.status.to_string(), json!({ "description": reason }));
        let mut mime = String::new();
        for h in e.headers.iter().filter(|h| h.enabled && !h.key.is_empty()) {
            if h.key.eq_ignore_ascii_case("content-type") {
                mime = media_type(&h.value);
                continue;
            }
            let (schema, value) = typed(&h.value);
            let mut header = json!({ "schema": schema });
            if may_write(&h.key, &h.value) {
                header["example"] = value;
            }
            entry(entry(r, "headers", json!({})), &h.key, header);
        }
        if e.body.is_empty() {
            continue;
        }
        if mime.is_empty() {
            mime = "text/plain".into();
        }
        let value = example_value(&mime, &e.body);
        let content = entry(r, "content", json!({}));
        add_example(entry(content, &mime, json!({})), &e.name, value);
    }
    let all = all.as_object_mut().expect("made as an object");
    // A document must name at least one response.
    if all.is_empty() {
        let none = json!({ "description": "Any response" });
        all.insert("default".into(), none);
    } else if all.len() > 1 {
        all.remove("default");
    }
}

fn effective_auth<'a>(c: &'a Collection, r: &Row<'a>) -> &'a Auth {
    std::iter::once(&r.request.auth)
        .chain(r.folders.iter().rev().map(|f| &f.auth))
        .find(|a| a.kind != AuthKind::Inherit)
        .unwrap_or(&c.auth)
}

/// What an operation needs, its scheme added to `schemes`; `None` for a
/// request without sign-in, or with one OpenAPI cannot say.
fn security(a: &Auth, schemes: &mut Map<String, Value>) -> Option<Value> {
    let (name, scheme) = match a.kind {
        AuthKind::Inherit | AuthKind::None | AuthKind::AwsSigV4 => return None,
        AuthKind::Basic => ("basicAuth", json!({ "type": "http", "scheme": "basic" })),
        AuthKind::Bearer => ("bearerAuth", json!({ "type": "http", "scheme": "bearer" })),
        AuthKind::ApiKey => {
            let place = if a.add_to == "query" {
                "query"
            } else {
                "header"
            };
            (
                "apiKeyAuth",
                json!({ "type": "apiKey", "name": a.key, "in": place }),
            )
        }
        AuthKind::OAuth2 => {
            let scopes: Map<String, Value> = a
                .scope
                .split_whitespace()
                .map(|s| (s.to_string(), json!("")))
                .collect();
            let flow = if a.grant == "password" {
                "password"
            } else {
                "clientCredentials"
            };
            let flows = json!({ flow: { "tokenUrl": a.token_url, "scopes": scopes } });
            ("oauth2", json!({ "type": "oauth2", "flows": flows }))
        }
    };
    // Two API keys in different headers are two schemes.
    let mut key = name.to_string();
    let mut n = 2;
    while schemes.get(&key).is_some_and(|s| *s != scheme) {
        key = format!("{name}{n}");
        n += 1;
    }
    let scopes: Vec<&str> = match a.kind {
        AuthKind::OAuth2 => a.scope.split_whitespace().collect(),
        _ => Vec::new(),
    };
    schemes.insert(key.clone(), scheme);
    Some(json!([{ key: scopes }]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::importers::openapi;

    fn kv(key: &str, value: &str, enabled: bool) -> Kv {
        Kv {
            enabled,
            ..Kv::new(key, value)
        }
    }

    fn request(name: &str, method: &str, url: &str) -> Request {
        Request {
            name: name.into(),
            method: method.into(),
            url: url.into(),
            ..Default::default()
        }
    }

    fn json_body(text: &str) -> crate::model::Body {
        crate::model::Body {
            kind: BodyKind::Json,
            text: text.into(),
            ..Default::default()
        }
    }

    fn example(name: &str, status: u16, body: &str) -> Example {
        Example {
            name: name.into(),
            status,
            body: body.into(),
            ..Default::default()
        }
    }

    fn shop() -> Collection {
        let list = Request {
            docs: "Newest first: \"open\" ones.\n\n- one\n- two".into(),
            params: vec![kv("limit", "10", true), kv("since", "007", false)],
            headers: vec![kv("X-Trace", "a: b", true)],
            examples: vec![example("Two orders", 200, "[\n  {\n    \"id\": 1\n  }\n]")],
            ..request("List Orders", "GET", "{{baseUrl}}/orders")
        };
        let create = Request {
            body: json_body("{\n  \"sku\": \"A-1\",\n  \"count\": 2\n}"),
            auth: Auth {
                kind: AuthKind::ApiKey,
                key: "X-Api-Key".into(),
                value: "abc-live".into(),
                add_to: "header".into(),
                ..Default::default()
            },
            examples: vec![
                example("Created", 201, "{\n  \"id\": 7\n}"),
                example("No such item", 422, "{\n  \"error\": \"sku\"\n}"),
            ],
            ..request("Create Order", "POST", "{{baseUrl}}/orders")
        };
        let mut upload = request("Upload", "PUT", "{{baseUrl}}/orders/{{orderId}}/file");
        upload.body.kind = BodyKind::Multipart;
        upload.body.form = vec![
            kv("note", "yes: it is", true),
            Kv {
                description: "file:".into(),
                ..Kv::new("doc", "D:/private/a.pdf")
            },
        ];
        let other = request("Ping", "GET", "{{health}}/ping");
        Collection {
            name: "Shop".into(),
            docs: "The shop.".into(),
            variables: vec![
                Kv::new("baseUrl", "https://api.test/v1"),
                Kv::new("orderId", "42"),
            ],
            items: vec![
                Item::Folder(Folder {
                    name: "Orders".into(),
                    items: vec![list, create, upload]
                        .into_iter()
                        .map(Item::Request)
                        .collect(),
                    ..Default::default()
                }),
                Item::Request(other),
            ],
            ..Default::default()
        }
    }

    /// Everything a request has that the document can hold.
    fn shape(c: &Collection) -> Vec<String> {
        c.requests()
            .iter()
            .map(|(path, r)| {
                let rows = |v: &[Kv]| {
                    v.iter()
                        .map(|k| format!("{}={} {}", k.key, k.value, k.enabled))
                        .collect::<Vec<_>>()
                };
                format!(
                    "{path:?} {} {} {} {:?} {:?} {:?} {} {:?} {:?} {} {} {:?}",
                    r.name,
                    r.method,
                    r.url,
                    rows(&r.params),
                    rows(&r.headers),
                    r.body.kind,
                    r.body.text,
                    rows(&r.body.form),
                    r.auth.kind,
                    r.auth.key,
                    r.docs,
                    r.examples,
                )
            })
            .collect()
    }

    #[test]
    fn an_exported_collection_reads_back_as_the_same_requests() {
        let mut c = shop();
        let e = export(&c, None);
        assert_eq!((e.left_out, e.merged), (0, 0));
        // The one thing that is not written: a file's path on this computer.
        let Item::Folder(f) = &mut c.items[0] else {
            panic!()
        };
        let Item::Request(upload) = &mut f.items[2] else {
            panic!()
        };
        upload.body.form[1].value.clear();
        for file in ["a.json", "a.yaml"] {
            let text = e.text(std::path::Path::new(file)).unwrap();
            let again = openapi::import(&text).expect(file).unwrap();
            assert_eq!(again.name, "Shop");
            assert_eq!(again.docs, c.docs);
            assert_eq!(shape(&again), shape(&c), "{file}\n{text}");
            let vars = |c: &Collection| {
                c.variables
                    .iter()
                    .map(|v| (v.key.clone(), v.value.clone()))
                    .collect::<Vec<_>>()
            };
            assert_eq!(vars(&again), vars(&c), "{file}");
        }
    }

    #[test]
    fn a_document_has_what_openapi_asks_for() {
        let d = export(&shop(), None).document;
        assert_eq!(d["openapi"], "3.0.3");
        assert_eq!(d["info"]["version"], "1.0.0");
        assert_eq!(d["servers"], json!([{ "url": "https://api.test/v1" }]));
        // One path, two methods.
        let orders = &d["paths"]["/orders"];
        assert_eq!(orders["get"]["operationId"], "listOrders");
        assert_eq!(orders["post"]["operationId"], "createOrder");
        assert_eq!(orders["get"]["tags"], json!(["Orders"]));
        let limit = &orders["get"]["parameters"][0];
        assert_eq!(limit["schema"]["type"], "integer");
        assert_eq!(limit["example"], 10);
        // Not 7: the zeros are part of it.
        assert_eq!(orders["get"]["parameters"][1]["example"], "007");
        assert_eq!(orders["get"]["parameters"][1]["required"], false);
        let media = &orders["post"]["requestBody"]["content"]["application/json"];
        assert_eq!(media["schema"]["properties"]["count"]["type"], "integer");
        assert_eq!(orders["post"]["responses"]["201"]["description"], "Created");
        let id = &d["paths"]["/orders/{orderId}/file"]["put"]["parameters"][0];
        assert_eq!((&id["in"], &id["required"]), (&json!("path"), &json!(true)));
        // Another base stays with its operation, unset as it is.
        let ping = &d["paths"]["/ping"]["get"];
        assert_eq!(ping["servers"][0]["url"], "{health}");
        assert!(ping["responses"]["default"]["description"].is_string());
    }

    #[test]
    fn two_requests_on_one_method_and_path_are_one_operation() {
        let mut bad = request("Create, no SKU", "POST", "https://x.test/orders/:id?dry=1");
        bad.body = json_body("{}");
        bad.examples = vec![example("Refused", 422, "{}")];
        let mut good = request("Create", "POST", "https://x.test/orders/{{order}}");
        good.body = json_body("{\"sku\":1}");
        good.examples = vec![example("Made", 201, "{}")];
        let c = Collection {
            items: vec![
                Item::Request(good),
                Item::Request(bad),
                Item::Request(request("Talk", "WS", "wss://x.test/talk")),
            ],
            ..Default::default()
        };
        let e = export(&c, None);
        assert_eq!((e.left_out, e.merged), (1, 1));
        let paths = e.document["paths"].as_object().unwrap();
        assert_eq!(paths.keys().collect::<Vec<_>>(), ["/orders/{order}"]);
        let op = &paths["/orders/{order}"]["post"];
        assert_eq!(op["summary"], "Create");
        let named = &op["requestBody"]["content"]["application/json"]["examples"];
        assert_eq!(named["Create, no SKU"]["value"], json!({}));
        assert!(op["responses"]["201"].is_object() && op["responses"]["422"].is_object());
        let names: Vec<&str> = op["parameters"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["order", "dry"]);
        assert!(op.get("servers").is_none(), "the document's is theirs");
    }

    #[test]
    fn one_call_on_two_hosts_names_both() {
        let on = |host: &str| Item::Request(request("Ping", "GET", &format!("{host}/ping")));
        let c = Collection {
            items: vec![on("https://a.test"), on("https://b.test")],
            ..Default::default()
        };
        let d = export(&c, None).document;
        let both = json!([{ "url": "https://a.test" }, { "url": "https://b.test" }]);
        assert_eq!(d["paths"]["/ping"]["get"]["servers"], both);
    }

    #[test]
    fn a_name_that_is_no_identifier_is_made_one() {
        assert_eq!(
            operation_id("List all orders!", "GET", "/o"),
            "listAllOrders"
        );
        assert_eq!(operation_id("2FA check", "POST", "/o"), "post2FACheck");
        assert_eq!(operation_id("注文", "GET", "/orders/{id}"), "getOrdersId");
        let twice = || Item::Request(request("Ping", "GET", "https://x.test/a"));
        let mut c = Collection {
            items: vec![twice(), twice()],
            ..Default::default()
        };
        let Item::Request(second) = &mut c.items[1] else {
            panic!()
        };
        second.url = "https://x.test/b".into();
        let d = export(&c, None).document;
        assert_eq!(d["paths"]["/a"]["get"]["operationId"], "ping");
        assert_eq!(d["paths"]["/b"]["get"]["operationId"], "ping2");
    }

    #[test]
    fn a_folder_is_exported_alone_with_its_inherited_sign_in() {
        let mut c = shop();
        c.auth.kind = AuthKind::Bearer;
        let id = c.items[0].id().to_string();
        let d = export(&c, Some(&id)).document;
        assert_eq!(d["info"]["title"], "Orders");
        assert!(d["paths"].get("/ping").is_none());
        // The folder is the document here, not a tag of it.
        assert!(d.get("tags").is_none());
        let orders = &d["paths"]["/orders"];
        assert_eq!(orders["get"]["security"], json!([{ "bearerAuth": [] }]));
        assert_eq!(orders["post"]["security"], json!([{ "apiKeyAuth": [] }]));
    }

    #[test]
    fn no_secret_goes_out() {
        let mut r = request("Login", "POST", "{{baseUrl}}/login/{{apiToken}}");
        r.headers = vec![
            Kv::new("Authorization", "Bearer s3cret-a"),
            Kv::new("X-Api-Key", "s3cret-b"),
            Kv::new("X-Tenant", "secret:01HSSECRET"),
        ];
        r.params = vec![Kv::new("access_token", "s3cret-c")];
        r.body = json_body(r#"{"user":"a","password":"s3cret-d","again":{"token":"{{token}}"}}"#);
        r.auth = Auth {
            kind: AuthKind::OAuth2,
            token_url: "https://id.test/token".into(),
            client_id: "app".into(),
            client_secret: "s3cret-e".into(),
            ..Default::default()
        };
        r.examples = vec![Example {
            headers: vec![
                Kv::new("Content-Type", "application/json"),
                Kv::new("X-Auth-Token", "s3cret-f"),
            ],
            ..example("In", 200, r#"{"refresh_token":"s3cret-g"}"#)
        }];
        let c = Collection {
            variables: vec![
                Kv::new("baseUrl", "secret:01HSBASE"),
                Kv::new("apiToken", "s3cret-h"),
            ],
            items: vec![Item::Request(r)],
            ..Default::default()
        };
        let text = export(&c, None)
            .text(std::path::Path::new("a.json"))
            .unwrap();
        assert!(!text.contains("s3cret"), "{text}");
        assert!(!text.contains("secret:"), "{text}");
        assert!(text.contains("X-Api-Key") && text.contains("{{token}}"));
        assert!(text.contains("\"password\": \"***\""));
    }

    #[test]
    fn a_response_is_kept_without_its_secrets_or_the_exchange() {
        let headers = [
            ("Content-Type".to_string(), "application/json".to_string()),
            ("Date".into(), "today".into()),
            ("Server".into(), "nginx/1.27".into()),
            ("Set-Cookie".into(), "sid=s3cret".into()),
            ("X-Auth-Token".into(), "s3cret".into()),
        ];
        let body = br#"{"id":1,"access_token":"s3cret"}"#;
        let e = Example::of("In", 200, &headers, body).unwrap();
        let names: Vec<&str> = e.headers.iter().map(|h| h.key.as_str()).collect();
        assert_eq!(names, ["Content-Type", "X-Auth-Token"]);
        assert!(!format!("{e:?}").contains("s3cret"));
        assert!(e.body.contains("\"id\": 1"));
        // Without a secret the text is kept as it came.
        let e = Example::of("In", 200, &headers, b"{\"id\":1}").unwrap();
        assert_eq!(e.body, "{\"id\":1}");
        assert!(Example::of("Image", 200, &[], &[0xff, 0xd8, 0]).is_none());
        let long = vec![b'a'; crate::model::EXAMPLE_BODY_MAX + 1];
        assert!(Example::of("Long", 200, &[], &long).is_none());
    }

    #[test]
    fn saved_examples_make_the_postman_round_trip() {
        let c = shop();
        let text = crate::postman::export_collection(&c);
        let again = crate::postman::import_collection(&text).unwrap();
        let examples = |c: &Collection| {
            c.requests()
                .iter()
                .map(|(_, r)| r.examples.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(examples(&again), examples(&c));
    }
}
