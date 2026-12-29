//! Watching the open key (docs/tools/redis.md, FEAT-0237): its first page
//! and TTL read again on a set beat, and what changed since the read
//! before.
//!
//! The reads are asked for while the Keys tab is drawn, so a tab that is
//! not in front reads nothing.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use hs_core::Services;
use hs_core::fielddiff::{Kind, Side};
use hs_ui::diffview::DiffView;

use crate::client::ValuePage;
use crate::value;

/// The beats offered, in seconds.
pub const BEATS: [u64; 5] = [1, 2, 5, 10, 30];

pub struct Watch {
    pub on: bool,
    pub every: u64,
    /// When the last read was asked for, and whether its answer is out.
    asked: Option<Instant>,
    pub waiting: bool,
    /// The page as the last read found it. What is on screen can hold more
    /// pages than the one that is watched.
    base: Option<ValuePage>,
    /// What the last change was, until the next.
    pub found: Option<Found>,
    /// A changed string beside what it was.
    pub text: DiffView,
}

impl Default for Watch {
    fn default() -> Self {
        Self {
            on: false,
            every: 2,
            asked: None,
            waiting: false,
            base: None,
            found: None,
            text: DiffView::default(),
        }
    }
}

/// What one read found different from the read before.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Found {
    /// The time of day it was seen.
    pub at: String,
    pub changed: usize,
    pub added: usize,
    /// Not known of a page that is not the whole key.
    pub removed: usize,
    /// Rows of the page now, and how each differs.
    pub rows: HashMap<usize, Kind>,
    /// The key itself came, went or took another type.
    pub whole: bool,
}

impl Watch {
    /// Another key, or none: what was found belongs to the last one.
    pub fn restart(&mut self) {
        *self = Watch {
            on: self.on,
            every: self.every,
            ..Default::default()
        };
        self.asked = Some(Instant::now());
    }

    /// Whether a read is due now, and when to look again.
    pub fn due(&mut self) -> (bool, Duration) {
        let every = Duration::from_secs(self.every);
        let since = self.asked.map_or(every, |at| at.elapsed());
        if self.waiting || since < every {
            return (
                false,
                every.saturating_sub(since).max(Duration::from_millis(50)),
            );
        }
        self.asked = Some(Instant::now());
        self.waiting = true;
        (true, every)
    }

    /// Note what a read found different from the one before it. Whether
    /// there was anything: the page on screen is then the old one.
    pub fn read(&mut self, s: &Services, now: &ValuePage) -> bool {
        let was = self.base.replace(now.clone());
        let was = was.as_ref();
        let Some(mut found) = differs(was, now) else {
            return false;
        };
        found.at = chrono::Local::now().format("%H:%M:%S").to_string();
        self.text.clear();
        if let (Some(ValuePage::Text { bytes: a, .. }), ValuePage::Text { bytes: b, .. }) =
            (was, now)
        {
            let side = |b: &[u8]| {
                Arc::new(Side {
                    facts: Vec::new(),
                    text: Some(value::decode(b).text),
                })
            };
            let names = (s.t("redis-watch-was"), s.t("redis-watch-now"));
            self.text.start(s, names, side(a), side(b));
        }
        self.found = Some(found);
        true
    }
}

/// A row's name - a field, a member, an entry's id - and its value.
type Named = (Vec<u8>, Vec<u8>);

/// The page's rows by name, and whether they are the whole key. A list has
/// no names, so its rows go by their place.
fn named(p: &ValuePage) -> Option<(Vec<Named>, bool)> {
    Some(match p {
        ValuePage::Pairs { items, cursor } => (
            items
                .iter()
                .map(|(f, v)| (f.clone().into_bytes(), v.clone()))
                .collect(),
            *cursor == 0,
        ),
        ValuePage::Scored { items, cursor } => (
            items
                .iter()
                .map(|(m, sc)| (m.clone(), sc.to_be_bytes().to_vec()))
                .collect(),
            *cursor == 0,
        ),
        ValuePage::Entries { items } => (
            items
                .iter()
                .map(|e| (e.0.clone().into_bytes(), Vec::new()))
                .collect(),
            false,
        ),
        _ => return None,
    })
}

fn differs(was: Option<&ValuePage>, now: &ValuePage) -> Option<Found> {
    let was = was?;
    if was == now {
        return None;
    }
    let whole = Some(Found {
        whole: true,
        ..Default::default()
    });
    let (old, new, all) = match (was, now) {
        (ValuePage::Text { .. }, ValuePage::Text { .. }) => {
            return Some(Found {
                changed: 1,
                ..Default::default()
            });
        }
        (
            ValuePage::Items {
                items: a,
                cursor: ca,
                ..
            },
            ValuePage::Items {
                items: b,
                cursor: cb,
                ..
            },
        ) => return items(a, b, *ca == 0 && *cb == 0),
        _ if std::mem::discriminant(was) != std::mem::discriminant(now) => return whole,
        _ => match (named(was), named(now)) {
            (Some((a, wa)), Some((b, wb))) => (a, b, wa && wb),
            _ => return whole,
        },
    };
    let before: HashMap<&[u8], &[u8]> = old.iter().map(|(k, v)| (&k[..], &v[..])).collect();
    let mut found = Found::default();
    let mut kept = 0;
    for (i, (k, v)) in new.iter().enumerate() {
        match before.get(&k[..]) {
            None => {
                found.added += 1;
                found.rows.insert(i, Kind::Added);
            }
            Some(b) => {
                kept += 1;
                if *b != &v[..] {
                    found.changed += 1;
                    found.rows.insert(i, Kind::Changed);
                }
            }
        }
    }
    if all {
        found.removed = before.len().saturating_sub(kept);
    }
    // Only the order the server gave them in, or where its page ends.
    (found.changed + found.added + found.removed > 0).then_some(found)
}

/// A list or a set: what was put in and what was taken out. A member that
/// is there twice counts twice.
fn items(a: &[Vec<u8>], b: &[Vec<u8>], all: bool) -> Option<Found> {
    let mut left: HashMap<&[u8], usize> = HashMap::new();
    for v in a {
        *left.entry(v).or_default() += 1;
    }
    let mut found = Found::default();
    for (i, v) in b.iter().enumerate() {
        match left.get_mut(&v[..]).filter(|n| **n > 0) {
            Some(n) => *n -= 1,
            None => {
                found.added += 1;
                found.rows.insert(i, Kind::Added);
            }
        }
    }
    if all {
        found.removed = left.values().sum();
    }
    (found.added + found.removed > 0).then_some(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hash(of: &[(&str, &str)], cursor: u64) -> ValuePage {
        ValuePage::Pairs {
            items: of
                .iter()
                .map(|(k, v)| (k.to_string(), v.as_bytes().to_vec()))
                .collect(),
            cursor,
        }
    }

    fn list(of: &[&str]) -> ValuePage {
        ValuePage::Items {
            items: of.iter().map(|v| v.as_bytes().to_vec()).collect(),
            cursor: 0,
            start: 0,
        }
    }

    #[test]
    fn a_hash_says_which_fields_changed() {
        let was = hash(&[("a", "1"), ("b", "2"), ("c", "3")], 0);
        // The server's own order is no change.
        assert!(differs(Some(&was), &hash(&[("c", "3"), ("a", "1"), ("b", "2")], 0)).is_none());
        let f = differs(Some(&was), &hash(&[("d", "4"), ("b", "5"), ("a", "1")], 0)).unwrap();
        assert_eq!((f.changed, f.added, f.removed), (1, 1, 1));
        assert_eq!(f.rows.get(&0), Some(&Kind::Added));
        assert_eq!(f.rows.get(&1), Some(&Kind::Changed));
        assert_eq!(f.rows.get(&2), None);
        // A page that is not all of it never says a field is gone.
        assert!(
            differs(
                Some(&hash(&[("a", "1"), ("b", "2")], 9)),
                &hash(&[("a", "1")], 9)
            )
            .is_none()
        );
    }

    #[test]
    fn a_list_a_sorted_set_and_a_stream_too() {
        let f = differs(Some(&list(&["a", "a", "b"])), &list(&["c", "a", "b"])).unwrap();
        assert_eq!((f.added, f.removed), (1, 1));
        assert_eq!(f.rows.len(), 1);
        let scored = |s: f64| ValuePage::Scored {
            items: vec![(b"m".to_vec(), s)],
            cursor: 0,
        };
        assert_eq!(
            differs(Some(&scored(1.0)), &scored(2.0)).unwrap().changed,
            1
        );
        let text = |t: &str| ValuePage::Text {
            bytes: t.into(),
            total: t.len() as u64,
        };
        assert_eq!(differs(Some(&text("a")), &text("b")).unwrap().changed, 1);
        assert!(differs(Some(&text("a")), &list(&["a"])).unwrap().whole);
        assert!(differs(None, &text("a")).is_none());
    }

    /// One read at a time, each on its beat.
    #[test]
    fn a_read_waits_for_its_beat_and_for_the_last_answer() {
        let mut w = Watch {
            on: true,
            ..Default::default()
        };
        assert!(w.due().0);
        assert!(!w.due().0, "the answer is still out");
        w.waiting = false;
        let (due, again) = w.due();
        assert!(!due && again > Duration::from_secs(1), "{again:?}");
        w.asked = Instant::now().checked_sub(Duration::from_secs(3));
        assert!(w.due().0);
        w.restart();
        assert!(w.on && !w.waiting && !w.due().0);
    }
}
