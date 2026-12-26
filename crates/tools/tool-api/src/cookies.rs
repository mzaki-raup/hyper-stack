//! The cookie jar (docs/tools/api-client.md, the cookie addendum): one
//! per workspace and environment, given to the HTTP client so a cookie a
//! response sets - a redirect's too - is sent with the requests it
//! matches. Cookies that have an expiry are kept across restarts as one
//! vault entry per jar; no value is written anywhere else.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use cookie_store::{Cookie, CookieDomain, CookieExpiration, CookieStore, RawCookie};
use hs_core::Services;
use hs_core::secrets::{SecretRef, SecretStore};
use parking_lot::Mutex;
use reqwest::header::HeaderValue;
use secrecy::{ExposeSecret, SecretString};

/// The key of the jar that belongs to no environment.
const NO_ENVIRONMENT: &str = "none";

/// Which jar: the workspace's index file and the environment's id.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct JarId {
    /// `<workspace>/api/cookies.json`: which vault entry holds which
    /// environment's jar.
    pub index: PathBuf,
    pub environment: String,
}

/// One cookie, for the Cookies tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CookieRow {
    pub domain: String,
    pub path: String,
    pub name: String,
    pub value: String,
    /// Seconds since 1970, or `None` for a cookie that lasts the session.
    pub expires: Option<i64>,
    pub secure: bool,
    pub http_only: bool,
}

struct Inner {
    store: CookieStore,
    /// What is stored has been read into `store`.
    loaded: bool,
    /// The stored jar as last read or written, so an unchanged jar is not
    /// written again.
    saved: String,
}

/// A workspace and environment's cookies.
pub struct Jar {
    id: JarId,
    /// The vault entry's label.
    label: String,
    vault: Arc<dyn SecretStore>,
    inner: Mutex<Inner>,
    /// Counts the changes, for a view that caches the rows.
    version: AtomicU64,
}

impl Jar {
    pub fn new(id: JarId, label: String, vault: Arc<dyn SecretStore>) -> Self {
        Self {
            id,
            label,
            vault,
            inner: Mutex::new(Inner {
                store: CookieStore::new(),
                loaded: false,
                saved: String::new(),
            }),
            version: AtomicU64::new(0),
        }
    }

    pub fn id(&self) -> &JarId {
        &self.id
    }

    /// Goes up with every change to the jar.
    pub fn version(&self) -> u64 {
        self.version.load(Ordering::Relaxed)
    }

    /// The stored jar has been read, or there was none to read. False
    /// while the vault that holds it is locked.
    pub fn is_loaded(&self) -> bool {
        self.inner.lock().loaded
    }

    /// Read what is stored into the jar, once. With the vault locked this
    /// does nothing and is tried again at the next call; a cookie set
    /// meanwhile wins over the stored one of the same name.
    pub fn load(&self) -> Result<(), String> {
        let mut inner = self.inner.lock();
        if inner.loaded || self.vault.is_locked() {
            return Ok(());
        }
        let Some(entry) = read_index(&self.id.index).remove(&self.id.environment) else {
            inner.loaded = true;
            return Ok(());
        };
        let Some(entry) = SecretRef::parse(&entry) else {
            inner.loaded = true;
            return Ok(());
        };
        // An entry the vault no longer has is a jar with nothing stored.
        let Ok(json) = self.vault.get(&entry) else {
            inner.loaded = true;
            return Ok(());
        };
        let json = json.expose_secret().to_string();
        let stored = cookie_store::serde::json::load(json.as_bytes()).map_err(|e| e.to_string())?;
        let mut all: Vec<Cookie<'static>> = stored.iter_unexpired().cloned().collect();
        all.extend(inner.store.iter_any().cloned());
        inner.store =
            CookieStore::from_cookies(all.into_iter().map(Ok::<_, std::convert::Infallible>), true)
                .unwrap_or_default();
        inner.saved = json;
        inner.loaded = true;
        self.version.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    /// Write the cookies that outlive the session to the vault, when they
    /// differ from what is there. With the vault locked nothing is
    /// written and the jar keeps them for the next call.
    pub fn flush(&self) -> Result<(), String> {
        if self.vault.is_locked() {
            return Ok(());
        }
        self.load()?;
        let mut inner = self.inner.lock();
        let mut json = Vec::new();
        cookie_store::serde::json::save(&inner.store, &mut json).map_err(|e| e.to_string())?;
        let json = String::from_utf8(json).map_err(|e| e.to_string())?;
        if json == inner.saved {
            return Ok(());
        }
        let mut index = read_index(&self.id.index);
        let entry = index
            .get(&self.id.environment)
            .and_then(|r| SecretRef::parse(r));
        let nothing_to_keep = !inner.store.iter_unexpired().any(|c| c.is_persistent());
        match entry {
            None if nothing_to_keep => {}
            None => {
                let made = self
                    .vault
                    .create(&self.label, &SecretString::from(json.clone()))
                    .map_err(|e| e.to_string())?;
                index.insert(self.id.environment.clone(), made.to_string_ref());
                write_index(&self.id.index, &index)?;
            }
            Some(entry) => self
                .vault
                .set(&entry, &self.label, &SecretString::from(json.clone()))
                .map_err(|e| e.to_string())?,
        }
        inner.saved = json;
        Ok(())
    }

    /// The cookies that have not expired, by domain, path and name.
    pub fn rows(&self) -> Vec<CookieRow> {
        let inner = self.inner.lock();
        let mut rows: Vec<CookieRow> = inner
            .store
            .iter_unexpired()
            .map(|c| CookieRow {
                domain: match &c.domain {
                    CookieDomain::HostOnly(d) => d.clone(),
                    CookieDomain::Suffix(d) => format!(".{d}"),
                    CookieDomain::NotPresent | CookieDomain::Empty => String::new(),
                },
                path: String::from(&c.path),
                name: c.name().to_string(),
                value: c.value().to_string(),
                expires: match &c.expires {
                    CookieExpiration::AtUtc(at) => Some(at.unix_timestamp()),
                    CookieExpiration::SessionEnd => None,
                },
                secure: c.secure().unwrap_or(false),
                http_only: c.http_only().unwrap_or(false),
            })
            .collect();
        rows.sort_by(|a, b| {
            (a.domain.trim_start_matches('.'), &a.path, &a.name).cmp(&(
                b.domain.trim_start_matches('.'),
                &b.path,
                &b.name,
            ))
        });
        rows
    }

    /// Take one cookie out, from the jar and from what is stored. Refused
    /// while the vault is locked and the jar has something stored there.
    pub fn remove(&self, row: &CookieRow) -> Result<(), JarError> {
        self.stored_is_reachable()?;
        self.load().map_err(JarError::Failed)?;
        {
            let mut inner = self.inner.lock();
            let domain = row.domain.trim_start_matches('.');
            inner.store.remove(domain, &row.path, &row.name);
        }
        self.version.fetch_add(1, Ordering::Relaxed);
        self.flush().map_err(JarError::Failed)
    }

    /// Empty the jar and delete what is stored of it. Refused while the
    /// vault is locked and the jar has something stored there.
    pub fn clear(&self) -> Result<(), JarError> {
        self.stored_is_reachable()?;
        let mut index = read_index(&self.id.index);
        if let Some(entry) = index.remove(&self.id.environment) {
            if let Some(entry) = SecretRef::parse(&entry) {
                self.vault
                    .delete(&entry)
                    .map_err(|e| JarError::Failed(e.to_string()))?;
            }
            write_index(&self.id.index, &index).map_err(JarError::Failed)?;
        }
        let mut inner = self.inner.lock();
        inner.store.clear();
        inner.saved = String::new();
        inner.loaded = true;
        drop(inner);
        self.version.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    /// An error when the jar has a stored part that the locked vault
    /// keeps out of reach.
    fn stored_is_reachable(&self) -> Result<(), JarError> {
        if self.vault.is_locked() && read_index(&self.id.index).contains_key(&self.id.environment) {
            return Err(JarError::VaultLocked);
        }
        Ok(())
    }
}

/// Why a cookie could not be removed or the jar cleared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JarError {
    /// The stored jar is in the vault, and the vault is locked.
    VaultLocked,
    Failed(String),
}

impl reqwest::cookie::CookieStore for Jar {
    fn set_cookies(
        &self,
        cookie_headers: &mut dyn Iterator<Item = &HeaderValue>,
        url: &reqwest::Url,
    ) {
        let cookies = cookie_headers.filter_map(|value| {
            let text = std::str::from_utf8(value.as_bytes()).ok()?;
            RawCookie::parse(text.to_string()).ok()
        });
        self.inner.lock().store.store_response_cookies(cookies, url);
        self.version.fetch_add(1, Ordering::Relaxed);
    }

    fn cookies(&self, url: &reqwest::Url) -> Option<HeaderValue> {
        let header = self
            .inner
            .lock()
            .store
            .get_request_values(url)
            .map(|(name, value)| format!("{name}={value}"))
            .collect::<Vec<_>>()
            .join("; ");
        if header.is_empty() {
            return None;
        }
        HeaderValue::from_str(&header).ok()
    }
}

/// A jar as a client is built with it: two handles are equal when they
/// are the same workspace and environment's.
#[derive(Clone)]
pub struct JarHandle(pub Arc<Jar>);

impl PartialEq for JarHandle {
    fn eq(&self, other: &Self) -> bool {
        self.0.id == other.0.id
    }
}

impl Eq for JarHandle {}

impl std::hash::Hash for JarHandle {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.0.id.hash(state);
    }
}

/// Never a cookie: a prepared request is printed by tests and logs.
impl std::fmt::Debug for JarHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("JarHandle").field(&self.0.id).finish()
    }
}

fn jars() -> &'static Mutex<HashMap<JarId, Arc<Jar>>> {
    static JARS: OnceLock<Mutex<HashMap<JarId, Arc<Jar>>>> = OnceLock::new();
    JARS.get_or_init(Default::default)
}

/// The jar of the workspace and the environment that is active now.
pub fn active(s: &Services) -> JarHandle {
    let index = s.workspace.read().root().join("api").join("cookies.json");
    let (environment, name) = {
        let environments = s.environments.read();
        match environments.active_env() {
            Some(e) => (e.id.clone(), e.name.clone()),
            None => (NO_ENVIRONMENT.to_string(), String::new()),
        }
    };
    let id = JarId { index, environment };
    let mut jars = jars().lock();
    let jar = jars.entry(id.clone()).or_insert_with(|| {
        let label = if name.is_empty() {
            "API Client cookies".to_string()
        } else {
            format!("API Client cookies: {name}")
        };
        Arc::new(Jar::new(id, label, s.secrets.clone()))
    });
    JarHandle(jar.clone())
}

fn read_index(path: &std::path::Path) -> BTreeMap<String, String> {
    hs_core::storage::read_json(path).unwrap_or_default()
}

fn write_index(path: &std::path::Path, index: &BTreeMap<String, String>) -> Result<(), String> {
    hs_core::storage::write_json(path, index).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::cookie::CookieStore as _;

    /// A store that is always unlocked and keeps its entries in memory.
    #[derive(Default)]
    struct Memory {
        entries: Mutex<BTreeMap<String, String>>,
        locked: std::sync::atomic::AtomicBool,
    }

    impl SecretStore for Memory {
        fn is_locked(&self) -> bool {
            self.locked.load(Ordering::Relaxed)
        }
        fn exists(&self) -> bool {
            true
        }
        fn unlock(&self, _: &SecretString) -> hs_core::secrets::Result<()> {
            self.locked.store(false, Ordering::Relaxed);
            Ok(())
        }
        fn lock(&self) {
            self.locked.store(true, Ordering::Relaxed);
        }
        fn get(&self, r: &SecretRef) -> hs_core::secrets::Result<SecretString> {
            self.entries
                .lock()
                .get(&r.0)
                .map(|v| SecretString::from(v.clone()))
                .ok_or(hs_core::secrets::SecretError::Locked)
        }
        fn set(
            &self,
            r: &SecretRef,
            _: &str,
            value: &SecretString,
        ) -> hs_core::secrets::Result<()> {
            if self.is_locked() {
                return Err(hs_core::secrets::SecretError::Locked);
            }
            self.entries
                .lock()
                .insert(r.0.clone(), value.expose_secret().to_string());
            Ok(())
        }
        fn delete(&self, r: &SecretRef) -> hs_core::secrets::Result<()> {
            if self.is_locked() {
                return Err(hs_core::secrets::SecretError::Locked);
            }
            self.entries.lock().remove(&r.0);
            Ok(())
        }
        fn list(&self) -> hs_core::secrets::Result<Vec<(SecretRef, String)>> {
            Ok(Vec::new())
        }
    }

    struct Bench {
        dir: tempfile::TempDir,
        vault: Arc<Memory>,
    }

    impl Bench {
        fn new() -> Self {
            Self {
                dir: tempfile::tempdir().unwrap(),
                vault: Arc::default(),
            }
        }

        fn jar(&self, environment: &str) -> Jar {
            Jar::new(
                JarId {
                    index: self.dir.path().join("cookies.json"),
                    environment: environment.into(),
                },
                "API Client cookies".into(),
                self.vault.clone(),
            )
        }
    }

    fn set(jar: &Jar, url: &str, cookies: &[&str]) {
        let values: Vec<HeaderValue> = cookies
            .iter()
            .map(|c| HeaderValue::from_str(c).unwrap())
            .collect();
        jar.set_cookies(&mut values.iter(), &url.parse().unwrap());
    }

    /// The `Cookie` header `url` gets, its cookies by name: the jar
    /// promises which cookies, not their order.
    fn sent(jar: &Jar, url: &str) -> String {
        let header = jar
            .cookies(&url.parse().unwrap())
            .map(|v| v.to_str().unwrap().to_string())
            .unwrap_or_default();
        let mut cookies: Vec<&str> = header.split("; ").collect();
        cookies.sort_unstable();
        cookies.join("; ")
    }

    #[test]
    fn a_cookie_goes_to_the_host_and_path_it_was_set_for_and_no_other() {
        let b = Bench::new();
        let jar = b.jar("dev");
        set(
            &jar,
            "https://shop.example/account/login",
            &[
                "sid=abc; Path=/account; Secure",
                "theme=dark; Domain=shop.example; Path=/",
            ],
        );
        assert_eq!(
            sent(&jar, "https://shop.example/account/orders"),
            "sid=abc; theme=dark"
        );
        // Another path, a host under the domain, plain http, another site.
        assert_eq!(sent(&jar, "https://shop.example/cart"), "theme=dark");
        assert_eq!(sent(&jar, "https://api.shop.example/account"), "theme=dark");
        assert_eq!(sent(&jar, "http://shop.example/account"), "theme=dark");
        assert_eq!(sent(&jar, "https://other.example/account"), "");
    }

    #[test]
    fn a_cookie_is_not_sent_after_it_expires() {
        let b = Bench::new();
        let jar = b.jar("dev");
        set(
            &jar,
            "http://shop.example/",
            &[
                "brief=1; Max-Age=1",
                "gone=1; Expires=Wed, 21 Oct 2015 07:28:00 GMT",
                "kept=1; Max-Age=3600",
            ],
        );
        assert_eq!(sent(&jar, "http://shop.example/"), "brief=1; kept=1");
        std::thread::sleep(std::time::Duration::from_millis(1200));
        assert_eq!(sent(&jar, "http://shop.example/"), "kept=1");
        assert_eq!(jar.rows().len(), 1);
    }

    #[test]
    fn what_has_an_expiry_is_stored_in_the_vault_and_read_back() {
        let b = Bench::new();
        let jar = b.jar("dev");
        set(
            &jar,
            "http://shop.example/",
            &["sid=v4lue-not-for-disk; Max-Age=3600", "tab=session-only"],
        );
        jar.flush().unwrap();

        // The index names the entry and holds no value; the vault has it.
        let index = std::fs::read_to_string(b.dir.path().join("cookies.json")).unwrap();
        assert!(index.contains("secret:"), "{index}");
        assert!(!index.contains("v4lue-not-for-disk"), "{index}");
        let stored = b.vault.entries.lock().values().next().cloned().unwrap();
        assert!(stored.contains("v4lue-not-for-disk"));
        assert!(
            !stored.contains("session-only"),
            "a session cookie is not stored"
        );

        // The app starts again: a new jar of the same environment has it,
        // another environment's does not.
        let again = b.jar("dev");
        again.load().unwrap();
        assert_eq!(
            sent(&again, "http://shop.example/"),
            "sid=v4lue-not-for-disk"
        );
        let other = b.jar("prod");
        other.load().unwrap();
        assert_eq!(sent(&other, "http://shop.example/"), "");
    }

    #[test]
    fn a_locked_vault_keeps_the_jar_for_the_session_and_stores_it_once_unlocked() {
        let b = Bench::new();
        let first = b.jar("dev");
        set(
            &first,
            "http://shop.example/",
            &["old=1; Max-Age=3600", "sid=old; Max-Age=3600"],
        );
        first.flush().unwrap();

        b.vault.lock();
        let jar = b.jar("dev");
        jar.load().unwrap();
        assert!(!jar.is_loaded());
        set(&jar, "http://shop.example/", &["sid=new; Max-Age=3600"]);
        jar.flush().unwrap();
        assert_eq!(sent(&jar, "http://shop.example/"), "sid=new");
        assert_eq!(jar.clear(), Err(JarError::VaultLocked));
        assert_eq!(sent(&jar, "http://shop.example/"), "sid=new");

        // Unlocked: what was stored joins the jar, and the newer value of
        // the same cookie wins.
        b.vault.unlock(&SecretString::from(String::new())).unwrap();
        jar.flush().unwrap();
        assert_eq!(sent(&jar, "http://shop.example/"), "old=1; sid=new");
        let stored = b.vault.entries.lock().values().next().cloned().unwrap();
        assert!(
            stored.contains("new") && !stored.contains("\"sid=old"),
            "{stored}"
        );
    }

    #[test]
    fn remove_takes_one_cookie_out_and_clear_empties_what_is_stored() {
        let b = Bench::new();
        let jar = b.jar("dev");
        set(
            &jar,
            "http://shop.example/",
            &["a=1; Max-Age=3600", "b=2; Max-Age=3600"],
        );
        jar.flush().unwrap();
        let rows = jar.rows();
        assert_eq!(rows.len(), 2);
        jar.remove(&rows[0]).unwrap();
        assert_eq!(sent(&jar, "http://shop.example/"), "b=2");
        let stored = b.vault.entries.lock().values().next().cloned().unwrap();
        assert!(
            !stored.contains("a=1") && stored.contains("b=2"),
            "{stored}"
        );

        jar.clear().unwrap();
        assert_eq!(sent(&jar, "http://shop.example/"), "");
        assert!(b.vault.entries.lock().is_empty());
        let index = std::fs::read_to_string(b.dir.path().join("cookies.json")).unwrap();
        assert!(!index.contains("secret:"), "{index}");
        // Nothing comes back with the next start.
        let again = b.jar("dev");
        again.load().unwrap();
        assert!(again.rows().is_empty());
    }
}
