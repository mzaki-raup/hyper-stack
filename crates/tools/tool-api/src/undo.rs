//! A deleted request, folder or collection, kept while its toast offers
//! Undo (FEAT-0262). Kept for the process, not by a tab: the tab that
//! deleted a request may have been showing it, and closed with it.
//!
//! What is held is what the collection file held: a secret in it is a
//! `secret:<id>` reference, never its value. The vault keeps the entry
//! while Undo is offered; when the item is not taken back, the entries
//! nothing else names are deleted (BUG-0231).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use hs_core::secrets::{SecretError, SecretRef, SecretStore};

use crate::model::{Collection, Item};

// A handful at most are held, for seconds: boxing would only add a
// pointer to chase on the way back into the tree.
#[allow(clippy::large_enum_variant)]
pub(crate) enum Held {
    /// An item, with the folder it sat in (`None`: the collection's
    /// root) and its row there.
    Item {
        collection: String,
        parent: Option<String>,
        index: usize,
        item: Item,
    },
    Collection(Collection),
}

impl Held {
    /// What its Undo names it by.
    pub(crate) fn token(&self) -> &str {
        match self {
            Held::Item { item, .. } => item.id(),
            Held::Collection(c) => &c.id,
        }
    }

    fn vault_refs(&self) -> Vec<String> {
        match self {
            Held::Item { item, .. } => item.vault_refs(),
            Held::Collection(c) => c.vault_refs(),
        }
    }
}

/// Where a held item was deleted from: the collections it lived among,
/// and the vault its secrets are in.
#[derive(Clone)]
pub(crate) struct Home {
    pub(crate) dir: PathBuf,
    pub(crate) vault: Arc<dyn SecretStore>,
}

struct Entry {
    at: Instant,
    held: Held,
    home: Home,
}

/// Vault entries of items that stayed deleted, still to be removed.
struct Leftover {
    refs: Vec<String>,
    home: Home,
}

struct State {
    held: Vec<Entry>,
    leftover: Vec<Leftover>,
}

static STATE: Mutex<State> = Mutex::new(State {
    held: Vec::new(),
    leftover: Vec::new(),
});

/// The toast's time and a little more, for an Undo clicked as it goes.
pub(crate) const HELD_FOR: Duration = Duration::from_secs(15);

fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// What is past its Undo leaves the held list; its secrets wait for
/// `settle`.
fn expire(st: &mut State, held_for: Duration) {
    let (old, held): (Vec<_>, Vec<_>) = std::mem::take(&mut st.held)
        .into_iter()
        .partition(|e| e.at.elapsed() >= held_for);
    st.held = held;
    for e in old {
        let refs = e.held.vault_refs();
        if !refs.is_empty() {
            st.leftover.push(Leftover { refs, home: e.home });
        }
    }
}

pub(crate) fn hold(held: Held, home: Home) {
    let mut st = state();
    expire(&mut st, HELD_FOR);
    st.held.push(Entry {
        at: Instant::now(),
        held,
        home,
    });
}

pub(crate) fn take(token: &str) -> Option<Held> {
    let mut st = state();
    expire(&mut st, HELD_FOR);
    let at = st.held.iter().position(|e| e.held.token() == token)?;
    Some(st.held.remove(at).held)
}

/// Delete the vault entries of what stayed deleted. Reads the
/// collections and writes the vault: call it off the UI thread.
pub(crate) fn settle() {
    settle_after(HELD_FOR);
}

fn settle_after(held_for: Duration) {
    let (leftover, waiting) = {
        let mut st = state();
        expire(&mut st, held_for);
        // What may still come back keeps its secrets.
        let waiting: HashSet<String> = st.held.iter().flat_map(|e| e.held.vault_refs()).collect();
        (std::mem::take(&mut st.leftover), waiting)
    };
    let mut again = Vec::new();
    for l in leftover {
        if !purge(&l, &waiting) {
            again.push(l);
        }
    }
    if !again.is_empty() {
        state().leftover.extend(again);
    }
}

/// Whether `l` is done with: false while its vault is locked, so it is
/// tried again.
fn purge(l: &Leftover, waiting: &HashSet<String>) -> bool {
    if l.home.vault.is_locked() {
        return false;
    }
    let used = used_in(&l.home.dir);
    for r in &l.refs {
        if used.contains(r) || waiting.contains(r) {
            continue;
        }
        let Some(r) = SecretRef::parse(r) else {
            continue;
        };
        match l.home.vault.delete(&r) {
            Ok(()) | Err(SecretError::NotFound(_)) => {}
            Err(SecretError::Locked) => return false,
            Err(e) => tracing::warn!("a deleted request's secret could not be removed: {e}"),
        }
    }
    true
}

/// Every vault entry the collections in `dir` name: a copy of a request
/// shares its original's.
fn used_in(dir: &Path) -> HashSet<String> {
    Collection::load_all(dir)
        .iter()
        .flat_map(Collection::vault_refs)
        .collect()
}

#[cfg(test)]
mod tests {
    use hs_core::secrets::{KdfParams, VaultStore};
    use secrecy::SecretString;

    use super::*;
    use crate::model::{Auth, Request};

    fn request(id: &str, token: &str) -> Item {
        Item::Request(Request {
            id: id.into(),
            name: id.into(),
            auth: Auth {
                token: token.into(),
                ..Default::default()
            },
            ..Default::default()
        })
    }

    /// BUG-0231: a request deleted and not taken back takes its secret
    /// out of the vault; one a copy still names, or one that may still
    /// be undone, stays. One test: the held list is the process's.
    #[test]
    fn a_request_that_stays_deleted_takes_its_secret_with_it() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("collections");
        let store = VaultStore::new(&tmp.path().join("v.hsv"), KdfParams::FAST);
        store
            .initialize(&SecretString::from("pw".to_string()))
            .unwrap();
        let vault: Arc<dyn SecretStore> = Arc::new(store);
        let home = Home {
            dir: dir.clone(),
            vault: vault.clone(),
        };
        let secret = |v: &str| {
            vault
                .create("API: test", &SecretString::from(v.to_string()))
                .unwrap()
                .to_string_ref()
        };
        let (own, shared, later) = (secret("zq7-own"), secret("zq7-shared"), secret("zq7-later"));
        let has = |r: &str| vault.get(&SecretRef::parse(r).unwrap()).is_ok();

        // The collection as it is after the deletes: only the copy is left.
        let left = Collection {
            name: "Shop".into(),
            items: vec![request("copy", &shared)],
            ..Default::default()
        };
        left.save(&dir).unwrap();

        let held = |id: &str, token: &str| Held::Item {
            collection: left.id.clone(),
            parent: None,
            index: 0,
            item: request(id, token),
        };
        hold(held("gone", &own), home.clone());
        hold(held("original", &shared), home.clone());
        settle();
        assert!(has(&own), "while Undo is offered the secret stays");

        settle_after(Duration::ZERO);
        assert!(!has(&own), "the deleted request's secret is gone");
        assert!(has(&shared), "the copy still names this one");

        // Locked: nothing is lost, and it is done once unlocked.
        hold(held("late", &later), home.clone());
        vault.lock();
        settle_after(Duration::ZERO);
        vault.unlock(&SecretString::from("pw".to_string())).unwrap();
        assert!(has(&later), "a locked vault is left alone");
        settle_after(Duration::ZERO);
        assert!(!has(&later), "and tried again");

        // Nothing in the data folder names a value.
        let files = [tmp.path(), dir.as_path()]
            .into_iter()
            .flat_map(|d| std::fs::read_dir(d).unwrap().flatten())
            .filter(|e| e.path().is_file());
        for entry in files {
            let bytes = std::fs::read(entry.path()).unwrap();
            assert!(!String::from_utf8_lossy(&bytes).contains("zq7-"));
        }
    }
}
