//! The HTTP plumbing the REST-based activities share (Automation,
//! Tracker; ADR-029): one client, the credential put on each request the
//! way the service wants it, and the server's refusals said in words.

use std::time::Duration;

use reqwest::{Method, RequestBuilder, Response};
use serde_json::Value;

use crate::service_auth::{Auth, TokenAs};

pub type Result<T> = std::result::Result<T, String>;

#[derive(Clone)]
pub struct Http {
    client: reqwest::Client,
    pub base: String,
    auth: Auth,
    token_as: TokenAs,
    /// Headers every request carries (GitHub's Accept and API version).
    headers: Vec<(&'static str, &'static str)>,
}

/// A refusal in words. The body is the server's own explanation where it
/// gave one, trimmed.
pub fn status_error(status: reqwest::StatusCode, body: &str) -> String {
    let said = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| {
            ["message", "detail", "error", "reason"]
                .iter()
                .find_map(|k| v.get(*k).and_then(Value::as_str).map(String::from))
        })
        .unwrap_or_else(|| {
            let t = body.trim();
            // An HTML error page says nothing useful in a toast.
            if t.starts_with('<') {
                String::new()
            } else {
                t.chars().take(200).collect()
            }
        });
    let what = match status.as_u16() {
        401 => "the server refused the credentials (401)".to_string(),
        403 => "not allowed (403)".to_string(),
        404 => "not found (404) - the server may not offer this".to_string(),
        code => format!("the server answered {code}"),
    };
    if said.is_empty() {
        what
    } else {
        format!("{what}: {said}")
    }
}

/// The eight random bytes and the clock the NTLM handshake binds its
/// responses to.
fn ntlm_entropy() -> negotiate_auth::Entropy {
    use rand::RngCore;
    let mut seed = [0u8; 8];
    rand::rng().fill_bytes(&mut seed);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    negotiate_auth::Entropy::from_unix_time(seed, now)
}

/// What reqwest says of `e`, with the host in place of the whole address: a
/// query, or the path itself, can carry a key.
pub fn error_text(e: &reqwest::Error) -> String {
    match e.url() {
        Some(u) => {
            let host = u.host_str().unwrap_or_default();
            let at = match u.port() {
                Some(p) => format!("{host}:{p}"),
                None => host.to_string(),
            };
            e.to_string().replace(u.as_str(), &at)
        }
        None => e.to_string(),
    }
}

/// A request that never got an answer, in words: reqwest says "error
/// sending request for url", which does not say whether anything is
/// listening.
pub fn transport_error(e: &reqwest::Error) -> String {
    let at = e
        .url()
        .map(|u| {
            let host = u.host_str().unwrap_or_default();
            match u.port() {
                Some(p) => format!("{host}:{p}"),
                None => host.to_string(),
            }
        })
        .unwrap_or_default();
    if e.is_timeout() {
        format!("{at} did not answer in time")
    } else if e.is_connect() {
        format!("nothing answered at {at}: is the server running, and is the URL right?")
    } else {
        // reqwest repeats the whole address, and a query can carry what
        // the user typed (a Hop run's parameters): say the host only.
        error_text(e)
    }
}

/// How a connection checks the server's certificate (ADR-032): verify it
/// against the system's roots plus an optional CA file, or not at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tls {
    /// Off accepts any certificate; the tab says so in red (docs/06 §5).
    pub verify: bool,
    /// A PEM file of extra roots (a company CA), added to the system's.
    pub ca_file: Option<std::path::PathBuf>,
}

impl Default for Tls {
    fn default() -> Self {
        Tls {
            verify: true,
            ca_file: None,
        }
    }
}

/// Follow a redirect while it stays on the same scheme, host and port, and
/// hand back the redirect itself where it leaves (BUG-0210). The HTTP
/// library takes `Authorization` and cookies off there, but not a key in a
/// header of its own (`X-Api-Key`, `PRIVATE-TOKEN`), which would go on.
pub fn same_server_redirects() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|to| {
        let from = to.previous().last();
        if to.previous().len() > 10 {
            to.error("too many redirects")
        } else if from.is_some_and(|f| f.origin() == to.url().origin()) {
            to.follow()
        } else {
            to.stop()
        }
    })
}

/// Where a response that [`same_server_redirects`] handed back leads.
fn elsewhere(resp: &Response) -> Option<reqwest::Url> {
    let to = resp.headers().get("location")?.to_str().ok()?;
    let to = resp.url().join(to).ok()?;
    (resp.status().is_redirection() && matches!(to.scheme(), "http" | "https")).then_some(to)
}

impl Http {
    pub fn new(base: &str, auth: Auth, token_as: TokenAs, timeout: Duration) -> Result<Http> {
        Http::with_tls(base, auth, token_as, timeout, &Tls::default())
    }

    /// [`Http::new`] with the certificate checks a profile asked for.
    pub fn with_tls(
        base: &str,
        auth: Auth,
        token_as: TokenAs,
        timeout: Duration,
        tls: &Tls,
    ) -> Result<Http> {
        let mut builder = reqwest::Client::builder()
            .timeout(timeout)
            .redirect(same_server_redirects())
            // GitHub refuses a request without one.
            .user_agent(concat!("HyperStack/", env!("CARGO_PKG_VERSION")));
        if !tls.verify {
            builder = builder.tls_danger_accept_invalid_certs(true);
        }
        if let Some(path) = tls.ca_file.as_ref().filter(|p| !p.as_os_str().is_empty()) {
            let pem = std::fs::read(path)
                .map_err(|e| format!("the CA file {} could not be read: {e}", path.display()))?;
            let certs = reqwest::Certificate::from_pem_bundle(&pem).map_err(|e| {
                format!(
                    "the CA file {} is not a PEM certificate: {e}",
                    path.display()
                )
            })?;
            if certs.is_empty() {
                return Err(format!(
                    "the CA file {} holds no certificate",
                    path.display()
                ));
            }
            builder = builder.tls_certs_merge(certs);
        }
        let client = builder.build().map_err(|e| e.to_string())?;
        Ok(Http {
            client,
            base: base.trim_end_matches('/').to_string(),
            auth,
            token_as,
            headers: Vec::new(),
        })
    }

    pub fn with_header(mut self, k: &'static str, v: &'static str) -> Self {
        self.headers.push((k, v));
        self
    }

    /// A request to `path` (joined to the base) or to a full URL.
    pub fn request(&self, method: Method, path: &str) -> RequestBuilder {
        self.request_as(method, path, &self.auth)
    }

    /// A request carrying `auth` instead of the client's own credential:
    /// a session whose bearer token changes as it is renewed (IDM,
    /// ADR-032) builds one client and hands each request its token.
    pub fn request_as(&self, method: Method, path: &str, auth: &Auth) -> RequestBuilder {
        let url = if path.starts_with("http://") || path.starts_with("https://") {
            path.to_string()
        } else {
            format!("{}{path}", self.base)
        };
        let mut rb = self.client.request(method, url);
        for (k, v) in &self.headers {
            rb = rb.header(*k, *v);
        }
        auth.apply(rb, self.token_as)
    }

    /// Send, and turn a refusal into words.
    pub async fn send(&self, rb: RequestBuilder) -> Result<Response> {
        // NTLM is a handshake, not a header (ADR-036).
        if let Auth::Ntlm { user, password } = &self.auth {
            return self.send_ntlm(rb, user, password).await;
        }
        let (client, req) = rb.build_split();
        let req = req.map_err(|e| transport_error(&e))?;
        let reads = matches!(*req.method(), Method::GET | Method::HEAD);
        let mut resp = client.execute(req).await.map_err(|e| transport_error(&e))?;
        // A job's log or an artifact is often kept on a storage host, whose
        // address is signed: it is read there without the credential. A
        // write is not sent on.
        if let Some(to) = elsewhere(&resp) {
            if !reads {
                return Err(format!(
                    "the server sends this request on to {}, and it was not sent there: use that address if it is the right one",
                    to.host_str().unwrap_or_default()
                ));
            }
            let host = to.host_str().unwrap_or_default().to_string();
            resp = client
                .get(to)
                .send()
                .await
                .map_err(|e| transport_error(&e))?;
            if !resp.status().is_success() {
                let status = resp.status();
                let body = resp.text().await.unwrap_or_default();
                return Err(format!(
                    "the server sent this request on to {host}, which was not given the credentials: {}",
                    status_error(status, &body)
                ));
            }
        }
        if resp.status().is_success() {
            return Ok(resp);
        }
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        Err(status_error(status, &body))
    }

    /// The Type 1 message goes with the first request, the server's Type 2
    /// challenge comes back on a 401, and the Type 3 answer goes with the
    /// replayed request. The body is sent twice; a reader sends GETs.
    async fn send_ntlm(&self, rb: RequestBuilder, user: &str, password: &str) -> Result<Response> {
        let replay = rb
            .try_clone()
            .ok_or("This request cannot be replayed for NTLM.")?;
        let mut handshake = negotiate_auth::Handshake::new(
            negotiate_auth::Scheme::Ntlm,
            negotiate_auth::Identity::new(user, password),
            ntlm_entropy(),
        );
        let first = handshake.initial().map_err(|e| e.to_string())?;
        let resp = rb
            .header("Authorization", &first)
            .send()
            .await
            .map_err(|e| transport_error(&e))?;
        if resp.status().is_success() {
            return Ok(resp);
        }
        let status = resp.status();
        let challenge = resp
            .headers()
            .get("www-authenticate")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_string();
        if !challenge.to_ascii_uppercase().contains("NTLM") {
            let body = resp.text().await.unwrap_or_default();
            return Err(status_error(status, &body));
        }
        let third = handshake.advance(&challenge).map_err(|e| e.to_string())?;
        let resp = replay
            .header("Authorization", &third)
            .send()
            .await
            .map_err(|e| transport_error(&e))?;
        if resp.status().is_success() {
            return Ok(resp);
        }
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        Err(status_error(status, &body))
    }

    pub async fn json(&self, rb: RequestBuilder) -> Result<Value> {
        let text = self
            .send(rb)
            .await?
            .text()
            .await
            .map_err(|e| e.to_string())?;
        if text.trim().is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_str(&text).map_err(|e| format!("the server's answer was not JSON: {e}"))
    }

    pub async fn get_json(&self, path: &str) -> Result<Value> {
        self.json(self.request(Method::GET, path)).await
    }

    pub async fn get_text(&self, path: &str) -> Result<String> {
        self.send(self.request(Method::GET, path))
            .await?
            .text()
            .await
            .map_err(|e| e.to_string())
    }
}

/// Whether `base` is github.com's API, which has no version to report.
pub fn is_github_cloud(base: &str) -> bool {
    base.trim_end_matches('/')
        .eq_ignore_ascii_case("https://api.github.com")
}

/// A GitHub Enterprise Server's version, from `/meta`; empty on
/// github.com, and empty rather than an error when it is refused: a
/// header shows no version then (CR-0100). Shared by Automation and
/// Tracker, which may not depend on each other.
pub async fn github_enterprise_version(http: &Http) -> String {
    if is_github_cloud(&http.base) {
        return String::new();
    }
    http.get_json("/meta")
        .await
        .map(|v| s(&v, "installed_version"))
        .unwrap_or_default()
}

/// A string field, or "".
pub fn s(v: &Value, k: &str) -> String {
    match v.get(k) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

/// A path segment, percent-encoded.
pub fn seg(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Answers each connection with what `reply` makes of its request, and
    /// keeps the requests.
    fn server(
        reply: impl Fn(&str) -> String + Send + 'static,
    ) -> (String, std::sync::Arc<parking_lot::Mutex<Vec<String>>>) {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
        let at = format!("http://{}", l.local_addr().expect("an address"));
        let seen = std::sync::Arc::new(parking_lot::Mutex::new(Vec::new()));
        let kept = seen.clone();
        std::thread::spawn(move || {
            for mut c in l.incoming().flatten() {
                let mut buf = [0u8; 4096];
                let n = c.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_ascii_lowercase();
                let out = reply(&req);
                kept.lock().push(req);
                let _ = c.write_all(out.as_bytes());
            }
        });
        (at, seen)
    }

    /// BUG-0210: a key in a header of its own never leaves its server; a
    /// file kept elsewhere is still read, and a write is not sent on.
    #[test]
    fn a_key_does_not_follow_a_redirect_to_another_server() {
        const OK: &str = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok";
        let to = |l: &str| {
            format!(
                "HTTP/1.1 307 T\r\nLocation: {l}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            )
        };
        let (other, seen_there) = server(|_| OK.to_string());
        let (away, near) = (to(&format!("{other}/file")), to("/here"));
        let (base, seen_here) = server(move |req| match req {
            r if r.contains(" /away") => away.clone(),
            r if r.contains(" /near") => near.clone(),
            _ => OK.to_string(),
        });
        let auth = Auth::ApiKey {
            header: "PRIVATE-TOKEN".into(),
            key: "key-3391".into(),
        };
        let http = Http::new(&base, auth, TokenAs::Bearer, Duration::from_secs(5)).expect("client");
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        assert_eq!(rt.block_on(http.get_text("/near")).expect("followed"), "ok");
        assert!(seen_here.lock().iter().all(|r| r.contains("key-3391")));
        assert_eq!(rt.block_on(http.get_text("/away")).expect("read"), "ok");
        let post = http.request(Method::POST, "/away");
        assert!(rt.block_on(http.send(post)).is_err(), "a write stops");
        let there = seen_there.lock();
        assert_eq!(there.len(), 1, "only the read went there");
        assert!(!there[0].contains("key-3391"), "{}", there[0]);
    }

    /// A request that fails for a reason of its own names the host, never
    /// the whole address: a Hop run's parameters travel in the query
    /// (FEAT-0142's review).
    #[test]
    fn a_transport_error_never_repeats_the_query() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        let e = rt
            .block_on(
                reqwest::Client::new()
                    .get("ftp://files.example:2121/run?DB_PASSWORD=hunter2-77")
                    .send(),
            )
            .expect_err("not an http address");
        let said = transport_error(&e);
        assert!(!said.contains("hunter2-77"), "{said}");
        assert!(said.contains("files.example:2121"), "{said}");
    }

    /// CR-0100: only an Enterprise Server is asked for its version.
    #[test]
    fn github_dot_com_is_told_from_an_enterprise_server() {
        assert!(is_github_cloud("https://api.github.com"));
        assert!(is_github_cloud("https://API.github.com/"));
        assert!(!is_github_cloud("https://github.example.com/api/v3"));
    }

    /// CR-0100: github.com is not asked, and a server that cannot be
    /// reached gives no version rather than an error.
    #[test]
    fn a_github_version_that_cannot_be_read_is_empty() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        let at = |base: &str| {
            Http::new(base, Auth::None, TokenAs::Bearer, Duration::from_secs(2)).expect("client")
        };
        assert_eq!(
            rt.block_on(github_enterprise_version(&at("https://api.github.com"))),
            ""
        );
        // Port 9 on loopback: nothing listens there.
        assert_eq!(
            rt.block_on(github_enterprise_version(&at("http://127.0.0.1:9/api/v3"))),
            ""
        );
    }

    #[test]
    fn a_refusal_says_what_the_server_said() {
        let e = status_error(
            reqwest::StatusCode::FORBIDDEN,
            r#"{"message":"Resource not accessible by integration"}"#,
        );
        assert_eq!(
            e,
            "not allowed (403): Resource not accessible by integration"
        );
        // An HTML error page is not quoted.
        assert_eq!(
            status_error(reqwest::StatusCode::UNAUTHORIZED, "<html>…</html>"),
            "the server refused the credentials (401)"
        );
    }

    /// A port nothing listens on, held for as long as the socket lives: bound
    /// but never listening, so a connection is refused and no other test is
    /// given the port meanwhile (BUG-0159). Port 9 is no good: Windows'
    /// Simple TCP/IP Services listens there (BUG-0150).
    fn held_port() -> (socket2::Socket, u16) {
        let s = socket2::Socket::new(
            socket2::Domain::IPV4,
            socket2::Type::STREAM,
            Some(socket2::Protocol::TCP),
        )
        .expect("a socket");
        s.bind(&std::net::SocketAddr::from(([127, 0, 0, 1], 0)).into())
            .expect("bound");
        let port = s
            .local_addr()
            .ok()
            .and_then(|a| a.as_socket())
            .expect("its address")
            .port();
        (s, port)
    }

    /// BUG-0159: while the socket lives, no listener can take its port.
    #[test]
    fn a_held_port_is_not_given_to_anyone_else() {
        let (_held, port) = held_port();
        assert!(
            std::net::TcpListener::bind(("127.0.0.1", port)).is_err(),
            "port {port} was taken by another listener while held"
        );
    }

    #[test]
    fn a_server_that_is_not_there_is_named() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        let (_held, port) = held_port();
        let e = rt
            .block_on(
                reqwest::Client::new()
                    .get(format!("http://127.0.0.1:{port}/"))
                    .send(),
            )
            .unwrap_err();
        assert_eq!(
            transport_error(&e),
            format!(
                "nothing answered at 127.0.0.1:{port}: is the server running, and is the URL right?"
            )
        );
    }

    #[test]
    fn a_request_can_carry_its_own_credential() {
        let http = Http::new(
            "http://h/",
            Auth::Token {
                user: String::new(),
                token: "old".into(),
            },
            TokenAs::Bearer,
            Duration::from_secs(5),
        )
        .expect("client");
        let fresh = Auth::Token {
            user: String::new(),
            token: "fresh".into(),
        };
        let req = http
            .request_as(Method::GET, "/admin/realms", &fresh)
            .build()
            .expect("request");
        assert_eq!(req.url().as_str(), "http://h/admin/realms");
        assert_eq!(
            req.headers()
                .get("authorization")
                .and_then(|v| v.to_str().ok()),
            Some("Bearer fresh")
        );
        // The client's own credential is still what `request` sends.
        let own = http.request(Method::GET, "/x").build().expect("request");
        assert_eq!(
            own.headers()
                .get("authorization")
                .and_then(|v| v.to_str().ok()),
            Some("Bearer old")
        );
    }

    #[test]
    fn tls_options_build_a_client_and_a_bad_ca_file_is_named() {
        let t = |tls: Tls| {
            Http::with_tls(
                "https://h",
                Auth::None,
                TokenAs::Bearer,
                Duration::from_secs(5),
                &tls,
            )
            .map(|_| ())
        };
        assert!(t(Tls::default()).is_ok());
        assert!(
            t(Tls {
                verify: false,
                ca_file: None
            })
            .is_ok()
        );
        let dir = tempfile::tempdir().expect("dir");
        let missing = dir.path().join("none.pem");
        let e = t(Tls {
            verify: true,
            ca_file: Some(missing),
        })
        .unwrap_err();
        assert!(e.contains("could not be read"), "{e}");
        let junk = dir.path().join("junk.pem");
        std::fs::write(&junk, "not a certificate").expect("write");
        let e = t(Tls {
            verify: true,
            ca_file: Some(junk),
        })
        .unwrap_err();
        assert!(
            e.contains("holds no certificate") || e.contains("not a PEM"),
            "{e}"
        );
    }

    #[test]
    fn a_path_segment_is_encoded() {
        assert_eq!(seg("group/app"), "group%2Fapp");
        assert_eq!(seg("deploy staging"), "deploy%20staging");
    }
}
