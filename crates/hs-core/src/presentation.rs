//! Presentation mode (docs/06-security.md §7): while it is on, what the
//! shell draws has `host-1` for a host name or an IP address and `user-1`
//! for a user name, so a window can be shared without them.
//!
//! A name is replaced as a whole token, never as part of a longer word,
//! and always by the same stand-in while the app runs, so two connections
//! still read as two. Only what is drawn changes: a tool, a file and the
//! clipboard keep the real text.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::net::{Ipv4Addr, Ipv6Addr};
use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering};

use parking_lot::Mutex;

use crate::connections::ConnectionProfile;

static ON: AtomicBool = AtomicBool::new(false);
static MASKER: LazyLock<Mutex<Masker>> = LazyLock::new(Mutex::default);

/// Texts masked before are kept, as the same ones are drawn every frame.
const CACHE: usize = 4096;

/// Accounts and hosts every server has. They tell nobody anything, and as
/// words of their own they would mask "Shop Postgres" and "Default"; in
/// `root@db-1` they are masked like any other.
const STOCK: [&str; 13] = [
    "admin",
    "administrator",
    "default",
    "elastic",
    "guest",
    "localhost",
    "mysql",
    "oracle",
    "postgres",
    "root",
    "sa",
    "system",
    "user",
];

pub fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

pub fn set(on: bool) {
    ON.store(on, Ordering::Relaxed);
}

/// The host and user names to look for: those of the saved connections,
/// and this computer's own.
pub fn learn(connections: &[ConnectionProfile]) {
    let mut hosts = HashSet::new();
    let mut users = HashSet::new();
    for c in connections {
        for (key, value) in &c.fields {
            collect(key, value, &mut hosts, &mut users);
        }
    }
    let own = |names: &[&str]| names.iter().find_map(|n| std::env::var(n).ok());
    users.extend(own(&["USERNAME", "USER"]).map(|v| v.to_lowercase()));
    hosts.extend(own(&["COMPUTERNAME", "HOSTNAME"]).map(|v| v.to_lowercase()));
    for names in [&mut hosts, &mut users] {
        names.retain(|n| !STOCK.contains(&n.as_str()));
    }
    let mut m = MASKER.lock();
    if m.hosts != hosts || m.users != users {
        m.hosts = hosts;
        m.users = users;
        m.done.clear();
    }
}

/// `text` as it may be drawn now.
pub fn shown(text: &str) -> Cow<'_, str> {
    if on() {
        Cow::Owned(MASKER.lock().mask(text))
    } else {
        Cow::Borrowed(text)
    }
}

/// The names in one field of a profile, by the words of its key.
fn collect(
    key: &str,
    value: &toml::Value,
    hosts: &mut HashSet<String>,
    users: &mut HashSet<String>,
) {
    match value {
        toml::Value::Table(t) => t.iter().for_each(|(k, v)| collect(k, v, hosts, users)),
        toml::Value::Array(a) => a.iter().for_each(|v| collect(key, v, hosts, users)),
        toml::Value::String(text) => {
            let key = key.to_lowercase();
            let any = |words: &[&str]| key.split('_').any(|k| words.contains(&k));
            if any(&["user", "username", "login"]) {
                let text = text.trim().to_lowercase();
                // DOMAIN\user and user@domain name both.
                users.extend(text.split(['\\', '@']).map(str::to_string));
                users.remove("");
            } else if any(&[
                "host",
                "hosts",
                "hostname",
                "server",
                "servers",
                "address",
                "url",
                "endpoint",
                "brokers",
                "nodes",
                "points",
                "uri",
                "bootstrap",
            ]) {
                for one in text.split([',', ';', ' ']) {
                    let at = one.split_once("://").map_or(one, |(_, rest)| rest);
                    let at = at.split(['/', '?', '#']).next().unwrap_or_default();
                    let at = at.rsplit('@').next().unwrap_or_default();
                    let name = at.split(':').next().unwrap_or_default().trim();
                    if name.contains(|c: char| c.is_alphabetic()) && name.chars().all(is_name) {
                        hosts.insert(name.to_lowercase());
                    }
                }
            }
        }
        _ => {}
    }
}

fn is_name(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '.' | '-' | '_')
}

#[derive(Default)]
struct Masker {
    /// Lower case.
    hosts: HashSet<String>,
    users: HashSet<String>,
    /// The stand-in of each name met so far.
    given: HashMap<(Kind, String), usize>,
    done: HashMap<String, String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Kind {
    Host,
    User,
}

impl Masker {
    fn mask(&mut self, text: &str) -> String {
        if let Some(done) = self.done.get(text) {
            return done.clone();
        }
        let out = self.masked(text);
        if self.done.len() >= CACHE {
            self.done.clear();
        }
        self.done.insert(text.to_string(), out.clone());
        out
    }

    fn masked(&mut self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(first) = rest.chars().next() {
            let before = out_tail(text, rest);
            if let Some(n) = ipv6(rest).filter(|_| !before.ends_with(is_name)) {
                self.put(&mut out, Kind::Host, &rest[..n]);
                rest = &rest[n..];
                continue;
            }
            if !is_name(first) {
                out.push(first);
                rest = &rest[first.len_utf8()..];
                continue;
            }
            let end = rest.find(|c| !is_name(c)).unwrap_or(rest.len());
            // The full stop of a sentence is not the name's.
            let word = rest[..end].trim_end_matches(['.', '-']);
            let n = if word.is_empty() { end } else { word.len() };
            let after = &rest[n..];
            match self.kind(before, &rest[..n], after) {
                Some(kind) => self.put(&mut out, kind, &rest[..n]),
                None => out.push_str(&rest[..n]),
            }
            rest = after;
        }
        out
    }

    /// What the token `word` is, by what stands around it or by its being
    /// a known name.
    fn kind(&self, before: &str, word: &str, after: &str) -> Option<Kind> {
        let low = word.to_lowercase();
        let before_at = |t: &str| t.strip_suffix('@').is_some_and(|t| t.ends_with(is_name));
        let at = after
            .strip_prefix('@')
            .is_some_and(|a| a.starts_with(|c: char| is_name(c) || c == '['));
        // `https://user:password@host`: the name before the password.
        let login = before.ends_with("://")
            && after.starts_with(':')
            && after
                .split(['/', '?', ' '])
                .next()
                .is_some_and(|a| a.contains('@'));
        if at || login {
            Some(Kind::User)
        } else if word.parse::<Ipv4Addr>().is_ok()
            || before_at(before)
            || before.ends_with("://")
            || self.hosts.contains(&low)
        {
            Some(Kind::Host)
        } else if self.users.contains(&low) {
            Some(Kind::User)
        } else {
            None
        }
    }

    fn put(&mut self, out: &mut String, kind: Kind, name: &str) {
        let next = 1 + self.given.keys().filter(|(k, _)| *k == kind).count();
        let n = *self
            .given
            .entry((kind, name.to_lowercase()))
            .or_insert(next);
        let word = match kind {
            Kind::Host => "host",
            Kind::User => "user",
        };
        out.push_str(&format!("{word}-{n}"));
    }
}

/// The part of `text` before `rest`, which is its end.
fn out_tail<'a>(text: &'a str, rest: &str) -> &'a str {
    &text[..text.len() - rest.len()]
}

/// How long the IPv6 address at the start of `text` is.
fn ipv6(text: &str) -> Option<usize> {
    let end = text
        .find(|c: char| !(c.is_ascii_hexdigit() || matches!(c, ':' | '.')))
        .unwrap_or(text.len());
    let word = text[..end].trim_end_matches('.');
    // Not the start of a longer word: `a::b::code`.
    if text[end..].starts_with(is_name) {
        return None;
    }
    word.parse::<Ipv6Addr>().ok().map(|_| word.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn masker() -> Masker {
        Masker {
            hosts: ["db.internal", "bastion"].map(String::from).into(),
            users: ["deploy".to_string()].into(),
            ..Default::default()
        }
    }

    #[test]
    fn names_and_addresses_are_masked_as_whole_tokens() {
        for (text, want) in [
            ("db.internal", "host-1"),
            ("DB.internal:5432/shop", "host-1:5432/shop"),
            ("deploy@10.0.0.5:22", "user-1@host-1:22"),
            ("ana@web-3", "user-1@host-1"),
            (
                "https://ana:pw@api.example.com/v1",
                "https://user-1:user-2@host-1/v1",
            ),
            ("http://api.example.com/v1", "http://host-1/v1"),
            ("[fe80::1]:8080 up", "[host-1]:8080 up"),
            ("at 2001:db8::7.", "at host-1."),
            ("Connected to bastion.", "Connected to host-1."),
            ("deploy", "user-1"),
            // Not those names, and nothing that only looks like an address.
            ("bastions of deployment", "bastions of deployment"),
            ("db.internal.sql", "db.internal.sql"),
            ("main.rs:12 at 10:20:30", "main.rs:12 at 10:20:30"),
            ("std::fs::read", "std::fs::read"),
            ("@types/node", "@types/node"),
            ("1.2.3", "1.2.3"),
            ("Überblick · 数据", "Überblick · 数据"),
        ] {
            assert_eq!(masker().mask(text), want, "{text}");
        }
    }

    #[test]
    fn two_connections_stay_two() {
        let mut m = masker();
        let a = m.mask("deploy@10.0.0.5");
        let b = m.mask("deploy@10.0.0.6");
        assert_eq!((a.as_str(), b.as_str()), ("user-1@host-1", "user-1@host-2"));
        assert_eq!(m.mask("10.0.0.5"), "host-1", "the same one everywhere");
    }

    #[test]
    fn a_profile_tells_its_hosts_and_users() {
        let fields: toml::Table = toml::from_str(
            r#"
            host = "db.internal"
            user = 'CORP\ana'
            url = "https://es.example.com:9200/x"
            brokers = "k1:9092, k2:9092"
            database = "shop"
            secret_key = "secret:01J"
            [tunnel]
            host = "bastion"
            "#,
        )
        .expect("toml");
        let (mut hosts, mut users) = (HashSet::new(), HashSet::new());
        for (k, v) in &fields {
            collect(k, v, &mut hosts, &mut users);
        }
        let mut hosts: Vec<_> = hosts.into_iter().collect();
        hosts.sort();
        assert_eq!(
            hosts,
            ["bastion", "db.internal", "es.example.com", "k1", "k2"]
        );
        assert_eq!(
            users,
            HashSet::from(["corp".to_string(), "ana".to_string()])
        );
    }

    #[test]
    fn a_name_every_server_has_is_masked_only_as_a_login() {
        let fields = toml::from_str("host = \"localhost\"\nuser = \"postgres\"").expect("toml");
        learn(&[ConnectionProfile {
            fields,
            ..Default::default()
        }]);
        let mut m = MASKER.lock();
        assert_eq!(m.mask("Shop Postgres"), "Shop Postgres");
        assert_eq!(m.mask("postgres@db-1"), "user-1@host-1");
    }
}
