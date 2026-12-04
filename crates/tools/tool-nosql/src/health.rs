//! The cluster health the NoSQL dashboard shows on an Elasticsearch
//! profile's card (docs/tools/elk.md §8): asked once per showing of the
//! dashboard, again on Refresh and - for the cards that said so - when
//! the vault is unlocked; never on a timer, never in the frame. Turned
//! into the card's dot and line.
//!
//! Nothing here draws or reads the network: the dashboard resolves each
//! profile and spawns its read on the runtime, and the answers land in
//! [`Board`]'s slots. A profile whose read is still on its way is not
//! asked again, and its card keeps its last answer until the new one
//! lands.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use hs_core::elastic::Health;
use hs_ui::theme::Theme;
use parking_lot::Mutex;

/// How long one health read is waited for: the shortest any dashboard
/// read waits (Kibana's), not the cluster client's 60 s for a search.
pub const HEALTH_TIMEOUT: Duration = Duration::from_secs(15);

/// One cluster's health as its card knows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Read {
    /// Asked, not answered yet, and nothing known before.
    Asking,
    Health(Health),
    /// The profile's secret is in the vault, and the vault is locked: the
    /// dashboard never asks for the master password.
    VaultLocked,
    /// The cluster did not answer, or refused; the sentence.
    Failed(String),
}

/// Which of the theme's colours a health wears.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Success,
    Warning,
    Error,
    Muted,
}

/// The tone of a health word - `green`, `yellow`, `red`, whatever its
/// case - and muted for anything else: a closed index, a read on its way.
/// The one mapping of a health to a colour, for the dashboard's cards and
/// the Search tab's dots alike.
pub fn tone_of(status: &str) -> Tone {
    match status.to_ascii_lowercase().as_str() {
        "green" => Tone::Success,
        "yellow" => Tone::Warning,
        "red" => Tone::Error,
        _ => Tone::Muted,
    }
}

/// The theme's colour for a tone.
pub fn tone_colour(theme: &Theme, tone: Tone) -> egui::Color32 {
    match tone {
        Tone::Success => theme.success,
        Tone::Warning => theme.warning,
        Tone::Error => theme.error,
        Tone::Muted => theme.text_muted,
    }
}

/// A card's dot, and its line as a Fluent key with that key's arguments.
pub fn card_status(read: &Read) -> (Tone, &'static str, Vec<(&'static str, String)>) {
    match read {
        Read::Asking => (Tone::Muted, "nosql-health-asking", Vec::new()),
        Read::VaultLocked => (Tone::Muted, "nosql-health-locked", Vec::new()),
        Read::Failed(why) => (
            Tone::Muted,
            "nosql-health-failed",
            vec![("error", why.clone())],
        ),
        Read::Health(h) => {
            let tone = tone_of(&h.status);
            let key = match tone {
                Tone::Success => "nosql-health-green",
                Tone::Warning => "nosql-health-yellow",
                Tone::Error => "nosql-health-red",
                Tone::Muted => "nosql-health-unknown",
            };
            (
                tone,
                key,
                vec![
                    ("nodes", h.nodes.to_string()),
                    ("unassigned", h.unassigned_shards.to_string()),
                ],
            )
        }
    }
}

/// One profile's card: what it last knew, and whether a read is on its
/// way.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Slot {
    read: Read,
    in_flight: bool,
}

/// When the dashboard asks, and what it was told.
#[derive(Default)]
pub struct Board {
    /// The last frame the dashboard was drawn in. A frame that is not the
    /// next one after it starts a new showing.
    seen: Option<u64>,
    asked: bool,
    /// Ask only these on the next ask: the cards the vault kept locked,
    /// once it is unlocked. `None` asks every card.
    only: Option<HashSet<String>>,
    reads: Arc<Mutex<HashMap<String, Slot>>>,
    /// Bumped by every change of what a card says, so the dashboard words
    /// its lines again only then.
    version: Arc<AtomicU64>,
}

impl Board {
    /// The dashboard is drawn in `frame`: whether it is to ask now - the
    /// first frame of a showing, or the first after Refresh or an unlock.
    pub fn showing(&mut self, frame: u64) -> bool {
        let new_showing = self.seen.is_none_or(|seen| frame > seen + 1);
        self.seen = Some(frame);
        if new_showing {
            self.asked = false;
        }
        if self.asked {
            return false;
        }
        self.asked = true;
        true
    }

    /// Ask every card again on the next frame the dashboard is drawn.
    pub fn refresh(&mut self) {
        self.asked = false;
        self.only = None;
    }

    /// The vault was unlocked: the cards that said it was locked are
    /// asked again on the next frame the dashboard is drawn.
    pub fn unlocked(&mut self) {
        let locked: HashSet<String> = self
            .reads
            .lock()
            .iter()
            .filter(|(_, slot)| slot.read == Read::VaultLocked)
            .map(|(id, _)| id.clone())
            .collect();
        if !locked.is_empty() {
            self.only = Some(locked);
            self.asked = false;
        }
    }

    /// Whether this ask is for `id`: every card, or only those an unlock
    /// is for; never one whose read is still on its way - its answer is
    /// waited for rather than asked a second time.
    pub fn wants(&self, id: &str) -> bool {
        self.only.as_ref().is_none_or(|only| only.contains(id))
            && !self.reads.lock().get(id).is_some_and(|slot| slot.in_flight)
    }

    /// The ask is over: the next one is for every card again.
    pub fn asked_all(&mut self) {
        self.only = None;
    }

    /// What a card is told at once, with no read: a locked vault, a
    /// profile that cannot be resolved.
    pub fn set(&self, id: &str, read: Read) {
        self.reads.lock().insert(
            id.to_string(),
            Slot {
                read,
                in_flight: false,
            },
        );
        self.version.fetch_add(1, Ordering::Relaxed);
    }

    /// A read of `id` is on its way: its card keeps what it knew, marked
    /// as being refreshed, or says it is asking when it knew nothing.
    /// The writer puts the answer there.
    pub fn start(&self, id: &str) -> Writer {
        let mut reads = self.reads.lock();
        let slot = reads.entry(id.to_string()).or_insert(Slot {
            read: Read::Asking,
            in_flight: false,
        });
        slot.in_flight = true;
        if slot.read == Read::VaultLocked {
            slot.read = Read::Asking;
        }
        self.version.fetch_add(1, Ordering::Relaxed);
        Writer {
            id: id.to_string(),
            reads: self.reads.clone(),
            version: self.version.clone(),
        }
    }

    /// What each card says now, by id, and whether a read of it is on
    /// its way.
    pub fn reads(&self) -> HashMap<String, (Read, bool)> {
        self.reads
            .lock()
            .iter()
            .map(|(id, slot)| {
                let refreshing = slot.in_flight && slot.read != Read::Asking;
                (id.clone(), (slot.read.clone(), refreshing))
            })
            .collect()
    }

    /// Bumped by every change of what a card says.
    pub fn version(&self) -> u64 {
        self.version.load(Ordering::Relaxed)
    }
}

/// Where one read's answer goes.
pub struct Writer {
    id: String,
    reads: Arc<Mutex<HashMap<String, Slot>>>,
    version: Arc<AtomicU64>,
}

impl Writer {
    /// Put the answer in: the card says it, and may be asked again.
    pub fn put(self, read: Read) {
        self.reads.lock().insert(
            self.id,
            Slot {
                read,
                in_flight: false,
            },
        );
        self.version.fetch_add(1, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn health(status: &str, nodes: u64, unassigned: u64) -> Read {
        Read::Health(Health {
            status: status.into(),
            nodes,
            unassigned_shards: unassigned,
            ..Default::default()
        })
    }

    /// Green, yellow and red in the theme's colours with the nodes and
    /// the unassigned shards; still asking, a refusal and a locked vault
    /// muted, each saying which.
    #[test]
    fn a_health_answer_is_a_dot_and_a_line() {
        let args = |r: &Read| {
            let (tone, key, args) = card_status(r);
            (
                tone,
                key,
                args.into_iter().map(|(_, v)| v).collect::<Vec<_>>(),
            )
        };
        assert_eq!(
            args(&health("green", 3, 0)),
            (
                Tone::Success,
                "nosql-health-green",
                vec!["3".into(), "0".into()]
            )
        );
        assert_eq!(
            args(&health("yellow", 1, 3)),
            (
                Tone::Warning,
                "nosql-health-yellow",
                vec!["1".into(), "3".into()]
            )
        );
        assert_eq!(
            args(&health("RED", 2, 7)),
            (
                Tone::Error,
                "nosql-health-red",
                vec!["2".into(), "7".into()]
            )
        );
        assert_eq!(args(&health("", 1, 0)).0, Tone::Muted);
        assert_eq!(
            args(&Read::Asking),
            (Tone::Muted, "nosql-health-asking", vec![])
        );
        assert_eq!(
            args(&Read::VaultLocked),
            (Tone::Muted, "nosql-health-locked", vec![])
        );
        let refused = "unable to authenticate user [elastic] for REST request [/_cluster/health] (security_exception)";
        assert_eq!(
            args(&Read::Failed(refused.into())),
            (Tone::Muted, "nosql-health-failed", vec![refused.into()])
        );
        // The one mapping, for the cards and the Search tab's dots.
        let theme = Theme::dark();
        assert_eq!(tone_colour(&theme, tone_of("Yellow")), theme.warning);
        assert_eq!(tone_colour(&theme, tone_of("closed")), theme.text_muted);
    }

    /// Asked on the first frame of each showing and on the frame after a
    /// Refresh, and not on the frames between.
    #[test]
    fn the_dashboard_asks_once_per_showing() {
        let mut board = Board::default();
        assert!(board.showing(10), "the first frame it is drawn");
        assert!(!board.showing(11));
        assert!(!board.showing(12));
        // Another tab was in front for a while: a new showing.
        assert!(board.showing(40));
        assert!(!board.showing(41));
        board.refresh();
        assert!(board.showing(42));
        assert!(!board.showing(43));
    }

    /// A profile whose read is still on its way is not asked again - its
    /// answer is waited for - and its card keeps its last answer, marked as
    /// being refreshed, until the new one lands (review of 2026-12-04:
    /// each showing opened another request and cleared every card).
    #[test]
    fn a_read_on_its_way_is_waited_for_and_the_last_answer_kept() {
        let mut board = Board::default();
        assert!(board.showing(1));
        let first = board.start("es");
        assert_eq!(board.reads()["es"], (Read::Asking, false));
        first.put(health("green", 1, 0));
        // A new showing asks again: the green answer stays, refreshing.
        assert!(board.showing(5));
        assert!(board.wants("es"));
        let second = board.start("es");
        assert_eq!(board.reads()["es"], (health("green", 1, 0), true));
        // A third showing while it is on its way does not ask it.
        assert!(board.showing(9));
        assert!(!board.wants("es"));
        let before = board.version();
        second.put(health("yellow", 1, 3));
        assert!(board.version() > before);
        assert_eq!(board.reads()["es"], (health("yellow", 1, 3), false));
        assert!(board.wants("es"));
    }

    /// An unlock asks again the cards that said the vault was locked, and
    /// only those (review of 2026-12-04: "Vault locked" stayed until the
    /// next showing).
    #[test]
    fn an_unlock_asks_the_locked_cards_again() {
        let mut board = Board::default();
        assert!(board.showing(1));
        board.set("locked", Read::VaultLocked);
        board.start("open").put(health("green", 1, 0));
        board.asked_all();
        assert!(!board.showing(2), "nothing to ask in the same showing");
        board.unlocked();
        assert!(board.showing(3), "the unlock asks on the next frame");
        assert!(board.wants("locked"));
        assert!(!board.wants("open"));
        board.asked_all();
        assert!(board.wants("open"));
        // Nothing locked: an unlock asks nothing.
        board.start("locked").put(health("green", 1, 0));
        board.unlocked();
        assert!(!board.showing(4));
    }
}
