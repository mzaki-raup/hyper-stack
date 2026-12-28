//! The HTTP clients a send goes through (docs/tools/api-client.md, the
//! proxy addendum): one per [`ClientSpec`], built on its first use and
//! kept, so two sends with the same settings share a client and its
//! connections.

use std::sync::OnceLock;

use parking_lot::Mutex;

use crate::tls::Stamp;

/// The proxy a client is built with, resolved: a password here is the
/// password, not its `secret:` reference.
#[derive(Clone, PartialEq, Eq, Hash, Default)]
pub enum ProxySpec {
    /// The operating system's, or the `HTTP_PROXY` family of variables.
    #[default]
    System,
    /// Straight to the host.
    None,
    Custom {
        url: String,
        user: String,
        password: String,
        /// Hosts reached directly, separated by commas.
        no_proxy: String,
    },
}

/// Never the password: a prepared request is printed by tests and logs.
impl std::fmt::Debug for ProxySpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProxySpec::System => f.write_str("System"),
            ProxySpec::None => f.write_str("None"),
            ProxySpec::Custom { user, no_proxy, .. } => f
                .debug_struct("Custom")
                .field("user", user)
                .field("no_proxy", no_proxy)
                .finish_non_exhaustive(),
        }
    }
}

/// Everything a client is built with. Two requests with equal specs share
/// a client.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct ClientSpec {
    pub proxy: ProxySpec,
    /// The jar the client sends cookies from and keeps them in; `None`
    /// for a client that does neither.
    pub cookies: Option<crate::cookies::JarHandle>,
    /// The client certificate of the request's host; `None` for a host
    /// Settings names none for.
    pub tls: Option<crate::tls::TlsSpec>,
    /// HTTP/1.1 only, for a WebSocket: its upgrade is not in HTTP/2, which
    /// a TLS server would otherwise be asked for.
    pub http1: bool,
    /// HTTP/2 only, for gRPC: spoken from the first byte to a plain
    /// server, which has no other way to be asked for it.
    pub http2: bool,
}

/// Why a client could not be made. [`ClientError::key`] and
/// [`ClientError::detail`] are for a caller that has the app's strings;
/// `Display` is the same in English.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientError {
    /// The proxy is not an `http://` or `https://` address. Holds the
    /// address without its password.
    ProxyScheme(String),
    /// The proxy's address did not parse.
    ProxyAddress(String),
    /// The host's client certificate could not be used.
    Certificate(crate::tls::TlsError),
    Build(String),
}

impl ClientError {
    /// The Fluent message, which takes `detail`.
    pub fn key(&self) -> &'static str {
        match self {
            ClientError::ProxyScheme(_) => "api-proxy-bad-scheme",
            ClientError::ProxyAddress(_) => "api-proxy-bad-address",
            ClientError::Certificate(e) => e.key(),
            ClientError::Build(_) => "api-client-failed",
        }
    }

    pub fn detail(&self) -> &str {
        match self {
            ClientError::ProxyScheme(d) | ClientError::ProxyAddress(d) | ClientError::Build(d) => d,
            ClientError::Certificate(e) => e.detail(),
        }
    }

    /// The file a certificate's message names; empty for the others.
    pub fn path(&self) -> &str {
        match self {
            ClientError::Certificate(e) => e.path(),
            _ => "",
        }
    }

    /// The message in the app's language.
    pub fn localized(&self, i18n: &hs_core::i18n::I18n) -> String {
        i18n.t_args(
            self.key(),
            &[("detail", self.detail()), ("path", self.path())],
        )
    }
}

impl std::fmt::Display for ClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ClientError::ProxyScheme(d) => write!(
                f,
                "The proxy has to be an http:// or https:// address, and this is not one: {d}"
            ),
            ClientError::ProxyAddress(d) => write!(f, "The proxy's address cannot be used: {d}"),
            ClientError::Certificate(e) => e.fmt(f),
            ClientError::Build(d) => write!(f, "The HTTP client could not be made: {d}"),
        }
    }
}

/// How many clients are kept; the least recently used goes first.
const KEPT: usize = 16;

/// Clients by the spec they were built with, most recently used last.
/// Beside each, its certificate files as they were when it was built.
#[derive(Default)]
pub struct Clients {
    kept: Mutex<Vec<(ClientSpec, Stamp, reqwest::Client)>>,
}

impl Clients {
    /// The client for `spec`, built now when none is kept or when a
    /// certificate file has changed since. A spec with a certificate
    /// reads files: call this on the runtime, not while drawing.
    pub fn get(&self, spec: &ClientSpec) -> Result<reqwest::Client, ClientError> {
        let stamp = spec.tls.as_ref().map(|t| t.stamp()).unwrap_or_default();
        let mut kept = self.kept.lock();
        if let Some(i) = kept.iter().position(|(s, _, _)| s == spec) {
            let hit = kept.remove(i);
            if hit.1 == stamp {
                let client = hit.2.clone();
                kept.push(hit);
                return Ok(client);
            }
        }
        let client = build(spec)?;
        if kept.len() >= KEPT {
            kept.remove(0);
        }
        kept.push((spec.clone(), stamp, client.clone()));
        Ok(client)
    }

    /// How many clients are kept.
    pub fn len(&self) -> usize {
        self.kept.lock().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// The app's clients.
pub fn shared() -> &'static Clients {
    static SHARED: OnceLock<Clients> = OnceLock::new();
    SHARED.get_or_init(Clients::default)
}

/// The proxy `spec` names, `None` for the system's or for none: what
/// can be wrong with it is found here, without building a client.
fn proxy_of(spec: &ProxySpec) -> Result<Option<reqwest::Proxy>, ClientError> {
    let ProxySpec::Custom {
        url,
        user,
        password,
        no_proxy,
    } = spec
    else {
        return Ok(None);
    };
    let url = url.trim();
    let scheme = url.split_once("://").map(|(s, _)| s.to_ascii_lowercase());
    if !matches!(scheme.as_deref(), Some("http" | "https")) {
        return Err(ClientError::ProxyScheme(without_password(url)));
    }
    let mut proxy =
        reqwest::Proxy::all(url).map_err(|e| ClientError::ProxyAddress(e.to_string()))?;
    if !user.is_empty() {
        proxy = proxy.basic_auth(user, password);
    }
    if !no_proxy.trim().is_empty() {
        proxy = proxy.no_proxy(reqwest::NoProxy::from_string(no_proxy));
    }
    Ok(Some(proxy))
}

/// Whether `spec`'s proxy can be used, said before anything is sent. It
/// reads no file, so it may be asked while drawing.
pub fn check(spec: &ClientSpec) -> Result<(), ClientError> {
    proxy_of(&spec.proxy).map(|_| ())
}

fn build(spec: &ClientSpec) -> Result<reqwest::Client, ClientError> {
    let mut builder = hs_core::ai::http_client_builder();
    if spec.http1 {
        builder = builder.http1_only();
    }
    if spec.http2 {
        // A stream may say nothing for hours.
        let long = std::time::Duration::from_secs(365 * 24 * 3600);
        builder = builder.http2_prior_knowledge().read_timeout(long);
    }
    match proxy_of(&spec.proxy)? {
        Some(proxy) => builder = builder.proxy(proxy),
        None if spec.proxy == ProxySpec::None => builder = builder.no_proxy(),
        None => {}
    }
    if let Some(jar) = &spec.cookies {
        builder = builder.cookie_provider(jar.0.clone());
    }
    if let Some(tls) = &spec.tls {
        // An entry may name an authority only, for a server with a
        // private one that asks for no certificate.
        if !tls.cert.trim().is_empty() {
            let pem = tls.identity_pem().map_err(ClientError::Certificate)?;
            let identity =
                reqwest::Identity::from_pem(&pem).map_err(|e| ClientError::Build(e.to_string()))?;
            builder = builder.identity(identity);
        }
        if let Some(ca) = tls.authorities_pem().map_err(ClientError::Certificate)? {
            let roots = reqwest::Certificate::from_pem_bundle(&ca)
                .map_err(|e| ClientError::Build(e.to_string()))?;
            builder = builder.tls_certs_merge(roots);
        }
    }
    builder
        .build()
        .map_err(|e| ClientError::Build(e.to_string()))
}

/// `url` with what stands between `://` and `@` left out, for a message.
fn without_password(url: &str) -> String {
    match (url.find("://"), url.rfind('@')) {
        (Some(i), Some(at)) if at > i => format!("{}***@{}", &url[..i + 3], &url[at + 1..]),
        _ => url.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn custom(url: &str, password: &str) -> ClientSpec {
        ClientSpec {
            proxy: ProxySpec::Custom {
                url: url.into(),
                user: "ada".into(),
                password: password.into(),
                no_proxy: String::new(),
            },
            cookies: None,
            tls: None,
            http1: false,
            http2: false,
        }
    }

    #[test]
    fn equal_settings_share_a_client_and_other_settings_get_their_own() {
        let clients = Clients::default();
        clients.get(&ClientSpec::default()).unwrap();
        clients.get(&ClientSpec::default()).unwrap();
        assert_eq!(clients.len(), 1);
        clients
            .get(&custom("http://127.0.0.1:3128", "one"))
            .unwrap();
        clients
            .get(&custom("http://127.0.0.1:3128", "one"))
            .unwrap();
        assert_eq!(clients.len(), 2);
        // Another password is another client: the old one would sign in
        // with what was changed.
        clients
            .get(&custom("http://127.0.0.1:3128", "two"))
            .unwrap();
        assert_eq!(clients.len(), 3);
    }

    #[test]
    fn the_cache_keeps_the_most_recent_and_drops_the_rest() {
        let clients = Clients::default();
        let first = custom("http://127.0.0.1:1", "p");
        clients.get(&first).unwrap();
        for port in 2..=KEPT {
            clients
                .get(&custom(&format!("http://127.0.0.1:{port}"), "p"))
                .unwrap();
        }
        assert_eq!(clients.len(), KEPT);
        // Used again, the first is the most recent: the next new one
        // drops the second.
        clients.get(&first).unwrap();
        clients.get(&custom("http://127.0.0.1:999", "p")).unwrap();
        assert_eq!(clients.len(), KEPT);
        let kept = clients.kept.lock();
        assert!(kept.iter().any(|(s, _, _)| *s == first));
        assert!(
            !kept
                .iter()
                .any(|(s, _, _)| *s == custom("http://127.0.0.1:2", "p"))
        );
    }

    #[test]
    fn a_proxy_that_is_not_one_says_so_without_its_password() {
        let clients = Clients::default();
        let e = clients
            .get(&custom("socks5://ada:hunter2secret@127.0.0.1:1080", ""))
            .unwrap_err();
        assert_eq!(e.key(), "api-proxy-bad-scheme");
        assert!(!e.to_string().contains("hunter2secret"), "{e}");
        assert_eq!(e.detail(), "socks5://***@127.0.0.1:1080");
        let e = clients.get(&custom("127.0.0.1:3128", "")).unwrap_err();
        assert_eq!(e, ClientError::ProxyScheme("127.0.0.1:3128".into()));
        assert!(clients.is_empty());
    }

    #[test]
    fn a_spec_is_printed_without_its_password() {
        let text = format!("{:?}", custom("http://127.0.0.1:3128", "hunter2secret"));
        assert!(!text.contains("hunter2secret"), "{text}");
        assert!(text.contains("ada"), "{text}");
    }
}
