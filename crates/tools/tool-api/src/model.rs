//! The API client's data model (docs/tools/api-client.md §4, §7): requests,
//! folders and collections, plus the variable scopes. Collections are saved
//! as one JSON file each under `<workspace>/api/collections/<id>.json`;
//! globals in `<workspace>/api/globals.json`; history in
//! `<workspace>/api/history.jsonl`. Secrets never appear here: a value may
//! be a `secret:<id>` reference into the vault, resolved only when sending.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const SCHEMA: u32 = 1;

/// One variable: the row every key/value table here edits. Defined in
/// `hs_core::globals` so the application-wide set and a collection's own
/// variables are the same shape and a row moves between them untouched.
pub use hs_core::globals::Kv;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum BodyKind {
    #[default]
    None,
    Json,
    Text,
    Xml,
    Form,
    Multipart,
    Binary,
    #[serde(rename = "graphql")]
    GraphQl,
}

impl BodyKind {
    pub const ALL: [BodyKind; 8] = [
        BodyKind::None,
        BodyKind::Json,
        BodyKind::Text,
        BodyKind::Xml,
        BodyKind::Form,
        BodyKind::Multipart,
        BodyKind::Binary,
        BodyKind::GraphQl,
    ];
    pub fn label(self) -> &'static str {
        match self {
            BodyKind::None => "None",
            BodyKind::Json => "JSON",
            BodyKind::Text => "Text",
            BodyKind::Xml => "XML",
            BodyKind::Form => "Form",
            BodyKind::Multipart => "Multipart",
            BodyKind::Binary => "Binary File",
            BodyKind::GraphQl => "GraphQL",
        }
    }
    pub fn content_type(self) -> Option<&'static str> {
        match self {
            BodyKind::Json | BodyKind::GraphQl => Some("application/json"),
            BodyKind::Text => Some("text/plain"),
            BodyKind::Xml => Some("application/xml"),
            BodyKind::Form => Some("application/x-www-form-urlencoded"),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(default)]
pub struct Body {
    pub kind: BodyKind,
    /// JSON, text, XML or a GraphQL query.
    pub text: String,
    /// A GraphQL query's variables, a JSON object as typed; left out of
    /// the file while empty.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub variables: String,
    /// Form and multipart fields. A multipart row whose `description` starts
    /// with `file:` sends the file at that path.
    pub form: Vec<Kv>,
    /// Binary: path of the file to send.
    pub file: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum AuthKind {
    #[default]
    Inherit,
    None,
    Basic,
    Bearer,
    ApiKey,
    /// OAuth 2.0: a token fetched from the token endpoint at send time
    /// (client credentials, password or refresh-token grant) and cached.
    #[serde(rename = "oauth2")]
    OAuth2,
    /// AWS Signature Version 4 over the final request.
    #[serde(rename = "awsv4")]
    AwsSigV4,
}

impl AuthKind {
    pub const ALL: [AuthKind; 7] = [
        AuthKind::Inherit,
        AuthKind::None,
        AuthKind::Basic,
        AuthKind::Bearer,
        AuthKind::ApiKey,
        AuthKind::OAuth2,
        AuthKind::AwsSigV4,
    ];
    pub fn label(self) -> &'static str {
        match self {
            AuthKind::Inherit => "Inherit",
            AuthKind::None => "No Auth",
            AuthKind::Basic => "Basic",
            AuthKind::Bearer => "Bearer Token",
            AuthKind::ApiKey => "API Key",
            AuthKind::OAuth2 => "OAuth 2.0",
            AuthKind::AwsSigV4 => "AWS Signature V4",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(default)]
pub struct Auth {
    pub kind: AuthKind,
    pub username: String,
    pub password: String,
    pub token: String,
    pub key: String,
    pub value: String,
    /// `header` or `query` for API keys.
    pub add_to: String,
    /// OAuth 2.0: the token endpoint and the grant
    /// (`client_credentials`, `password`, `refresh_token`); the password
    /// grant uses `username`/`password`, the refresh grant `token`.
    pub token_url: String,
    pub grant: String,
    pub client_id: String,
    pub client_secret: String,
    pub scope: String,
    pub audience: String,
    /// AWS SigV4: the key pair, an optional session token, the region and
    /// the service name (`execute-api`, `s3`, `lambda`…).
    pub access_key: String,
    pub secret_key: String,
    pub session_token: String,
    pub region: String,
    pub service: String,
}

/// Whether `value` is exactly one reference into the vault.
pub fn is_vault_ref(value: &str) -> bool {
    hs_core::secrets::SecretRef::parse(value)
        .is_some_and(|r| r.0.len() == 26 && r.0.bytes().all(|b| b.is_ascii_alphanumeric()))
}

/// Whether `value`, of a secret field, is the secret itself: no reference
/// into the vault and no `{{variable}}` (BUG-0205).
fn is_typed(value: &str) -> bool {
    let variable = value.contains("{{") && value.contains("}}");
    !value.is_empty() && !variable && !is_vault_ref(value)
}

impl Auth {
    fn secrets_mut(&mut self) -> [&mut String; 6] {
        [
            &mut self.password,
            &mut self.token,
            &mut self.value,
            &mut self.client_secret,
            &mut self.secret_key,
            &mut self.session_token,
        ]
    }

    /// The secrets typed here and not in the vault, whatever the kind: a
    /// field another kind uses is saved too.
    pub fn typed_secrets(&self) -> Vec<String> {
        let mut own = self.clone();
        let typed = own.secrets_mut().into_iter().filter(|v| is_typed(v));
        typed.map(std::mem::take).collect()
    }

    /// This without them, for what is written to disk outside the vault.
    pub fn without_typed(mut self) -> Self {
        for v in self.secrets_mut() {
            if is_typed(v) {
                v.clear();
            }
        }
        self
    }

    /// The vault entries this names, whatever the kind (BUG-0231).
    pub fn vault_refs(&self) -> Vec<String> {
        let mut own = self.clone();
        let refs = own.secrets_mut().into_iter().filter(|v| is_vault_ref(v));
        refs.map(std::mem::take).collect()
    }

    /// Move each typed secret into the vault and keep its reference.
    /// `made` holds the entries of this save, so one token used by many
    /// requests is one entry.
    pub fn seal(
        &mut self,
        label: &str,
        vault: &dyn hs_core::secrets::SecretStore,
        made: &mut std::collections::HashMap<String, String>,
    ) -> hs_core::secrets::Result<()> {
        for v in self.secrets_mut() {
            if !is_typed(v) {
                continue;
            }
            let kept = match made.get(v.as_str()) {
                Some(r) => r.clone(),
                None => {
                    let r = vault
                        .create(label, &secrecy::SecretString::from(v.clone()))?
                        .to_string_ref();
                    made.insert(v.clone(), r.clone());
                    r
                }
            };
            *v = kept;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Request {
    pub id: String,
    pub name: String,
    pub method: String,
    pub url: String,
    pub params: Vec<Kv>,
    pub headers: Vec<Kv>,
    pub body: Body,
    pub auth: Auth,
    pub pre_script: String,
    pub post_script: String,
    /// The Assertions table: checks run on the response without a script.
    pub assertions: Vec<crate::assertions::Assertion>,
    pub docs: String,
    /// The Settings tab; left out of the file while nothing is set.
    #[serde(skip_serializing_if = "RequestSettings::is_default")]
    pub settings: RequestSettings,
    /// The messages kept with a WebSocket request (FEAT-0204); left out
    /// of the file while there are none.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub messages: Vec<SavedMessage>,
    /// What a gRPC request calls (FEAT-0227); left out of the file while
    /// empty.
    #[serde(skip_serializing_if = "Grpc::is_default")]
    pub grpc: Grpc,
    /// Saved responses, for the OpenAPI export and the mock server
    /// (FEAT-0225); left out of the file while there are none.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub examples: Vec<Example>,
}

/// A response kept with a request.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Example {
    pub name: String,
    pub status: u16,
    pub headers: Vec<Kv>,
    pub body: String,
}

impl Default for Example {
    fn default() -> Self {
        Self {
            name: String::new(),
            status: 200,
            headers: vec![Kv::new("Content-Type", "application/json")],
            body: String::new(),
        }
    }
}

/// The longest body an example keeps: it is written into the collection's
/// file, which is read whole.
pub const EXAMPLE_BODY_MAX: usize = 1024 * 1024;

/// Headers that belong to one exchange and say nothing about the next.
const EXCHANGE_HEADERS: [&str; 7] = [
    "connection",
    "content-encoding",
    "content-length",
    "date",
    "server",
    "set-cookie",
    "transfer-encoding",
];

impl Example {
    /// A response worth keeping, or `None` for a body that is not text or
    /// is over [`EXAMPLE_BODY_MAX`]. The secrets of a JSON body are masked:
    /// the collection's file is plain text.
    pub fn of(name: &str, status: u16, headers: &[(String, String)], body: &[u8]) -> Option<Self> {
        if body.len() > EXAMPLE_BODY_MAX {
            return None;
        }
        let text = std::str::from_utf8(body)
            .ok()
            .filter(|t| !t.contains('\0'))?;
        let headers = headers
            .iter()
            .filter(|(k, _)| !EXCHANGE_HEADERS.contains(&k.to_ascii_lowercase().as_str()))
            .map(|(k, v)| {
                let secret = hs_core::secrets::looks_secret(k);
                Kv::new(k, if secret { MASK } else { v })
            })
            .collect();
        let mut body = text.to_string();
        if let Ok(mut v) = serde_json::from_str::<serde_json::Value>(text)
            && mask_secrets(&mut v)
        {
            body = serde_json::to_string_pretty(&v).unwrap_or_default();
        }
        Some(Self {
            name: name.to_string(),
            status,
            headers,
            body,
        })
    }
}

/// What stands for a secret's value in a file that is plain text.
pub const MASK: &str = "***";

/// Replace the text values whose key names a secret with [`MASK`], at any
/// depth; a `{{variable}}` stays. Whether anything was replaced.
pub fn mask_secrets(v: &mut serde_json::Value) -> bool {
    use serde_json::Value;
    match v {
        Value::Object(o) => {
            let mut any = false;
            for (k, v) in o.iter_mut() {
                match v {
                    Value::String(t) => {
                        if hs_core::secrets::looks_secret(k)
                            && !t.is_empty()
                            && !t.trim_start().starts_with("{{")
                        {
                            *t = MASK.to_string();
                            any = true;
                        }
                    }
                    _ => any |= mask_secrets(v),
                }
            }
            any
        }
        Value::Array(a) => a.iter_mut().fold(false, |any, v| mask_secrets(v) | any),
        _ => false,
    }
}

/// What stands for a method in a WebSocket request, whose handshake is
/// always a GET: the list, the tab and the search show it as one.
pub const WS: &str = "WS";

/// The same for a gRPC call, which is always a POST; its message is the
/// JSON body.
pub const GRPC: &str = "GRPC";

/// What a gRPC request calls, and where its services are read from.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Grpc {
    /// With its package: `shop.v1.Orders`.
    pub service: String,
    pub method: String,
    /// The `.proto` files; the server's reflection when there are none.
    pub protos: Vec<String>,
    /// Folders the files' imports are looked for in.
    pub imports: Vec<String>,
}

impl Grpc {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// A message saved with a WebSocket request; takes `{{variables}}`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct SavedMessage {
    pub name: String,
    pub kind: MessageKind,
    pub text: String,
}

/// How a message's text goes on the wire.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MessageKind {
    #[default]
    Text,
    /// A text message; the composer says it is JSON.
    Json,
    /// Written as Base64.
    Binary,
}

impl MessageKind {
    pub const ALL: [MessageKind; 3] = [MessageKind::Text, MessageKind::Json, MessageKind::Binary];
}

/// What a request sets for itself, over Settings → API Client.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct RequestSettings {
    pub proxy: ProxyChoice,
    /// The proxy when `proxy` is [`ProxyChoice::Custom`]; takes
    /// `{{variables}}`.
    pub proxy_url: String,
    /// Send no cookies from the jar and keep none the response sets.
    pub no_cookies: bool,
}

impl RequestSettings {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// Which proxy a request goes through.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ProxyChoice {
    /// What Settings → API Client says.
    #[default]
    Inherit,
    /// Straight to the host.
    None,
    /// `RequestSettings::proxy_url`.
    Custom,
}

impl ProxyChoice {
    pub const ALL: [ProxyChoice; 3] =
        [ProxyChoice::Inherit, ProxyChoice::None, ProxyChoice::Custom];

    /// The Fluent key of its name.
    pub fn key(self) -> &'static str {
        match self {
            ProxyChoice::Inherit => "api-req-proxy-inherit",
            ProxyChoice::None => "api-req-proxy-none",
            ProxyChoice::Custom => "api-req-proxy-custom",
        }
    }
}

impl Default for Request {
    fn default() -> Self {
        Self {
            id: hs_core::new_id(),
            name: "New Request".into(),
            method: "GET".into(),
            url: String::new(),
            params: Vec::new(),
            headers: Vec::new(),
            body: Body::default(),
            auth: Auth::default(),
            pre_script: String::new(),
            post_script: String::new(),
            assertions: Vec::new(),
            docs: String::new(),
            settings: RequestSettings::default(),
            messages: Vec::new(),
            grpc: Grpc::default(),
            examples: Vec::new(),
        }
    }
}

pub const METHODS: [&str; 8] = [
    "GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS", "TRACE",
];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
// Both variants are large (a folder holds its own auth and scripts), the
// items live in a `Vec`, and boxing the request would change every match
// on an item for a few hundred bytes a row.
#[allow(clippy::large_enum_variant)]
pub enum Item {
    Request(Request),
    Folder(Folder),
}

impl Item {
    pub fn id(&self) -> &str {
        match self {
            Item::Request(r) => &r.id,
            Item::Folder(f) => &f.id,
        }
    }
    pub fn name(&self) -> &str {
        match self {
            Item::Request(r) => &r.name,
            Item::Folder(f) => &f.name,
        }
    }

    pub fn set_name(&mut self, name: &str) {
        match self {
            Item::Request(r) => r.name = name.to_string(),
            Item::Folder(f) => f.name = name.to_string(),
        }
    }

    /// The vault entries this item and everything in it name (BUG-0231).
    pub fn vault_refs(&self) -> Vec<String> {
        match self {
            Item::Request(r) => r.auth.vault_refs(),
            Item::Folder(f) => {
                let mut out = f.auth.vault_refs();
                out.extend(f.items.iter().flat_map(Item::vault_refs));
                out
            }
        }
    }

    /// The ids of every request this item is or holds, so deleting a
    /// folder can close each of its requests' tabs (BUG-0139).
    pub fn request_ids(&self) -> Vec<String> {
        match self {
            Item::Request(r) => vec![r.id.clone()],
            Item::Folder(f) => f.items.iter().flat_map(Item::request_ids).collect(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Folder {
    pub id: String,
    pub name: String,
    pub items: Vec<Item>,
    pub auth: Auth,
    pub pre_script: String,
    pub post_script: String,
    pub docs: String,
}

impl Default for Folder {
    fn default() -> Self {
        Self {
            id: hs_core::new_id(),
            name: "New Folder".into(),
            items: Vec::new(),
            auth: Auth::default(),
            pre_script: String::new(),
            post_script: String::new(),
            docs: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Collection {
    pub schema: u32,
    pub id: String,
    pub name: String,
    /// Where this collection sits in the sidebar. Collections are read
    /// from a directory, which has no order of its own, so one is kept
    /// here; equal values fall back to the name.
    #[serde(default)]
    pub order: i32,
    pub items: Vec<Item>,
    pub variables: Vec<Kv>,
    pub auth: Auth,
    pub pre_script: String,
    pub post_script: String,
    /// JavaScript libraries evaluated before every script of this
    /// collection (helpers, a pasted pure-JS library).
    pub libraries: Vec<Library>,
    /// Ids of the workspace's package libraries every script under this
    /// collection may use (evaluated before the scripts).
    #[serde(default)]
    pub library_refs: Vec<String>,
    pub docs: String,
}

impl Default for Collection {
    fn default() -> Self {
        Self {
            schema: SCHEMA,
            id: hs_core::new_id(),
            name: "New Collection".into(),
            order: 0,
            items: Vec::new(),
            variables: Vec::new(),
            auth: Auth {
                kind: AuthKind::None,
                ..Default::default()
            },
            pre_script: String::new(),
            post_script: String::new(),
            libraries: Vec::new(),
            library_refs: Vec::new(),
            docs: String::new(),
        }
    }
}

/// Where a package library's code came from.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum LibraryKind {
    /// Typed in the library tab.
    #[default]
    Custom,
    /// Read from a file on disk.
    Imported,
    /// Fetched from a URL.
    Uploaded,
}

impl LibraryKind {
    pub fn label_key(self) -> &'static str {
        match self {
            LibraryKind::Custom => "api-library-kind-custom",
            LibraryKind::Imported => "api-library-kind-imported",
            LibraryKind::Uploaded => "api-library-kind-uploaded",
        }
    }
}

/// A reusable script shared by every collection of the workspace: one
/// JSON file each under `<workspace>/api/libraries/`. A script pulls one
/// in with a `// @library <name>` line, or a collection lists it for all
/// of its requests.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct PackageLibrary {
    pub schema: u32,
    pub id: String,
    pub name: String,
    pub kind: LibraryKind,
    /// The file path or URL an imported/uploaded library came from.
    pub source: String,
    pub code: String,
    pub enabled: bool,
}

impl Default for PackageLibrary {
    fn default() -> Self {
        Self {
            schema: SCHEMA,
            id: hs_core::new_id(),
            name: "New Library".into(),
            kind: LibraryKind::Custom,
            source: String::new(),
            code: String::new(),
            enabled: true,
        }
    }
}

/// The line a script uses to pull a package library in.
pub const LIBRARY_DIRECTIVE: &str = "// @library ";

impl PackageLibrary {
    pub fn path(dir: &Path, id: &str) -> PathBuf {
        dir.join(format!("{id}.json"))
    }

    pub fn load_all(dir: &Path) -> Vec<Self> {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return Vec::new();
        };
        let mut out: Vec<Self> = entries
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
            .filter_map(|e| hs_core::storage::read_json(&e.path()).ok())
            .collect();
        out.sort_by_key(|l| l.name.to_lowercase());
        out
    }

    pub fn save(&self, dir: &Path) -> hs_core::storage::Result<()> {
        let _ = std::fs::create_dir_all(dir);
        let mut l = self.clone();
        l.schema = SCHEMA;
        hs_core::storage::write_json(&Self::path(dir, &self.id), &l)
    }

    pub fn delete(dir: &Path, id: &str) -> std::io::Result<()> {
        std::fs::remove_file(Self::path(dir, id))
    }

    /// The `// @library <name>` directives in a script, in order.
    pub fn directives(script: &str) -> Vec<String> {
        script
            .lines()
            .filter_map(|l| l.trim().strip_prefix(LIBRARY_DIRECTIVE))
            .map(|n| n.trim().to_string())
            .filter(|n| !n.is_empty())
            .collect()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(default)]
pub struct Library {
    pub name: String,
    pub enabled: bool,
    pub code: String,
}

/// Where a request sits: collection id and the folder ids down to it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Location {
    pub collection: String,
    pub folders: Vec<String>,
}

/// What [`Collection::load_all_kept`] read, by folder.
static COLLECTIONS_KEPT: std::sync::LazyLock<
    parking_lot::Mutex<hs_core::kept::Kept<PathBuf, std::sync::Arc<Vec<Collection>>>>,
> = std::sync::LazyLock::new(|| {
    parking_lot::Mutex::new(hs_core::kept::Kept::new(std::time::Duration::from_secs(1)))
});

impl Collection {
    pub fn path(dir: &Path, id: &str) -> PathBuf {
        dir.join(format!("{id}.json"))
    }

    pub fn load_all(dir: &Path) -> Vec<Collection> {
        let mut out = Vec::new();
        if let Ok(rd) = std::fs::read_dir(dir) {
            for entry in rd.flatten() {
                let p = entry.path();
                if p.extension().and_then(|e| e.to_str()) != Some("json") {
                    continue;
                }
                match hs_core::storage::read_json::<Collection>(&p) {
                    Ok(c) => out.push(c),
                    Err(e) => tracing::warn!("collection {}: {e}", p.display()),
                }
            }
        }
        out.sort_by(|a, b| {
            a.order
                .cmp(&b.order)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        out
    }

    /// [`Collection::load_all`] for a screen that asks on every frame
    /// (Settings → Environments lists the collections and their variable
    /// counts): the folder is read once a second at most, and at once
    /// after a [`Collection::save`] (BUG-0089).
    pub fn load_all_kept(dir: &Path) -> std::sync::Arc<Vec<Collection>> {
        COLLECTIONS_KEPT
            .lock()
            .get(&dir.to_path_buf(), std::time::Instant::now(), || {
                std::sync::Arc::new(Self::load_all(dir))
            })
    }

    /// Every Auth of the collection, with the name of what holds it.
    fn each_auth(&mut self, f: &mut dyn FnMut(&str, &mut Auth)) {
        fn walk(items: &mut [Item], f: &mut dyn FnMut(&str, &mut Auth)) {
            for it in items {
                match it {
                    Item::Request(r) => f(&r.name, &mut r.auth),
                    Item::Folder(d) => {
                        f(&d.name, &mut d.auth);
                        walk(&mut d.items, f);
                    }
                }
            }
        }
        f(&self.name, &mut self.auth);
        walk(&mut self.items, f);
    }

    fn typed_secrets(&self) -> Vec<String> {
        let mut out = Vec::new();
        self.clone()
            .each_auth(&mut |_, a| out.extend(a.typed_secrets()));
        out
    }

    /// The vault entries anything in the collection names (BUG-0231).
    pub fn vault_refs(&self) -> Vec<String> {
        let mut out = self.auth.vault_refs();
        out.extend(self.items.iter().flat_map(Item::vault_refs));
        out
    }

    /// Before a save: move what was typed into Auth to the vault, and say
    /// how many secrets went there (BUG-0205). With the vault locked it is
    /// an error, unless the file in `dir` has these secrets already: a
    /// rename must not wait for the vault, and adds nothing to the file.
    pub fn seal(
        &mut self,
        dir: &Path,
        vault: &dyn hs_core::secrets::SecretStore,
    ) -> hs_core::secrets::Result<usize> {
        let typed = self.typed_secrets();
        if typed.is_empty() {
            return Ok(0);
        }
        if vault.is_locked() {
            let there = hs_core::storage::read_json::<Collection>(&Self::path(dir, &self.id))
                .map(|c| c.typed_secrets())
                .unwrap_or_default();
            return match typed.iter().all(|t| there.contains(t)) {
                true => Ok(0),
                false => Err(hs_core::secrets::SecretError::Locked),
            };
        }
        let mut made = std::collections::HashMap::new();
        let mut done = Ok(());
        self.each_auth(&mut |name, a| {
            if done.is_ok() {
                done = a.seal(&format!("API: {name}"), vault, &mut made);
            }
        });
        done.map(|()| made.len())
    }

    pub fn save(&self, dir: &Path) -> hs_core::storage::Result<()> {
        std::fs::create_dir_all(dir).map_err(|e| hs_core::storage::StorageError::Io {
            path: dir.display().to_string(),
            source: e,
        })?;
        let written = hs_core::storage::write_json(&Self::path(dir, &self.id), self);
        Self::forget_kept(dir);
        written
    }

    /// What [`Collection::load_all_kept`] holds for `dir` is the folder as
    /// it was: said by whatever writes or removes a collection there.
    pub fn forget_kept(dir: &Path) {
        COLLECTIONS_KEPT.lock().forget(&dir.to_path_buf());
    }

    /// Walk to a request by id, returning it with the folders above it.
    pub fn find(&self, id: &str) -> Option<(&Request, Vec<&Folder>)> {
        fn walk<'a>(
            items: &'a [Item],
            id: &str,
            stack: &mut Vec<&'a Folder>,
        ) -> Option<&'a Request> {
            for it in items {
                match it {
                    Item::Request(r) if r.id == id => return Some(r),
                    Item::Folder(f) => {
                        stack.push(f);
                        if let Some(r) = walk(&f.items, id, stack) {
                            return Some(r);
                        }
                        stack.pop();
                    }
                    _ => {}
                }
            }
            None
        }
        let mut stack = Vec::new();
        walk(&self.items, id, &mut stack).map(|r| (r, stack))
    }

    /// The name of a folder at any depth.
    pub fn folder_name(&self, id: &str) -> Option<&str> {
        fn walk<'a>(items: &'a [Item], id: &str) -> Option<&'a str> {
            items.iter().find_map(|it| match it {
                Item::Folder(f) if f.id == id => Some(f.name.as_str()),
                Item::Folder(f) => walk(&f.items, id),
                Item::Request(_) => None,
            })
        }
        walk(&self.items, id)
    }

    pub fn find_mut(&mut self, id: &str) -> Option<&mut Request> {
        fn walk<'a>(items: &'a mut [Item], id: &str) -> Option<&'a mut Request> {
            for it in items {
                match it {
                    Item::Request(r) if r.id == id => return Some(r),
                    Item::Folder(f) => {
                        if let Some(r) = walk(&mut f.items, id) {
                            return Some(r);
                        }
                    }
                    _ => {}
                }
            }
            None
        }
        walk(&mut self.items, id)
    }

    /// Items of the folder `folder` (`None` = the collection root), for
    /// reading - naming a new item against what is already beside it.
    pub fn items(&self, folder: Option<&str>) -> Option<&Vec<Item>> {
        fn walk<'a>(items: &'a [Item], id: &str) -> Option<&'a Vec<Item>> {
            for it in items.iter() {
                if let Item::Folder(f) = it {
                    if f.id == id {
                        return Some(&f.items);
                    }
                    if let Some(v) = walk(&f.items, id) {
                        return Some(v);
                    }
                }
            }
            None
        }
        match folder {
            None => Some(&self.items),
            Some(id) => walk(&self.items, id),
        }
    }

    /// Items of the folder `folder` (`None` = the collection root).
    pub fn items_mut(&mut self, folder: Option<&str>) -> Option<&mut Vec<Item>> {
        fn walk<'a>(items: &'a mut [Item], id: &str) -> Option<&'a mut Vec<Item>> {
            for it in items.iter_mut() {
                if let Item::Folder(f) = it {
                    if f.id == id {
                        return Some(&mut f.items);
                    }
                    if let Some(v) = walk(&mut f.items, id) {
                        return Some(v);
                    }
                }
            }
            None
        }
        match folder {
            None => Some(&mut self.items),
            Some(id) => walk(&mut self.items, id),
        }
    }

    /// The folder holding the item (request or folder) `id`, anywhere in the
    /// tree: `None` means it was not found, `Some(None)` means it sits at the
    /// collection root, `Some(Some(folder_id))` names its parent folder. Used
    /// to find what a rename should be checked for name clashes against,
    /// since `find`/`find_mut` only walk to requests.
    pub fn parent_folder_of(&self, id: &str) -> Option<Option<String>> {
        fn walk(items: &[Item], id: &str, parent: Option<&str>) -> Option<Option<String>> {
            for it in items {
                if it.id() == id {
                    return Some(parent.map(str::to_string));
                }
                if let Item::Folder(f) = it
                    && let Some(found) = walk(&f.items, id, Some(&f.id))
                {
                    return Some(found);
                }
            }
            None
        }
        walk(&self.items, id, None)
    }

    /// Remove an item (request or folder) anywhere in the tree.
    pub fn remove(&mut self, id: &str) -> Option<Item> {
        fn walk(items: &mut Vec<Item>, id: &str) -> Option<Item> {
            if let Some(i) = items.iter().position(|it| it.id() == id) {
                return Some(items.remove(i));
            }
            for it in items.iter_mut() {
                if let Item::Folder(f) = it
                    && let Some(x) = walk(&mut f.items, id)
                {
                    return Some(x);
                }
            }
            None
        }
        walk(&mut self.items, id)
    }

    /// [`Collection::remove`], and where the item was: the folder it sat
    /// in (`None`: the root) and its row there, for
    /// [`Collection::insert_at`] to put it back (FEAT-0262).
    pub fn remove_at(&mut self, id: &str) -> Option<(Option<String>, usize, Item)> {
        let parent = self.parent_folder_of(id)?;
        let items = self.items_mut(parent.as_deref())?;
        let index = items.iter().position(|it| it.id() == id)?;
        Some((parent, index, items.remove(index)))
    }

    /// Put `item` in the folder `parent` (`None`: the root) at row
    /// `index`, or at its end when the folder has fewer rows now. False
    /// when the folder is gone.
    pub fn insert_at(&mut self, parent: Option<&str>, index: usize, item: Item) -> bool {
        match self.items_mut(parent) {
            Some(items) => {
                items.insert(index.min(items.len()), item);
                true
            }
            None => false,
        }
    }

    /// How many requests the tree holds (no allocation).
    pub fn request_count(&self) -> usize {
        fn walk(items: &[Item]) -> usize {
            items
                .iter()
                .map(|it| match it {
                    Item::Request(_) => 1,
                    Item::Folder(f) => walk(&f.items),
                })
                .sum()
        }
        walk(&self.items)
    }

    /// Every request in tree order with its folder path, for quick open.
    pub fn requests(&self) -> Vec<(Vec<String>, &Request)> {
        fn walk<'a>(
            items: &'a [Item],
            path: &mut Vec<String>,
            out: &mut Vec<(Vec<String>, &'a Request)>,
        ) {
            for it in items {
                match it {
                    Item::Request(r) => out.push((path.clone(), r)),
                    Item::Folder(f) => {
                        path.push(f.name.clone());
                        walk(&f.items, path, out);
                        path.pop();
                    }
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.items, &mut Vec::new(), &mut out);
        out
    }
}

/// The application-wide variable set. It used to be this crate's own
/// `<workspace>/api/globals.json`; since 2026-10-29 it is one file beside
/// the executable that every tool reads (`hs_core::globals`).
pub use hs_core::globals::Globals;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct HistoryEntry {
    pub at: String,
    pub method: String,
    pub url: String,
    pub status: u16,
    pub millis: u64,
    pub request: Request,
}

impl HistoryEntry {
    /// The entry without the secrets typed into Auth.
    pub fn without_typed(mut self) -> Self {
        self.request.auth = self.request.auth.without_typed();
        self
    }
}

impl Default for HistoryEntry {
    fn default() -> Self {
        Self {
            at: String::new(),
            method: "GET".into(),
            url: String::new(),
            status: 0,
            millis: 0,
            request: Request::default(),
        }
    }
}

pub fn load_history(path: &Path, max: usize) -> Vec<HistoryEntry> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut out: Vec<HistoryEntry> = text
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        // An entry written before BUG-0205 may hold a typed secret: it is
        // not shown, and is gone from the file at the next write.
        .map(HistoryEntry::without_typed)
        .collect();
    if out.len() > max {
        out.drain(..out.len() - max);
    }
    out
}

/// One writer of the history file at a time. An entry is appended on the
/// blocking pool (BUG-0128), and an append reads the file and writes it
/// back: two at once would lose an entry, and `write_atomic`'s temporary
/// file has one name per process.
static HISTORY_FILE: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

/// Append `entry` to the stored history. It reads the file, writes it back
/// and flushes it to disk - 13 to 390 ms as measured - so never call it on
/// the UI thread.
pub fn append_history(path: &Path, entry: &HistoryEntry, max: usize) {
    let _one = HISTORY_FILE.lock();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let mut entries = load_history(path, max.saturating_sub(1));
    entries.push(entry.clone());
    let text: String = entries
        .iter()
        .filter_map(|e| serde_json::to_string(e).ok())
        .map(|l| l + "\n")
        .collect();
    let _ = hs_core::storage::write_atomic(path, text.as_bytes());
}

/// Clear History (CR-0067): the stored file goes, not only the list shown.
pub fn clear_history(path: &Path) -> Result<(), String> {
    let _one = HISTORY_FILE.lock();
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

/// Remove from History (CR-0067): drop the newest stored entry equal to
/// `entry` and write the rest back.
pub fn remove_history(path: &Path, entry: &HistoryEntry) -> Result<(), String> {
    let _one = HISTORY_FILE.lock();
    let mut entries = load_history(path, usize::MAX);
    if let Some(i) = entries.iter().rposition(|e| e == entry) {
        entries.remove(i);
    }
    let text: String = entries
        .iter()
        .filter_map(|e| serde_json::to_string(e).ok())
        .map(|l| l + "\n")
        .collect();
    hs_core::storage::write_atomic(path, text.as_bytes()).map_err(|e| e.to_string())
}

/// The name a copy takes: the original with a space and a sequence number
/// on the end, counting up past whatever is already there. "List" becomes
/// "List 001", and copying "List 001" gives "List 002" rather than
/// "List 001 001". Used both when a request is duplicated and when one is
/// dragged somewhere a request of that name already lives. Owner's rule,
/// 2026-10-17.
/// A copy of an item with new ids throughout, so a duplicated folder's
/// requests are new requests rather than a second reference to the same
/// ones. The name is left alone; the caller numbers it against where it
/// is going. Owner's requirement, 2026-10-17.
pub fn deep_copy(item: &Item) -> Item {
    match item {
        Item::Request(r) => {
            let mut c = r.clone();
            c.id = hs_core::new_id();
            Item::Request(c)
        }
        Item::Folder(f) => {
            let mut c = f.clone();
            c.id = hs_core::new_id();
            c.items = f.items.iter().map(deep_copy).collect();
            Item::Folder(c)
        }
    }
}

pub fn next_copy_name(name: &str, taken: &[String]) -> String {
    let stem = stem_of(name);
    for n in 1..=999 {
        let candidate = format!("{stem} {n:03}");
        if !taken.iter().any(|t| t.eq_ignore_ascii_case(&candidate)) {
            return candidate;
        }
    }
    // Past 999 the sequence is no help; fall back to something unique.
    format!("{stem} {}", crate::model::short_id())
}

/// The name with any sequence number this function added taken back off.
/// Only " " plus three or more digits counts, so "HTTP 2" and "Step 42"
/// keep their numbers and get a sequence of their own.
fn stem_of(name: &str) -> &str {
    let digits = name.chars().rev().take_while(char::is_ascii_digit).count();
    if digits < 3 {
        return name;
    }
    let head = &name[..name.len() - digits];
    match head.strip_suffix(' ') {
        Some(stem) if !stem.is_empty() => stem,
        _ => name,
    }
}

/// The name to give `name` in a list that already holds `taken`: itself
/// when it is free, else the next numbered form. Names are compared
/// case-insensitively: "foo" beside "Foo" is a clash on every file system
/// the collection is saved to.
pub fn free_name(name: &str, taken: &[String]) -> String {
    if !taken.iter().any(|t| t.eq_ignore_ascii_case(name)) {
        return name.to_string();
    }
    next_copy_name(name, taken)
}

/// A short unique tail, for the case a sequence cannot be found.
fn short_id() -> String {
    hs_core::new_id().chars().rev().take(6).collect()
}

#[cfg(test)]
mod tests {

    /// FEAT-0262: what `remove_at` takes out, `insert_at` puts back in
    /// the same folder and the same row.
    #[test]
    fn a_removed_item_goes_back_to_its_folder_and_row() {
        use super::{Collection, Folder, Item, Request};
        let req = |name: &str| {
            Item::Request(Request {
                name: name.into(),
                ..Default::default()
            })
        };
        let get_item = req("Get");
        let get = get_item.id().to_string();
        let folder = Folder {
            name: "Orders".into(),
            items: vec![req("List"), get_item, req("Delete")],
            ..Default::default()
        };
        let folder_id = folder.id.clone();
        let mut c = Collection {
            items: vec![req("Ping"), Item::Folder(folder)],
            ..Default::default()
        };
        let before = c.clone();

        let (parent, index, item) = c.remove_at(&get).expect("it is there");
        assert_eq!(parent.as_deref(), Some(folder_id.as_str()));
        assert_eq!(index, 1);
        assert!(c.find(&get).is_none());
        assert!(c.insert_at(parent.as_deref(), index, item));
        assert_eq!(c, before, "the tree is as it was");

        // A whole folder, from the root.
        let (parent, index, item) = c.remove_at(&folder_id).expect("it is there");
        assert_eq!((parent.as_deref(), index), (None, 1));
        assert!(c.insert_at(None, index, item));
        assert_eq!(c, before);

        // A folder that is gone takes nothing; a row past the end is the end.
        let (_, _, item) = c.remove_at(&get).unwrap();
        assert!(!c.insert_at(Some("no-such-folder"), 0, item.clone()));
        assert!(c.insert_at(None, 99, item));
        assert_eq!(c.items.last().map(Item::name), Some("Get"));
    }

    #[test]
    fn a_duplicated_folder_gets_new_ids_all_the_way_down() {
        use super::{Folder, Item, Request, deep_copy};
        let inner = Item::Request(Request {
            name: "Get".into(),
            ..Default::default()
        });
        let folder = Item::Folder(Folder {
            name: "Orders".into(),
            items: vec![inner],
            ..Default::default()
        });
        let copy = deep_copy(&folder);
        assert_ne!(copy.id(), folder.id(), "the folder is a new folder");
        let (Item::Folder(a), Item::Folder(b)) = (&folder, &copy) else {
            panic!("both are folders");
        };
        assert_eq!(b.items.len(), 1, "the contents came too");
        assert_ne!(a.items[0].id(), b.items[0].id(), "and are new requests");
        assert_eq!(a.items[0].name(), b.items[0].name(), "with the same names");
    }

    #[test]
    fn a_copy_counts_up_from_the_original_name() {
        assert_eq!(next_copy_name("List", &[]), "List 001");
        assert_eq!(
            next_copy_name("List", &["List 001".to_string()]),
            "List 002"
        );
        // Copying a copy continues the sequence rather than nesting.
        assert_eq!(
            next_copy_name("List 001", &["List 001".to_string()]),
            "List 002"
        );
        assert_eq!(
            next_copy_name("List", &["List 001".to_string(), "List 002".to_string()]),
            "List 003"
        );
    }

    #[test]
    fn a_number_that_is_part_of_the_name_is_kept() {
        // A sequence is a space and three or more digits; anything else
        // belongs to the name and gets a sequence of its own.
        assert_eq!(next_copy_name("HTTP2", &[]), "HTTP2 001");
        assert_eq!(next_copy_name("v10", &[]), "v10 001");
        assert_eq!(next_copy_name("Step 42", &[]), "Step 42 001");
        assert_eq!(next_copy_name("Report2024", &[]), "Report2024 001");
        assert_eq!(next_copy_name("Step 007", &[]), "Step 001");
    }

    #[test]
    fn a_name_nothing_else_uses_is_left_alone() {
        assert_eq!(free_name("List", &["Create".to_string()]), "List");
        assert_eq!(free_name("List", &["List".to_string()]), "List 001");
        // Case does not make a different name (the collection file does not
        // care either), and a numbered name is renumbered, not nested.
        assert_eq!(free_name("list", &["List".to_string()]), "list 001");
        assert_eq!(
            free_name(
                "List 001",
                &["List 001".to_string(), "list 002".to_string()]
            ),
            "List 003"
        );
        assert_eq!(
            free_name("List", &["List".to_string(), "List 001".to_string()]),
            "List 002"
        );
    }

    use super::*;

    #[test]
    fn collection_tree_find_remove_and_round_trip() {
        let mut c = Collection {
            name: "shop".into(),
            ..Default::default()
        };
        let mut f = Folder {
            name: "orders".into(),
            ..Default::default()
        };
        let r = Request {
            name: "create".into(),
            method: "POST".into(),
            ..Default::default()
        };
        let rid = r.id.clone();
        let fid = f.id.clone();
        f.items.push(Item::Request(r));
        c.items.push(Item::Folder(f));
        c.items.push(Item::Request(Request::default()));
        let (found, folders) = c.find(&rid).unwrap();
        assert_eq!(found.name, "create");
        assert_eq!(folders[0].id, fid);
        assert_eq!(c.requests().len(), 2);
        assert_eq!(c.requests()[0].0, vec!["orders".to_string()]);
        c.find_mut(&rid).unwrap().url = "https://x".into();
        let tmp = tempfile::tempdir().unwrap();
        c.save(tmp.path()).unwrap();
        let back = Collection::load_all(tmp.path());
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].find(&rid).unwrap().0.url, "https://x");
        assert!(c.remove(&fid).is_some());
        assert!(c.find(&rid).is_none());
    }

    #[test]
    fn library_directives_are_read_from_comment_lines() {
        let script =
            "// @library helpers\nconst x = 1;\n  // @library  Auth Utils \n// not @library\n";
        assert_eq!(
            PackageLibrary::directives(script),
            vec!["helpers".to_string(), "Auth Utils".to_string()]
        );
        assert!(PackageLibrary::directives("pm.test('x', () => {});").is_empty());
    }

    #[test]
    fn package_libraries_round_trip_through_their_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = PackageLibrary {
            name: "helpers".into(),
            code: "function hi() { return 1; }".into(),
            kind: LibraryKind::Imported,
            source: "C:/x/helpers.js".into(),
            ..Default::default()
        };
        lib.save(tmp.path()).unwrap();
        let back = PackageLibrary::load_all(tmp.path());
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].name, "helpers");
        assert_eq!(back[0].kind, LibraryKind::Imported);
        PackageLibrary::delete(tmp.path(), &lib.id).unwrap();
        assert!(PackageLibrary::load_all(tmp.path()).is_empty());
    }

    #[test]
    fn parent_folder_of_locates_requests_folders_and_nested_folders() {
        let mut c = Collection {
            name: "shop".into(),
            ..Default::default()
        };
        let mut inner = Folder {
            name: "nested".into(),
            ..Default::default()
        };
        let inner_id = inner.id.clone();
        let r = Request {
            name: "create".into(),
            ..Default::default()
        };
        let rid = r.id.clone();
        inner.items.push(Item::Request(r));
        let mut outer = Folder {
            name: "orders".into(),
            ..Default::default()
        };
        let outer_id = outer.id.clone();
        outer.items.push(Item::Folder(inner));
        c.items.push(Item::Folder(outer));
        let root_req = Request::default();
        let root_req_id = root_req.id.clone();
        c.items.push(Item::Request(root_req));

        // A request at the collection root has no parent folder.
        assert_eq!(c.parent_folder_of(&root_req_id), Some(None));
        // The outer folder also sits at the root.
        assert_eq!(c.parent_folder_of(&outer_id), Some(None));
        // The inner folder's parent is the outer folder.
        assert_eq!(c.parent_folder_of(&inner_id), Some(Some(outer_id)));
        // A request two levels deep resolves to its immediate folder, not
        // the root - this is what a Rename's name-clash check must dedupe
        // against, and `find`/`find_mut` (requests only) cannot answer it
        // for a folder id at all.
        assert_eq!(c.parent_folder_of(&rid), Some(Some(inner_id)));
        assert_eq!(c.parent_folder_of("missing"), None);
    }

    #[test]
    fn globals_and_history() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("globals.json");
        let mut g = Globals::default();
        g.set("token", "abc");
        g.set("token", "def");
        g.save(&p).unwrap();
        assert_eq!(Globals::load(&p).get("token"), Some("def"));
        g.unset("token");
        assert!(g.get("token").is_none());
        let h = tmp.path().join("history.jsonl");
        for i in 0..5 {
            append_history(
                &h,
                &HistoryEntry {
                    url: format!("u{i}"),
                    ..Default::default()
                },
                3,
            );
        }
        let back = load_history(&h, 10);
        assert_eq!(back.len(), 3);
        assert_eq!(back[0].url, "u2");
    }

    #[test]
    fn history_entries_are_removed_and_cleared_from_the_file() {
        let tmp = tempfile::tempdir().unwrap();
        let h = tmp.path().join("history.jsonl");
        for i in 0..3 {
            append_history(
                &h,
                &HistoryEntry {
                    url: format!("u{i}"),
                    ..Default::default()
                },
                10,
            );
        }
        let middle = load_history(&h, 10)[1].clone();
        remove_history(&h, &middle).unwrap();
        let urls: Vec<String> = load_history(&h, 10).into_iter().map(|e| e.url).collect();
        assert_eq!(urls, ["u0", "u2"]);
        clear_history(&h).unwrap();
        assert!(load_history(&h, 10).is_empty());
        // Clearing an already empty history is not an error.
        clear_history(&h).unwrap();
    }

    /// BUG-0205: what is typed into Auth goes to the vault at a save, and
    /// neither the collection's file nor the history holds it.
    #[test]
    fn a_typed_secret_is_kept_in_the_vault_only() {
        use hs_core::secrets::{KdfParams, SecretError, SecretStore, VaultStore};
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("collections");
        let vault = VaultStore::new(&tmp.path().join("v.hsv"), KdfParams::FAST);
        vault
            .initialize(&secrecy::SecretString::from("master".to_string()))
            .unwrap();
        let typed = "typed-in-auth-5521";
        let request = |name: &str| Request {
            name: name.into(),
            auth: Auth {
                kind: AuthKind::Bearer,
                token: typed.into(),
                password: "{{password}}".into(),
                ..Default::default()
            },
            ..Default::default()
        };
        let mut c = Collection {
            items: vec![
                Item::Request(request("a")),
                Item::Folder(Folder {
                    items: vec![Item::Request(request("b"))],
                    ..Default::default()
                }),
            ],
            ..Default::default()
        };
        vault.lock();
        assert!(matches!(c.seal(&dir, &vault), Err(SecretError::Locked)));
        // A file from before holds it: a rename need not wait for the vault.
        c.save(&dir).unwrap();
        c.name = "renamed".into();
        assert_eq!(c.seal(&dir, &vault).unwrap(), 0);
        vault
            .unlock(&secrecy::SecretString::from("master".to_string()))
            .unwrap();
        assert_eq!(c.seal(&dir, &vault).unwrap(), 1, "one token, one entry");
        c.save(&dir).unwrap();
        let first = c.requests()[0].1.clone();
        assert!(is_vault_ref(&first.auth.token));
        assert_eq!(first.auth.password, "{{password}}");
        // A send before any save, and an entry of an older version.
        let history = tmp.path().join("history.jsonl");
        let entry = HistoryEntry {
            request: request("a"),
            ..Default::default()
        };
        std::fs::write(&history, serde_json::to_string(&entry).unwrap() + "\n").unwrap();
        append_history(&history, &entry.without_typed(), 10);
        assert_eq!(load_history(&history, 10).len(), 2);
        for file in walk_files(tmp.path()) {
            let bytes = std::fs::read(&file).unwrap();
            let found = bytes.windows(typed.len()).any(|w| w == typed.as_bytes());
            assert!(!found, "{} holds the secret", file.display());
        }
    }

    fn walk_files(dir: &Path) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                out.extend(walk_files(&p));
            } else {
                out.push(p);
            }
        }
        out
    }
}
