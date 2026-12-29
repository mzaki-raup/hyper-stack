//! Two environments side by side (docs/04, FEAT-0233): what differs in
//! their variables, their connections and what their servers hold.
//!
//! What a server holds only its tool can read, and **a tool may never
//! depend on another** (ADR-004), so each registers a [`Comparer`] here and
//! the shell asks by connection kind.
//!
//! **No secret leaves this module.** Values are compared whole and turned
//! into a [`Cell`] on the way out: one from the vault, or one whose name
//! says so, is only ever [`Cell::Secret`].

use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use parking_lot::RwLock;
use secrecy::ExposeSecret;

use crate::Services;
use crate::connections::ConnectionProfile;
use crate::environments::{Environments, matched_tier};
use crate::secrets::{SecretRef, SecretStore, looks_secret};

/// One thing a server holds: a workload, a key, a queue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub name: String,
    /// What is compared of it, as `en.ftl` key and value.
    pub facts: Vec<(&'static str, String)>,
}

/// What a server was found to hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reading {
    pub items: Vec<Item>,
    /// Whether this is all of it. When it is not, what is missing here may
    /// only not have been read.
    pub whole: bool,
}

pub type Read = Pin<Box<dyn Future<Output = Result<Reading, String>> + Send>>;

/// Something that can say what the servers of some connection kinds hold.
pub trait Comparer: Send + Sync {
    /// Stable id, used to dedupe registrations.
    fn id(&self) -> &str;
    fn handles(&self, kind: &str) -> bool;
    /// Get ready to read `c`'s server. Called on the UI thread, so it only
    /// takes what it needs from `s`; the future does the rest elsewhere and
    /// writes nothing. `c.environment` names the environment whose
    /// variables count, for a shared connection too.
    fn read(&self, s: &Services, c: &ConnectionProfile) -> Result<Read, String>;
}

/// The comparers this app has. Cheap to clone; every clone is the same
/// registry.
#[derive(Clone, Default)]
pub struct CompareRegistry {
    inner: Arc<RwLock<Vec<Arc<dyn Comparer>>>>,
}

impl CompareRegistry {
    /// Add a comparer, in place of one registered under the same id.
    pub fn register(&self, c: Arc<dyn Comparer>) {
        let mut all = self.inner.write();
        all.retain(|x| x.id() != c.id());
        all.push(c);
    }

    pub fn for_kind(&self, kind: &str) -> Option<Arc<dyn Comparer>> {
        self.inner.read().iter().find(|c| c.handles(kind)).cloned()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Standing {
    /// A side did not answer; its cell says what went wrong.
    Failed,
    Different,
    OnlyLeft,
    OnlyRight,
    /// It cannot be told: the vault is locked, or a side was not read whole.
    Unknown,
    Same,
}

/// A value as it may be shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cell {
    Missing,
    /// It is there, and that is all that is said of it.
    Secret,
    Text(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub name: String,
    /// The setting compared, where a thing has several: a field's name or
    /// an `en.ftl` key.
    pub fact: String,
    pub left: Cell,
    pub right: Cell,
    pub standing: Standing,
}

/// One side of a comparison before it is made fit to show.
struct Value {
    /// As it was written, a reference to the vault and all.
    raw: String,
    /// The value with its secrets filled in; `None` when one could not be.
    real: Option<String>,
    cell: Cell,
}

fn row(name: &str, fact: &str, l: Option<Value>, r: Option<Value>) -> Row {
    let standing = match (&l, &r) {
        (Some(_), None) => Standing::OnlyLeft,
        (None, Some(_)) => Standing::OnlyRight,
        // The same reference is the same secret, the vault locked or not.
        (Some(l), Some(r)) if l.raw == r.raw => Standing::Same,
        (Some(l), Some(r)) => match (&l.real, &r.real) {
            (Some(a), Some(b)) if a == b => Standing::Same,
            (Some(_), Some(_)) => Standing::Different,
            _ => Standing::Unknown,
        },
        (None, None) => Standing::Same,
    };
    let cell = |v: Option<Value>| v.map_or(Cell::Missing, |v| v.cell);
    Row {
        name: name.into(),
        fact: fact.into(),
        left: cell(l),
        right: cell(r),
        standing,
    }
}

/// `text` as `key`'s value: what it is, and what may be shown of it.
fn value(key: &str, text: &str, secrets: &dyn SecretStore) -> Value {
    let (real, from_vault) = filled(text, secrets);
    let cell = if from_vault || looks_secret(key) {
        Cell::Secret
    } else {
        shown(text)
    };
    Value {
        raw: text.into(),
        real,
        cell,
    }
}

/// `text` with every `secret:<ulid>` in it read from the vault, and whether
/// there was one.
fn filled(text: &str, secrets: &dyn SecretStore) -> (Option<String>, bool) {
    const REF: &str = "secret:";
    let (mut out, mut rest, mut any) = (String::new(), text, false);
    while let Some(at) = rest.find(REF) {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        let id = tail[REF.len()..]
            .find(|c: char| !c.is_ascii_alphanumeric())
            .map_or(tail.len(), |n| n + REF.len());
        match SecretRef::parse(&tail[..id]) {
            Some(r) => {
                any = true;
                match secrets.get(&r) {
                    Ok(v) => out.push_str(v.expose_secret()),
                    Err(_) => return (None, true),
                }
            }
            None => out.push_str(&tail[..id]),
        }
        rest = &tail[id..];
    }
    out.push_str(rest);
    (Some(out), any)
}

/// `text` as it may be shown: without a sign-in in an address, and not at
/// all when a part of it is named like a secret.
fn shown(text: &str) -> Cell {
    if carries_secret(text) {
        Cell::Secret
    } else {
        Cell::Text(without_sign_in(text))
    }
}

/// Whether a value holds a secret of its own: `Password=x` in a connection
/// string, `?token=x` in an address, a header, a bare token.
fn carries_secret(text: &str) -> bool {
    let start = text.trim_start();
    if ["Bearer ", "Basic ", "eyJ"]
        .iter()
        .any(|p| start.starts_with(p))
    {
        return true;
    }
    text.match_indices(['=', ':']).any(|(at, _)| {
        let before = text[..at].trim_end_matches(|c: char| c.is_whitespace() || "\"'".contains(c));
        let word = before
            .rfind(|c: char| !(c.is_alphanumeric() || "_-".contains(c)))
            .map_or(before, |i| {
                let c = before[i..].chars().next().map_or(1, char::len_utf8);
                &before[i + c..]
            });
        looks_secret(word)
    })
}

/// Every address in `text` without its user name and password:
/// `postgres://***@host/shop`.
fn without_sign_in(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("://") {
        let (head, tail) = rest.split_at(at + 3);
        out.push_str(head);
        let end = |stop: &dyn Fn(char) -> bool| tail.find(stop).unwrap_or(tail.len());
        let whole = end(&|c| c.is_whitespace() || "\"'".contains(c));
        let host = end(&|c| c.is_whitespace() || "\"'/?#".contains(c));
        // A password with a `/` in it, not escaped, ends at a later `@`:
        // what follows the first `:` is then no port.
        let port = tail[..host].split_once(':').map(|(_, p)| p);
        let within = match port {
            Some(p) if !p.chars().all(|c| c.is_ascii_digit()) => whole,
            _ => host,
        };
        if let Some(at) = tail[..within].rfind('@') {
            out.push_str("***");
            rest = &tail[at..];
        } else {
            rest = tail;
        }
    }
    out.push_str(rest);
    out
}

/// What each environment's variables come to: its own, its parent's and
/// the globals.
pub fn variables(
    envs: &Environments,
    left: &str,
    right: &str,
    secrets: &dyn SecretStore,
) -> Vec<Row> {
    let all = |id: &str| -> BTreeMap<String, String> {
        envs.available_vars(Some(id)).into_iter().collect()
    };
    both(&all(left), &all(right), |k, v| value(k, v, secrets))
        .map(|(k, l, r)| row(&k, "", l, r))
        .collect()
}

/// Two maps walked together, by key.
fn both<'a, T>(
    left: &'a BTreeMap<String, T>,
    right: &'a BTreeMap<String, T>,
    show: impl Fn(&str, &T) -> Value + 'a,
) -> impl Iterator<Item = (String, Option<Value>, Option<Value>)> + 'a {
    let mut keys: Vec<&String> = left.keys().chain(right.keys()).collect();
    keys.sort();
    keys.dedup();
    keys.into_iter().map(move |k| {
        let of = |m: &'a BTreeMap<String, T>| m.get(k).map(|v| show(k, v));
        (k.clone(), of(left), of(right))
    })
}

/// A connection of each environment that stand for the same thing.
#[derive(Debug, Clone, PartialEq)]
pub struct Pair {
    pub kind: String,
    /// Without the words that name the environment.
    pub name: String,
    pub left: Option<ConnectionProfile>,
    pub right: Option<ConnectionProfile>,
}

/// The connections of two environments, paired by kind and name.
pub fn pairs(all: &[ConnectionProfile], envs: &Environments, left: &str, right: &str) -> Vec<Pair> {
    let name = |id: &str| envs.by_id(id).map(|e| e.name.clone()).unwrap_or_default();
    // By kind and bare name, in the order of their full names.
    let side = |id: &str, other: &str| {
        // What both are called by tells neither apart: `Shop` of
        // `Shop Dev` and `Shop Production` stays in the names.
        let other = words(&name(other));
        let mut env = words(&name(id));
        env.retain(|w| !other.contains(w));
        let mut own: Vec<&ConnectionProfile> = all
            .iter()
            .filter(|c| c.environment.as_deref() == Some(id))
            .collect();
        own.sort_by_cached_key(|c| (c.kind.clone(), c.name.to_lowercase()));
        own.into_iter()
            .map(|c| (c.kind.clone(), bare(&c.name, &env), c.clone()))
            .collect::<Vec<_>>()
    };
    let (mut l, mut r) = (side(left, right), side(right, left));
    let mut out = Vec::new();
    let mut pair = |kind: String, name: String, a, b| {
        out.push(Pair {
            kind,
            name,
            left: a,
            right: b,
        });
    };
    let mut alone = Vec::new();
    for (kind, name, c) in l.drain(..) {
        match r.iter().position(|(k, n, _)| *k == kind && *n == name) {
            Some(at) => pair(kind, name, Some(c), Some(r.remove(at).2)),
            None => alone.push((kind, name, c)),
        }
    }
    // One of a kind left over on each side: there is nothing else either
    // could be.
    let left_over = |list: &[(String, String, ConnectionProfile)], kind: &str| {
        list.iter().filter(|(k, ..)| k == kind).count() == 1
    };
    let single: Vec<String> = alone
        .iter()
        .map(|(k, ..)| k.clone())
        .filter(|k| left_over(&alone, k) && left_over(&r, k))
        .collect();
    for (kind, name, c) in alone {
        let other = single
            .contains(&kind)
            .then(|| r.iter().position(|(k, ..)| *k == kind))
            .flatten();
        match other {
            Some(at) => {
                let (_, n, b) = r.remove(at);
                pair(kind, format!("{name} / {n}"), Some(c), Some(b));
            }
            None => pair(kind, name, Some(c), None),
        }
    }
    for (kind, name, c) in r {
        pair(kind, name, None, Some(c));
    }
    // One of no environment is every environment's; it differs where a
    // variable does.
    for c in all.iter().filter(|c| c.environment.is_none()) {
        if fields(c).values().any(|v| v.contains("{{")) {
            let of = |id: &str| ConnectionProfile {
                environment: Some(id.into()),
                ..c.clone()
            };
            pair(
                c.kind.clone(),
                c.name.clone(),
                Some(of(left)),
                Some(of(right)),
            );
        }
    }
    out.sort_by_cached_key(|p| (p.kind.clone(), p.name.to_lowercase()));
    out
}

fn words(s: &str) -> Vec<String> {
    s.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

/// A connection's name without the words that name its environment, in
/// lower case; the whole name where nothing else is left.
fn bare(name: &str, env: &[String]) -> String {
    let kept: Vec<String> = words(name)
        .into_iter()
        .filter(|w| !env.contains(w) && matched_tier(w).is_none())
        .collect();
    if kept.is_empty() {
        name.to_lowercase()
    } else {
        kept.join(" ")
    }
}

/// A connection's fields by their path (`db.host`), and whether it is
/// read-only.
fn fields(c: &ConnectionProfile) -> BTreeMap<String, String> {
    fn walk(path: &str, v: &toml::Value, out: &mut BTreeMap<String, String>) {
        let text = match v {
            toml::Value::Table(t) => {
                for (k, v) in t {
                    let at = if path.is_empty() {
                        k.clone()
                    } else {
                        format!("{path}.{k}")
                    };
                    walk(&at, v, out);
                }
                return;
            }
            toml::Value::String(s) => s.clone(),
            other => other.to_string(),
        };
        // A field left empty is one not set.
        if !text.is_empty() {
            out.insert(path.to_string(), text);
        }
    }
    let mut out = BTreeMap::new();
    for (k, v) in &c.fields {
        walk(k, v, &mut out);
    }
    out.insert("read_only".into(), c.read_only.to_string());
    out
}

/// What differs in the fields of `p`'s connections, their variables filled
/// in; one line for a connection the other environment does not have.
pub fn connection(p: &Pair, envs: &Environments, secrets: &dyn SecretStore) -> Vec<Row> {
    let (Some(l), Some(r)) = (&p.left, &p.right) else {
        let there = |c: &Option<ConnectionProfile>| {
            c.as_ref().map(|c| Value {
                raw: c.name.clone(),
                real: None,
                cell: Cell::Text(c.name.clone()),
            })
        };
        return vec![row(&p.name, "", there(&p.left), there(&p.right))];
    };
    let all = |c: &ConnectionProfile| -> BTreeMap<String, (String, String)> {
        let env = c.environment.as_deref();
        let fill = |v: String| (envs.substitute_lenient(&v, env), v);
        fields(c).into_iter().map(|(k, v)| (k, fill(v))).collect()
    };
    let show = |k: &str, (full, raw): &(String, String)| {
        let mut v = value(k.rsplit('.').next().unwrap_or(k), full, secrets);
        // A variable that is named like a secret stays one here.
        if raw.split("{{").skip(1).any(|x| {
            let name = x.split("}}").next().unwrap_or_default();
            looks_secret(name.trim())
        }) {
            v.cell = Cell::Secret;
        }
        v
    };
    both(&all(l), &all(r), show)
        .map(|(k, a, b)| row(&p.name, &k, a, b))
        .collect()
}

/// What two servers were found to hold, or one line that says which of
/// them did not answer.
pub fn servers(
    name: &str,
    left: &Result<Reading, String>,
    right: &Result<Reading, String>,
) -> Vec<Row> {
    if let (Ok(l), Ok(r)) = (left, right) {
        return readings(l, r);
    }
    let said = |r: &Result<Reading, String>| match r {
        Ok(_) => Cell::Missing,
        Err(e) => Cell::Text(without_sign_in(e)),
    };
    vec![Row {
        name: name.into(),
        fact: String::new(),
        left: said(left),
        right: said(right),
        standing: Standing::Failed,
    }]
}

fn readings(left: &Reading, right: &Reading) -> Vec<Row> {
    fn by_name(r: &Reading) -> HashMap<&str, &Item> {
        r.items.iter().map(|i| (i.name.as_str(), i)).collect()
    }
    let (l, r) = (by_name(left), by_name(right));
    let mut names: Vec<&str> = l.keys().chain(r.keys()).copied().collect();
    names.sort_unstable();
    names.dedup();
    let text = |v: &str| Value {
        raw: v.to_string(),
        real: Some(v.to_string()),
        // A comparer names what it hands over: nothing secret is in it but
        // what an address may carry.
        cell: Cell::Text(without_sign_in(v)),
    };
    let mut out = Vec::new();
    for name in names {
        let (a, b) = (l.get(name), r.get(name));
        let facts = |i: Option<&&Item>| -> Vec<(&'static str, String)> {
            i.map(|i| i.facts.clone()).unwrap_or_default()
        };
        let (fa, fb) = (facts(a), facts(b));
        let mut keys: Vec<&str> = fa.iter().chain(&fb).map(|(k, _)| *k).collect();
        keys.sort_unstable();
        keys.dedup();
        let of = |f: &[(&'static str, String)], k: &str| {
            f.iter().find(|(x, _)| *x == k).map(|(_, v)| text(v))
        };
        // One that a side does not have is one line, whatever it is made of.
        if keys.is_empty() || (keys.len() > 1 && (a.is_none() || b.is_none())) {
            let there = |i: Option<&&Item>| i.map(|_| text(name));
            out.push(row(name, "", there(a), there(b)));
            continue;
        }
        for k in keys {
            out.push(row(name, k, of(&fa, k), of(&fb, k)));
        }
    }
    // What a side does not show may only not have been read there.
    for r in &mut out {
        let unread = match r.standing {
            Standing::OnlyLeft => !right.whole,
            Standing::OnlyRight => !left.whole,
            _ => false,
        };
        if unread {
            r.standing = Standing::Unknown;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::environments::Environment;
    use crate::secrets::{KdfParams, VaultStore};
    use secrecy::SecretString;

    fn store(dir: &std::path::Path) -> VaultStore {
        let v = VaultStore::new(&dir.join("v.hsv"), KdfParams::FAST);
        v.initialize(&SecretString::from("made-up")).unwrap();
        v
    }

    fn envs(dir: &std::path::Path, vars: [&[(&str, &str)]; 2]) -> (Environments, String, String) {
        let mut all = Environments::load(dir);
        let ids: Vec<String> = ["Dev", "Production"]
            .iter()
            .zip(vars)
            .map(|(name, vars)| {
                let e = Environment {
                    name: name.to_string(),
                    variables: vars
                        .iter()
                        .map(|(k, v)| (k.to_string(), v.to_string()))
                        .collect(),
                    ..Default::default()
                };
                let id = e.id.clone();
                all.upsert(e).unwrap();
                id
            })
            .collect();
        (all, ids[0].clone(), ids[1].clone())
    }

    fn conn(name: &str, kind: &str, env: Option<&str>, table: &str) -> ConnectionProfile {
        ConnectionProfile {
            name: name.into(),
            kind: kind.into(),
            environment: env.map(str::to_string),
            fields: table.parse().unwrap(),
            ..Default::default()
        }
    }

    fn find<'a>(rows: &'a [Row], name: &str, fact: &str) -> &'a Row {
        rows.iter()
            .find(|r| r.name == name && r.fact == fact)
            .unwrap_or_else(|| panic!("no {name} {fact} in {rows:?}"))
    }

    #[test]
    fn a_secret_says_same_or_different_and_never_its_value() {
        let dir = tempfile::tempdir().unwrap();
        let v = store(dir.path());
        let put = |x: &str| {
            let r = v.create("t", &SecretString::from(x)).unwrap();
            r.to_string_ref()
        };
        let (a, b, c) = (put("zq7-one"), put("zq7-one"), put("zq7-two"));
        let (all, l, r) = envs(
            dir.path(),
            [
                &[
                    ("same", &a),
                    ("other", &a),
                    ("API_KEY", "zq7-plain"),
                    ("url", "amqp://u:zq7-in@h/x"),
                ],
                &[
                    ("same", &b),
                    ("other", &c),
                    ("API_KEY", "zq7-plain2"),
                    ("url", "amqp://u:zq7-in2@h/x"),
                ],
            ],
        );
        let rows = variables(&all, &l, &r, &v);
        assert_eq!(find(&rows, "same", "").standing, Standing::Same);
        assert_eq!(find(&rows, "other", "").standing, Standing::Different);
        assert_eq!(find(&rows, "API_KEY", "").left, Cell::Secret);
        let url = find(&rows, "url", "");
        assert_eq!(url.left, Cell::Text("amqp://***@h/x".into()));
        assert_eq!(url.standing, Standing::Different);
        assert!(!format!("{rows:?}").contains("zq7"), "{rows:?}");

        // One secret that both use.
        let (all2, l2, r2) = envs(dir.path(), [&[("one", &a)], &[("one", &a)]]);
        v.lock();
        let one = &variables(&all2, &l2, &r2, &v)[0];
        assert_eq!((one.standing, &one.left), (Standing::Same, &Cell::Secret));
        let rows = variables(&all, &l, &r, &v);
        assert_eq!(find(&rows, "same", "").standing, Standing::Unknown);
        assert_eq!(find(&rows, "same", "").left, Cell::Secret);
    }

    #[test]
    fn connections_are_paired_without_their_environments_words() {
        let dir = tempfile::tempdir().unwrap();
        let v = store(dir.path());
        let (all, l, r) = envs(
            dir.path(),
            [
                &[("host", "dev.test"), ("db_pass", "zq7-d")],
                &[("host", "live.test"), ("db_pass", "zq7-p")],
            ],
        );
        let conns = [
            conn(
                "Shop DB dev",
                "db",
                Some(&l),
                "db = { host = 'a', port = 1 }",
            ),
            conn(
                "Shop DB (Production)",
                "db",
                Some(&r),
                "db = { host = 'b', port = 1 }",
            ),
            conn("Orders DB dev", "db", Some(&l), "db = { host = 'a' }"),
            conn("Cache", "redis", Some(&l), ""),
            conn("Sessions prod", "redis", Some(&r), ""),
            conn(
                "Shared",
                "nats",
                None,
                "queue = { host = '{{host}}', user = '{{db_pass}}' }",
            ),
            conn("Fixed", "nats", None, "queue = { host = 'x' }"),
        ];
        let p = pairs(&conns, &all, &l, &r);
        let names: Vec<_> = p
            .iter()
            .map(|p| (p.name.as_str(), p.left.is_some(), p.right.is_some()))
            .collect();
        assert_eq!(
            names,
            [
                ("orders db", true, false),
                ("shop db", true, true),
                ("Shared", true, true),
                ("cache / sessions", true, true),
            ]
        );
        let rows = connection(&p[1], &all, &v);
        assert_eq!(
            find(&rows, "shop db", "db.host").standing,
            Standing::Different
        );
        assert_eq!(find(&rows, "shop db", "db.port").standing, Standing::Same);
        assert_eq!(connection(&p[0], &all, &v)[0].standing, Standing::OnlyLeft);
        // A shared one with its variables filled in for each environment.
        let rows = connection(&p[2], &all, &v);
        assert_eq!(
            find(&rows, "Shared", "queue.host").right,
            Cell::Text("live.test".into())
        );
        assert_eq!(find(&rows, "Shared", "queue.user").left, Cell::Secret);
        assert!(!format!("{rows:?}").contains("zq7"), "{rows:?}");
    }

    #[test]
    fn a_word_both_environments_have_stays_in_the_names() {
        let env = |name: &str, id: &str| Environment {
            id: id.into(),
            name: name.into(),
            ..Default::default()
        };
        let dir = tempfile::tempdir().unwrap();
        let mut all = Environments::load(dir.path());
        all.upsert(env("Shop Dev", "l")).unwrap();
        all.upsert(env("Shop Blue", "r")).unwrap();
        let conns = [
            conn("Shop DB dev", "db", Some("l"), ""),
            conn("Shop DB Blue", "db", Some("r"), ""),
            conn("Mail DB blue", "db", Some("r"), ""),
        ];
        let p = pairs(&conns, &all, "l", "r");
        assert_eq!(p.len(), 2);
        assert_eq!(
            (p[0].name.as_str(), p[1].name.as_str()),
            ("mail db", "shop db")
        );
        assert!(p[1].left.is_some() && p[1].right.is_some());
    }

    #[test]
    fn what_was_not_read_is_not_called_missing() {
        let item = |name: &str, image: &str| Item {
            name: name.into(),
            facts: vec![("image", image.into())],
        };
        let left = Reading {
            items: vec![item("web", "web:1"), item("job", "job:1")],
            whole: true,
        };
        let mut right = Reading {
            items: vec![item("web", "web:2"), item("new", "new:1")],
            whole: true,
        };
        let of = |rows: &[Row]| rows.iter().map(|r| r.standing).collect::<Vec<_>>();
        use Standing::*;
        // job, new, web.
        assert_eq!(
            of(&readings(&left, &right)),
            [OnlyLeft, OnlyRight, Different]
        );
        right.whole = false;
        assert_eq!(
            of(&readings(&left, &right)),
            [Unknown, OnlyRight, Different]
        );
    }

    #[test]
    fn a_thing_one_side_lacks_is_one_line() {
        let queue = Item {
            name: "mail".into(),
            facts: vec![("durable", "true".into()), ("type", "classic".into())],
        };
        let of = |items: &[Item]| Reading {
            items: items.to_vec(),
            whole: true,
        };
        let rows = readings(&of(std::slice::from_ref(&queue)), &of(&[]));
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].left, Cell::Text("mail".into()));
        assert_eq!(rows[0].standing, Standing::OnlyLeft);
    }

    #[test]
    fn a_server_that_did_not_answer_is_not_an_empty_one() {
        let ok = Ok(Reading {
            items: Vec::new(),
            whole: true,
        });
        let rows = servers("cache", &ok, &Err("redis://u:zq7@h refused".into()));
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].standing, Standing::Failed);
        assert_eq!(rows[0].right, Cell::Text("redis://***@h refused".into()));
    }

    #[test]
    fn a_secret_inside_a_value_is_not_shown() {
        for (text, out) in [
            ("postgres://app:p@ss/w@h:5/x", "postgres://***@h:5/x"),
            ("https://h:8443/a?x=1", "https://h:8443/a?x=1"),
            ("https://h/mail/me@x.test", "https://h/mail/me@x.test"),
            (
                "a http://u:p@h b https://v:q@i",
                "a http://***@h b https://***@i",
            ),
            ("https://zq7@h/x", "https://***@h/x"),
            ("Server=h;Database=shop", "Server=h;Database=shop"),
            ("größe: 3", "größe: 3"),
        ] {
            assert_eq!(shown(text), Cell::Text(out.into()));
        }
        for text in [
            "Server=h;Password=zq7;Database=shop",
            "Endpoint=x;Account Key=zq7",
            "https://h/x?access_token=zq7",
            "{\"api_key\" : \"zq7\"}",
            "Bearer zq7",
        ] {
            assert_eq!(shown(text), Cell::Secret, "{text}");
        }
    }
}
