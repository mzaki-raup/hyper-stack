//! The HTTP clients a send goes through (docs/tools/api-client.md, the
//! proxy addendum): one per [`ClientSpec`], built on its first use and
//! kept, so two sends with the same settings share a client and its
//! connections.

use std::sync::OnceLock;

use parking_lot::Mutex;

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
    Build(String),
}

impl ClientError {
    /// The Fluent message, which takes `detail`.
    pub fn key(&self) -> &'static str {
        match self {
            ClientError::ProxyScheme(_) => "api-proxy-bad-scheme",
            ClientError::ProxyAddress(_) => "api-proxy-bad-address",
            ClientError::Build(_) => "api-client-failed",
        }
    }

    pub fn detail(&self) -> &str {
        match self {
            ClientError::ProxyScheme(d) | ClientError::ProxyAddress(d) | ClientError::Build(d) => d,
        }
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
            ClientError::Build(d) => write!(f, "The HTTP client could not be made: {d}"),
        }
    }
}

/// How many clients are kept; the least recently used goes first.
const KEPT: usize = 16;

/// Clients by the spec they were built with, most recently used last.
#[derive(Default)]
pub struct Clients {
    kept: Mutex<Vec<(ClientSpec, reqwest::Client)>>,
}

impl Clients {
    /// The client for `spec`, built now when none is kept.
    pub fn get(&self, spec: &ClientSpec) -> Result<reqwest::Client, ClientError> {
        let mut kept = self.kept.lock();
        if let Some(i) = kept.iter().position(|(s, _)| s == spec) {
            let hit = kept.remove(i);
            let client = hit.1.clone();
            kept.push(hit);
            return Ok(client);
        }
        let client = build(spec)?;
        if kept.len() >= KEPT {
            kept.remove(0);
        }
        kept.push((spec.clone(), client.clone()));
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

fn build(spec: &ClientSpec) -> Result<reqwest::Client, ClientError> {
    let mut builder = hs_core::ai::http_client_builder();
    match &spec.proxy {
        ProxySpec::System => {}
        ProxySpec::None => builder = builder.no_proxy(),
        ProxySpec::Custom {
            url,
            user,
            password,
            no_proxy,
        } => {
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
            builder = builder.proxy(proxy);
        }
    }
    if let Some(jar) = &spec.cookies {
        builder = builder.cookie_provider(jar.0.clone());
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
        assert!(kept.iter().any(|(s, _)| *s == first));
        assert!(
            !kept
                .iter()
                .any(|(s, _)| *s == custom("http://127.0.0.1:2", "p"))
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
