//! A deleted request, folder or collection, kept while its toast offers
//! Undo (FEAT-0262). Kept for the process, not by a tab: the tab that
//! deleted a request may have been showing it, and closed with it.
//!
//! What is held is what the collection file held: a secret in it is a
//! `secret:<id>` reference, never its value, and deleting the item
//! never took its secrets out of the vault, so there is nothing to put
//! back there.

use std::sync::Mutex;
use std::time::{Duration, Instant};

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
}

static HELD: Mutex<Vec<(Instant, Held)>> = Mutex::new(Vec::new());

/// The toast's time and a little more, for an Undo clicked as it goes.
const HELD_FOR: Duration = Duration::from_secs(15);

pub(crate) fn hold(held: Held) {
    let mut all = HELD.lock().unwrap_or_else(|e| e.into_inner());
    all.retain(|(at, _)| at.elapsed() < HELD_FOR);
    all.push((Instant::now(), held));
}

pub(crate) fn take(token: &str) -> Option<Held> {
    let mut all = HELD.lock().unwrap_or_else(|e| e.into_inner());
    all.retain(|(at, _)| at.elapsed() < HELD_FOR);
    let at = all.iter().position(|(_, h)| h.token() == token)?;
    Some(all.remove(at).1)
}
