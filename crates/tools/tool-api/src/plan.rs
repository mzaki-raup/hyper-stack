//! What a request becomes before it is sent and what is made of its
//! response: inherited authentication and scripts, `{{variables}}`, the
//! Assertions table and the scripts' tests. The tab's Send and the
//! collection runner both go through here, so a request behaves the same
//! in a run as it does on its own.

use std::collections::HashMap;

use hs_core::Services;

use crate::assertions;
use crate::client::{self, ClientSpec, ProxySpec};
use crate::model::{
    Auth, AuthKind, BodyKind, Collection, Folder, Globals, Kv, PackageLibrary, ProxyChoice, Request,
};
use crate::script::{self, Change, Scopes, TestResult};
use crate::send::{self, BodyData, Exchange, Prepared};

/// One request and what stands above it.
pub(crate) struct Plan<'a> {
    /// The request as it is to be sent, its body text included.
    pub request: &'a Request,
    pub collection: Option<&'a Collection>,
    /// The folders above the request, outermost first.
    pub folders: Vec<&'a Folder>,
    /// The request is a saved item of `collection`, so the authentication
    /// above it applies.
    pub saved: bool,
    /// The workspace's package libraries.
    pub libraries: &'a [PackageLibrary],
}

impl Plan<'_> {
    /// The code of the library called `name` (or with that id), when it is
    /// enabled.
    fn library_code(&self, name: &str) -> Option<String> {
        self.libraries
            .iter()
            .find(|l| l.enabled && (l.id == name || l.name.eq_ignore_ascii_case(name)))
            .map(|l| l.code.clone())
    }

    /// Package libraries a set of scripts and a collection ask for, each
    /// once, in first-mention order: the collection's own list first, then
    /// every `// @library <name>` directive.
    fn package_libraries(&self, collection: Option<&Collection>, scripts: &[&str]) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        if let Some(c) = collection {
            names.extend(c.library_refs.iter().cloned());
        }
        for s in scripts {
            names.extend(PackageLibrary::directives(s));
        }
        let mut out = Vec::new();
        let mut seen: Vec<String> = Vec::new();
        for n in names {
            let key = n.to_lowercase();
            if seen.contains(&key) {
                continue;
            }
            seen.push(key);
            if let Some(code) = self.library_code(&n) {
                out.push(code);
            }
        }
        out
    }

    /// Auth after inheritance: request → folders (innermost first) → collection.
    pub(crate) fn effective_auth(&self) -> Auth {
        if self.request.auth.kind != AuthKind::Inherit {
            return self.request.auth.clone();
        }
        if self.saved
            && let Some(c) = self.collection
        {
            for f in self.folders.iter().rev() {
                if f.auth.kind != AuthKind::Inherit {
                    return f.auth.clone();
                }
            }
            if c.auth.kind != AuthKind::Inherit {
                return c.auth.clone();
            }
        }
        Auth {
            kind: AuthKind::None,
            ..Default::default()
        }
    }

    /// Scripts and libraries above the request, outermost first.
    pub(crate) fn inherited_scripts(&self) -> (Vec<String>, Vec<String>, Vec<String>) {
        let mut pre = Vec::new();
        let mut post = Vec::new();
        let mut libs = Vec::new();
        let collection = self.collection;
        if let Some(c) = collection {
            libs.extend(
                c.libraries
                    .iter()
                    .filter(|l| l.enabled)
                    .map(|l| l.code.clone()),
            );
            pre.push(c.pre_script.clone());
            post.push(c.post_script.clone());
            for f in &self.folders {
                pre.push(f.pre_script.clone());
                post.push(f.post_script.clone());
            }
        }
        // Package libraries named by the collection or by any script in the
        // chain (collection, folders, the request itself) run first.
        let mut scripts: Vec<&str> = pre.iter().map(String::as_str).collect();
        scripts.extend(post.iter().map(String::as_str));
        scripts.push(&self.request.pre_script);
        scripts.push(&self.request.post_script);
        let packages = self.package_libraries(collection, &scripts);
        libs.splice(0..0, packages);
        (pre, post, libs)
    }

    /// The scripts that run on the response, outermost first, as one, and
    /// the libraries they need.
    pub(crate) fn post_code(&self) -> (String, Vec<String>) {
        let (_, post, libs) = self.inherited_scripts();
        let code = post
            .into_iter()
            .chain(std::iter::once(self.request.post_script.clone()))
            .filter(|c| !c.trim().is_empty())
            .collect::<Vec<_>>()
            .join("\n;\n");
        (code, libs)
    }

    /// The enabled rows of the Assertions table, each with the name its
    /// result is shown under and its variables resolved. A variable that
    /// is not set stays as written, and the row fails saying what it got.
    pub(crate) fn named_assertions(
        &self,
        s: &Services,
        scopes: &Scopes,
    ) -> Vec<(String, assertions::Assertion)> {
        self.request
            .assertions
            .iter()
            .filter(|a| a.enabled)
            .map(|a| {
                let mut a = a.clone();
                let mut missing = Vec::new();
                a.target = resolve(s, scopes, &a.target, &mut missing);
                a.expected = resolve(s, scopes, &a.expected, &mut missing);
                let name = a.name(
                    &s.t(a.source.label_key()),
                    &s.t(a.op.label_key()).to_lowercase(),
                );
                (name, a)
            })
            .collect()
    }

    /// Everything resolved and ready to send, after the pre-request scripts.
    pub(crate) fn prepare(
        &self,
        s: &Services,
        scopes: &mut Scopes,
        logs: &mut Vec<String>,
        script_error: &mut Option<String>,
    ) -> Result<(Prepared, Vec<Change>), String> {
        let (pre, _, libs) = self.inherited_scripts();
        let mut req = self.request.clone();
        let auth = self.effective_auth();
        // Pre-request scripts see and may change the unresolved request.
        let mut changes = Vec::new();
        let code: String = pre
            .into_iter()
            .chain(std::iter::once(req.pre_script.clone()))
            .filter(|c| !c.trim().is_empty())
            .collect::<Vec<_>>()
            .join("\n;\n");
        if !code.trim().is_empty() {
            let headers: Vec<(String, String)> = req
                .headers
                .iter()
                .filter(|h| h.enabled)
                .map(|h| (h.key.clone(), h.value.clone()))
                .collect();
            let params: Vec<(String, String)> = req
                .params
                .iter()
                .filter(|p| p.enabled)
                .map(|p| (p.key.clone(), p.value.clone()))
                .collect();
            let form: Vec<(String, String)> = req
                .body
                .form
                .iter()
                .filter(|p| p.enabled)
                .map(|p| (p.key.clone(), p.value.clone()))
                .collect();
            let input = script::Input {
                request: script::request_value(
                    &req.name,
                    &req.method,
                    &req.url,
                    &headers,
                    &params,
                    &format!("{:?}", req.body.kind).to_lowercase(),
                    &req.body.text,
                    &form,
                ),
                response: None,
                scopes: scopes.clone(),
                libraries: libs,
            };
            let out = script::run(&code, input);
            logs.extend(out.logs);
            *scopes = out.scopes;
            changes = out.changes;
            if let Some(e) = out.error {
                *script_error = Some(e);
            }
            if let Some(v) = out.request {
                apply_script_request(&mut req, &v);
            }
        }
        let prepared = self.resolved(s, &req, &auth, scopes)?;
        // The runner, Copy as cURL and a script that changed the URL:
        // none of them speaks WebSocket.
        if prepared.client.http1 {
            return Err(s.t("api-ws-not-here"));
        }
        if prepared.client.http2 {
            return Err(s.t("api-grpc-not-here"));
        }
        Ok((prepared, changes))
    }

    /// A WebSocket's handshake, ready to send. No script runs: they are
    /// for an answer, and there is none.
    pub(crate) fn prepare_ws(&self, s: &Services, scopes: &Scopes) -> Result<Prepared, String> {
        let mut req = self.request.clone();
        req.body = Default::default();
        self.resolved(s, &req, &self.effective_auth(), scopes)
    }

    /// A gRPC call, all but its method: the message, its variables in
    /// place, is the text of the body.
    pub(crate) fn prepare_grpc(
        &self,
        s: &Services,
        scopes: &Scopes,
    ) -> Result<(Prepared, String), String> {
        let mut req = self.request.clone();
        // A URL a variable gave its grpc:// is one too.
        req.method = crate::model::GRPC.into();
        req.params.clear();
        req.body.kind = BodyKind::Json;
        let mut p = self.resolved(s, &req, &self.effective_auth(), scopes)?;
        if p.url.contains('?') {
            return Err(s.t("api-grpc-no-query"));
        }
        // A plain call speaks HTTP/2 from the start, which an HTTP proxy
        // does not pass on; an encrypted one goes through its tunnel.
        if p.url.starts_with("http://") {
            match p.client.proxy {
                ProxySpec::Custom { .. } => return Err(s.t("api-grpc-proxy")),
                _ => p.client.proxy = ProxySpec::None,
            }
        }
        p.client.cookies = None;
        let text = match std::mem::replace(&mut p.body, BodyData::None) {
            BodyData::Text { text, .. } => text,
            _ => String::new(),
        };
        Ok((p, text))
    }

    /// The question for a GraphQL endpoint's schema, sent as the request
    /// is but with no script run.
    pub(crate) fn prepare_introspection(
        &self,
        s: &Services,
        scopes: &Scopes,
    ) -> Result<Prepared, String> {
        let mut req = self.request.clone();
        req.method = "POST".into();
        req.body = crate::model::Body {
            kind: BodyKind::Json,
            text: crate::graphql::introspection_body(),
            ..Default::default()
        };
        self.resolved(s, &req, &self.effective_auth(), scopes)
    }

    /// `req` with its variables, authentication and client in place.
    fn resolved(
        &self,
        s: &Services,
        req: &Request,
        auth: &Auth,
        scopes: &Scopes,
    ) -> Result<Prepared, String> {
        let mut missing = Vec::new();
        let mut url = resolve(s, scopes, req.url.trim(), &mut missing);
        let query: Vec<String> = req
            .params
            .iter()
            .filter(|p| p.enabled && !p.key.is_empty())
            .map(|p| {
                format!(
                    "{}={}",
                    send::urlencode(&resolve(s, scopes, &p.key, &mut missing)),
                    send::urlencode(&resolve(s, scopes, &p.value, &mut missing))
                )
            })
            .collect();
        if !query.is_empty() {
            url.push(if url.contains('?') { '&' } else { '?' });
            url.push_str(&query.join("&"));
        }
        let ws = req.method == crate::model::WS || crate::ws::is_ws(&url);
        let grpc = req.method == crate::model::GRPC || crate::grpc::is_grpc(&url);
        if grpc {
            url = crate::grpc::http_url(&url);
        }
        if !url.starts_with("http://") && !url.starts_with("https://") && !crate::ws::is_ws(&url) {
            url = format!("{}://{url}", if ws { "ws" } else { "http" });
        }
        let mut headers: Vec<(String, String)> = req
            .headers
            .iter()
            .filter(|h| h.enabled && !h.key.is_empty())
            .map(|h| {
                (
                    resolve(s, scopes, &h.key, &mut missing),
                    resolve(s, scopes, &h.value, &mut missing),
                )
            })
            .collect();
        match auth.kind {
            AuthKind::Basic => {
                use base64::Engine;
                let raw = format!(
                    "{}:{}",
                    resolve(s, scopes, &auth.username, &mut missing),
                    resolve(s, scopes, &auth.password, &mut missing)
                );
                headers.push((
                    "Authorization".into(),
                    format!(
                        "Basic {}",
                        base64::engine::general_purpose::STANDARD.encode(raw.as_bytes())
                    ),
                ));
            }
            AuthKind::Bearer => headers.push((
                "Authorization".into(),
                format!("Bearer {}", resolve(s, scopes, &auth.token, &mut missing)),
            )),
            AuthKind::ApiKey => {
                let k = resolve(s, scopes, &auth.key, &mut missing);
                let v = resolve(s, scopes, &auth.value, &mut missing);
                if auth.add_to == "query" {
                    url.push(if url.contains('?') { '&' } else { '?' });
                    url.push_str(&format!("{}={}", send::urlencode(&k), send::urlencode(&v)));
                } else {
                    headers.push((k, v));
                }
            }
            _ => {}
        }
        let dynamic = match auth.kind {
            AuthKind::OAuth2 => send::DynamicAuth::OAuth2 {
                token_url: resolve(s, scopes, &auth.token_url, &mut missing),
                grant: auth.grant.clone(),
                client_id: resolve(s, scopes, &auth.client_id, &mut missing),
                client_secret: resolve(s, scopes, &auth.client_secret, &mut missing),
                scope: resolve(s, scopes, &auth.scope, &mut missing),
                audience: resolve(s, scopes, &auth.audience, &mut missing),
                username: resolve(s, scopes, &auth.username, &mut missing),
                password: resolve(s, scopes, &auth.password, &mut missing),
                refresh_token: resolve(s, scopes, &auth.token, &mut missing),
            },
            AuthKind::AwsSigV4 => send::DynamicAuth::SigV4 {
                access_key: resolve(s, scopes, &auth.access_key, &mut missing),
                secret_key: resolve(s, scopes, &auth.secret_key, &mut missing),
                session_token: resolve(s, scopes, &auth.session_token, &mut missing),
                region: resolve(s, scopes, &auth.region, &mut missing),
                service: resolve(s, scopes, &auth.service, &mut missing),
            },
            _ => send::DynamicAuth::None,
        };
        let body = match req.body.kind {
            BodyKind::None => BodyData::None,
            BodyKind::Json | BodyKind::Text | BodyKind::Xml => BodyData::Text {
                content_type: req.body.kind.content_type().unwrap_or("text/plain").into(),
                text: resolve(s, scopes, &req.body.text, &mut missing),
            },
            BodyKind::GraphQl => BodyData::Text {
                content_type: "application/json".into(),
                text: crate::graphql::body(
                    &resolve(s, scopes, &req.body.text, &mut missing),
                    &resolve(s, scopes, &req.body.variables, &mut missing),
                )
                .map_err(|e| s.i18n.t_args("api-gql-bad-variables", &[("detail", &e)]))?,
            },
            BodyKind::Form => BodyData::Form(
                req.body
                    .form
                    .iter()
                    .filter(|f| f.enabled)
                    .map(|f| {
                        (
                            resolve(s, scopes, &f.key, &mut missing),
                            resolve(s, scopes, &f.value, &mut missing),
                        )
                    })
                    .collect(),
            ),
            BodyKind::Multipart => {
                let mut parts = Vec::new();
                for f in req.body.form.iter().filter(|f| f.enabled) {
                    if f.description.starts_with("file:") {
                        let path = resolve(s, scopes, &f.value, &mut missing);
                        let bytes = std::fs::read(&path).map_err(|e| format!("{path}: {e}"))?;
                        let name = std::path::Path::new(&path)
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_else(|| "file".into());
                        let ct = hs_core::sniff::sniff(&bytes).mime.to_string();
                        parts.push((f.key.clone(), Some(name), ct, bytes));
                    } else {
                        parts.push((
                            f.key.clone(),
                            None,
                            "text/plain".into(),
                            resolve(s, scopes, &f.value, &mut missing).into_bytes(),
                        ));
                    }
                }
                BodyData::Multipart(parts)
            }
            BodyKind::Binary => {
                let path = resolve(s, scopes, &req.body.file, &mut missing);
                let bytes = std::fs::read(&path).map_err(|e| format!("{path}: {e}"))?;
                BodyData::Binary {
                    content_type: hs_core::sniff::sniff(&bytes).mime.to_string(),
                    bytes,
                }
            }
        };
        let mut client = client_spec(s, req, &url, scopes, &mut missing)?;
        client.http1 = ws;
        client.http2 = grpc;
        if !missing.is_empty() {
            return Err(unresolved(s, missing));
        }
        // A proxy that cannot be used stops the send here, with the
        // reason. The client itself is built at the send, on the runtime:
        // one with a certificate reads its files.
        client::check(&client).map_err(|e| e.localized(&s.i18n))?;
        Ok(Prepared {
            method: req.method.clone(),
            url,
            headers,
            body,
            timeout_secs: 60,
            auth: dynamic,
            client,
        })
    }
}

/// What the client that sends `req` is built with: the request's own
/// proxy when its Settings tab names one, else Settings → API Client's.
/// A stored password is read from the vault here, and a locked vault is
/// an error: the request is never sent without the password it was given.
pub(crate) fn client_spec(
    s: &Services,
    req: &Request,
    url: &str,
    scopes: &Scopes,
    missing: &mut Vec<String>,
) -> Result<ClientSpec, String> {
    use hs_core::settings::ProxyMode;
    let proxy = match req.settings.proxy {
        ProxyChoice::None => ProxySpec::None,
        ProxyChoice::Custom => {
            let url = resolve(s, scopes, req.settings.proxy_url.trim(), missing);
            if url.is_empty() {
                return Err(s.t("api-proxy-no-url"));
            }
            ProxySpec::Custom {
                url,
                user: String::new(),
                password: String::new(),
                no_proxy: String::new(),
            }
        }
        ProxyChoice::Inherit => {
            let set = s.settings.read().api.proxy.clone();
            match set.mode {
                ProxyMode::System => ProxySpec::System,
                ProxyMode::None => ProxySpec::None,
                ProxyMode::Custom => {
                    if set.url.trim().is_empty() {
                        return Err(s.t("api-proxy-no-url"));
                    }
                    let password = match hs_core::secrets::SecretRef::parse(&set.password) {
                        None => String::new(),
                        Some(_) if s.secrets.is_locked() => {
                            return Err(s.t("api-proxy-vault-locked"));
                        }
                        Some(r) => s
                            .secrets
                            .get(&r)
                            .map(|v| secrecy::ExposeSecret::expose_secret(&v).to_string())
                            .map_err(|e| e.to_string())?,
                    };
                    ProxySpec::Custom {
                        url: set.url.trim().to_string(),
                        user: set.user.trim().to_string(),
                        password,
                        no_proxy: set.no_proxy,
                    }
                }
            }
        }
    };
    let cookies = (s.settings.read().api.cookies && !req.settings.no_cookies)
        .then(|| crate::cookies::active(s));
    let tls = certificate_for(s, url)?;
    Ok(ClientSpec {
        proxy,
        cookies,
        tls,
        http1: false,
        http2: false,
    })
}

/// The client certificate Settings → API Client names for `url`'s host,
/// with its passphrase read from the vault. A locked vault is an error
/// when a passphrase is stored: the certificate cannot be opened without.
fn certificate_for(s: &Services, url: &str) -> Result<Option<crate::tls::TlsSpec>, String> {
    let Ok(parsed) = reqwest::Url::parse(url) else {
        return Ok(None);
    };
    let (Some(host), Some(port)) = (parsed.host_str(), parsed.port_or_known_default()) else {
        return Ok(None);
    };
    let entry = s
        .settings
        .read()
        .api
        .certificates
        .iter()
        .find(|c| c.is_for(host, port))
        .cloned();
    let Some(entry) = entry else {
        return Ok(None);
    };
    let passphrase = match hs_core::secrets::SecretRef::parse(&entry.passphrase) {
        None => String::new(),
        Some(_) if s.secrets.is_locked() => return Err(s.t("api-cert-vault-locked")),
        Some(r) => s
            .secrets
            .get(&r)
            .map(|v| secrecy::ExposeSecret::expose_secret(&v).to_string())
            .map_err(|e| e.to_string())?,
    };
    Ok(Some(crate::tls::TlsSpec {
        cert: entry.cert,
        key: entry.key,
        passphrase,
        ca: entry.ca,
    }))
}

/// The variables a send starts from: the globals, the collection's own
/// and the active environment's.
pub(crate) fn scopes(globals: &Globals, collection: Option<&Collection>, s: &Services) -> Scopes {
    let mut scopes = Scopes::default();
    for v in globals.values.iter().filter(|v| v.enabled) {
        scopes.globals.insert(v.key.clone(), v.value.clone());
    }
    if let Some(c) = collection {
        for v in c.variables.iter().filter(|v| v.enabled) {
            scopes.collection.insert(v.key.clone(), v.value.clone());
        }
    }
    for (k, v) in s.environments.read().available_vars(None) {
        scopes.environment.insert(k, v);
    }
    scopes
}

/// `{{var}}` through the script scopes, then the HyperStack built-ins,
/// then `secret:` references through the vault.
pub(crate) fn resolve(
    s: &Services,
    scopes: &Scopes,
    text: &str,
    missing: &mut Vec<String>,
) -> String {
    let extra: HashMap<String, String> = scopes
        .globals
        .iter()
        .chain(scopes.collection.iter())
        .chain(scopes.environment.iter())
        .chain(scopes.local.iter())
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let out = match s.environments.read().substitute(text, None, &[&extra]) {
        Ok(t) => t,
        Err(names) => {
            missing.extend(names);
            text.to_string()
        }
    };
    let (out, left) = resolve_secrets(s, &out);
    if left {
        missing.push(IN_VAULT.to_string());
    }
    out
}

/// In `missing`: a reference into the vault that gave no value.
const IN_VAULT: &str = "secret:";

/// Why a request is not sent: the names [`resolve`] left in `missing`. A
/// reference is never sent in the secret's place (BUG-0205).
pub(crate) fn unresolved(s: &Services, mut missing: Vec<String>) -> String {
    if missing.iter().any(|m| m == IN_VAULT) {
        return s.t(match s.secrets.is_locked() {
            true => "api-send-vault-locked",
            false => "api-send-secret-gone",
        });
    }
    missing.sort();
    missing.dedup();
    s.i18n
        .t_args("api-missing-vars", &[("names", &missing.join(", "))])
}

/// What the response made of a send: the table's checks and the scripts'
/// tests, what the scripts logged and set.
pub(crate) struct After {
    pub tests: Vec<TestResult>,
    pub logs: Vec<String>,
    pub changes: Vec<Change>,
    pub scopes: Scopes,
    pub error: Option<String>,
}

/// Run the Assertions table and then the response scripts on `ex`, off the
/// async workers: both are work in proportion to the body.
pub(crate) async fn after_response(
    ex: &Exchange,
    sent: &Prepared,
    name: &str,
    asserts: Vec<(String, assertions::Assertion)>,
    post_code: String,
    libs: Vec<String>,
    scopes: Scopes,
) -> After {
    let mut after = After {
        tests: Vec::new(),
        logs: Vec::new(),
        changes: Vec::new(),
        scopes,
        error: None,
    };
    // The table's checks first, then the scripts' tests.
    if !asserts.is_empty() {
        let (status, millis) = (ex.status, ex.millis);
        let (headers, body) = (ex.headers.clone(), ex.body.clone());
        after.tests = tokio::task::spawn_blocking(move || {
            let text = String::from_utf8_lossy(&body);
            let reply = assertions::Reply {
                status,
                headers: &headers,
                body: &text,
                millis,
                size: body.len(),
            };
            assertions::evaluate(&asserts, &reply)
        })
        .await
        .unwrap_or_default();
    }
    if !post_code.trim().is_empty() {
        let body = String::from_utf8_lossy(&ex.body).into_owned();
        let input = script::Input {
            request: script::request_value(
                name,
                &sent.method,
                &sent.url,
                &sent.headers,
                &[],
                "",
                "",
                &[],
            ),
            response: Some(script::response_value(
                ex.status,
                &ex.status_text,
                &ex.headers,
                &body,
                ex.millis,
            )),
            scopes: after.scopes.clone(),
            libraries: libs,
        };
        let r = tokio::task::spawn_blocking(move || script::run(&post_code, input))
            .await
            .unwrap_or_default();
        after.logs = r.logs;
        after.tests.extend(r.tests);
        after.changes = r.changes;
        after.scopes = r.scopes;
        after.error = r.error;
    }
    after
}

/// A `pm.request` object back into the request: method, url, headers,
/// params, body text (a script may add or remove any of them).
fn apply_script_request(req: &mut Request, v: &serde_json::Value) {
    if let Some(m) = v.get("method").and_then(|m| m.as_str()) {
        req.method = m.to_uppercase();
    }
    if let Some(u) = v.get("url").and_then(|u| u.as_str()) {
        req.url = u.to_string();
    }
    if let Some(h) = v.get("headers").and_then(|h| h.as_object()) {
        req.headers = h
            .iter()
            .map(|(k, val)| Kv::new(k, val.as_str().unwrap_or(&val.to_string())))
            .collect();
    }
    if let Some(p) = v.get("params").and_then(|p| p.as_object()) {
        req.params = p
            .iter()
            .map(|(k, val)| Kv::new(k, val.as_str().unwrap_or(&val.to_string())))
            .collect();
    }
    if let Some(t) = v
        .get("body")
        .and_then(|b| b.get("text"))
        .and_then(|t| t.as_str())
    {
        req.body.text = t.to_string();
    }
}

/// The value of every vault secret `collection` or `scopes` refers to, for
/// [`hs_core::secrets::redact`]: what a run writes down must not hold one.
/// Empty while the vault is locked, when no reference resolves anyway.
/// Each value is there as it is and as a URL carries it.
pub(crate) fn secret_values(s: &Services, collection: &Collection, scopes: &Scopes) -> Vec<String> {
    secret_values_in(
        s,
        vec![serde_json::to_string(collection).unwrap_or_default()],
        scopes,
    )
}

/// [`secret_values`] for any texts: every vault secret `texts` or `scopes`
/// refers to. The open request is one such text - it may not be saved, or
/// not as it stands in its collection.
pub(crate) fn secret_values_in(
    s: &Services,
    mut texts: Vec<String>,
    scopes: &Scopes,
) -> Vec<String> {
    if s.secrets.is_locked() {
        return Vec::new();
    }
    let scoped: Vec<String> = [
        &scopes.globals,
        &scopes.collection,
        &scopes.environment,
        &scopes.local,
    ]
    .into_iter()
    .flat_map(|m| m.values().cloned())
    .collect();
    texts.extend(scoped);
    let mut out: Vec<String> = Vec::new();
    for text in &texts {
        let mut rest = text.as_str();
        while let Some(i) = rest.find("secret:") {
            let after = &rest[i..];
            let end = after[7..]
                .find(|c: char| !c.is_ascii_alphanumeric())
                .map(|e| e + 7)
                .unwrap_or(after.len());
            if let Some(v) = hs_core::secrets::SecretRef::parse(&after[..end])
                .and_then(|r| s.secrets.get(&r).ok())
            {
                let v = secrecy::ExposeSecret::expose_secret(&v).to_string();
                // As a Param or a query key it is sent escaped: that
                // form is the secret too.
                let escaped = send::urlencode(&v);
                for form in [v, escaped] {
                    if !out.contains(&form) {
                        out.push(form);
                    }
                }
            }
            rest = &after[end..];
        }
    }
    out
}

/// Replace every `secret:<id>` with its vault value; `true` with it when
/// one gave none, the vault being locked or without that entry.
fn resolve_secrets(s: &Services, text: &str) -> (String, bool) {
    if !text.contains("secret:") {
        return (text.to_string(), false);
    }
    let mut left = false;
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find("secret:") {
        out.push_str(&rest[..i]);
        let after = &rest[i..];
        let end = after[7..]
            .find(|c: char| !c.is_ascii_alphanumeric())
            .map(|e| e + 7)
            .unwrap_or(after.len());
        let token = &after[..end];
        match hs_core::secrets::SecretRef::parse(token).and_then(|r| s.secrets.get(&r).ok()) {
            Some(v) => out.push_str(secrecy::ExposeSecret::expose_secret(&v)),
            // Text that only looks like a reference is sent as it is.
            None => {
                left |= crate::model::is_vault_ref(token);
                out.push_str(token);
            }
        }
        rest = &after[end..];
    }
    out.push_str(rest);
    (out, left)
}
