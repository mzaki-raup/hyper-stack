//! The cluster health the NoSQL dashboard shows on an Elasticsearch
//! profile's card (docs/tools/elk.md §8): asked once per showing of the
//! dashboard and again on Refresh - never on a timer, never in the frame -
//! and turned into the card's dot and line.
//!
//! Nothing here draws or reads the network: the dashboard resolves each
//! profile and spawns its read on the runtime, and the answers land in
//! [`Board`]'s slots.

use std::collections::HashMap;
use std::sync::Arc;

use hs_core::elastic::Health;
use parking_lot::Mutex;

/// One cluster's health as its card knows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Read {
    /// Asked, not answered yet.
    Asking,
    Health(Health),
    /// The profile's secret is in the vault, and the vault is locked: the
    /// dashboard never asks for the master password.
    VaultLocked,
    /// The cluster did not answer, or refused; the sentence.
    Failed(String),
}

/// Which of the theme's colours a card's dot wears.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Success,
    Warning,
    Error,
    Muted,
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
            let (tone, key) = match h.status.to_ascii_lowercase().as_str() {
                "green" => (Tone::Success, "nosql-health-green"),
                "yellow" => (Tone::Warning, "nosql-health-yellow"),
                "red" => (Tone::Error, "nosql-health-red"),
                _ => (Tone::Muted, "nosql-health-unknown"),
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

/// When the dashboard asks: once per showing, and again on Refresh.
#[derive(Default)]
pub struct Board {
    /// The last frame the dashboard was drawn in. A frame that is not the
    /// next one after it starts a new showing.
    seen: Option<u64>,
    asked: bool,
    /// Bumped by every ask, so an answer to an earlier one is dropped.
    generation: u64,
    reads: Arc<Mutex<HashMap<String, (u64, Read)>>>,
}

impl Board {
    /// The dashboard is drawn in `frame`: whether it is to ask now - the
    /// first frame of a showing, or the first after Refresh. A `true`
    /// answer marks the reads asked, under a new generation.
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
        self.generation += 1;
        self.reads.lock().clear();
        true
    }

    /// Ask again on the next frame the dashboard is drawn.
    pub fn refresh(&mut self) {
        self.asked = false;
    }

    /// This generation's slot for one profile, set to `read`; the
    /// returned writer puts a later answer there unless a newer ask has
    /// replaced it.
    pub fn start(&self, id: &str, read: Read) -> Writer {
        self.reads
            .lock()
            .insert(id.to_string(), (self.generation, read));
        Writer {
            id: id.to_string(),
            generation: self.generation,
            reads: self.reads.clone(),
        }
    }

    /// What each profile's card says now, by id.
    pub fn reads(&self) -> HashMap<String, Read> {
        self.reads
            .lock()
            .iter()
            .map(|(id, (_, read))| (id.clone(), read.clone()))
            .collect()
    }
}

/// Where one read's answer goes.
pub struct Writer {
    id: String,
    generation: u64,
    reads: Arc<Mutex<HashMap<String, (u64, Read)>>>,
}

impl Writer {
    /// Put the answer in, unless the dashboard asked again meanwhile.
    pub fn put(self, read: Read) {
        let mut reads = self.reads.lock();
        if let Some(slot) = reads.get_mut(&self.id)
            && slot.0 == self.generation
        {
            slot.1 = read;
        }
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

    /// An answer lands in its own generation's slot; one that comes back
    /// after the dashboard asked again is dropped.
    #[test]
    fn an_answer_to_an_earlier_ask_is_dropped() {
        let mut board = Board::default();
        assert!(board.showing(1));
        let late = board.start("es", Read::Asking);
        let other = board.start("os", Read::Asking);
        other.put(health("green", 1, 0));
        assert_eq!(board.reads().get("os"), Some(&health("green", 1, 0)));
        board.refresh();
        assert!(board.showing(2));
        assert!(board.reads().is_empty(), "a new ask starts empty");
        let now = board.start("es", Read::Asking);
        late.put(health("red", 1, 9));
        assert_eq!(board.reads().get("es"), Some(&Read::Asking));
        now.put(health("yellow", 1, 3));
        assert_eq!(board.reads().get("es"), Some(&health("yellow", 1, 3)));
    }
}
