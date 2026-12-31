//! Patterns (docs/tools/logs.md §23): every record of a tab counted by its
//! shape, so an error that came ten thousand times is one row with a count
//! and the times it was first and last seen.
//!
//! Shaping a message runs a dozen regexes, too much for a frame over a
//! whole window, so [`read`] runs off the UI thread, a slice at a time.

use std::collections::HashMap;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering};

use chrono::{DateTime, Utc};
use parking_lot::Mutex;
use regex::Regex;

use crate::engine::Shared;
use crate::filter::Filter;
use crate::parse::{Level, Record};
use crate::redact::{MASK, Redactor};

/// Different patterns kept. A log with more is not one patterns help with.
pub const MOST: usize = 5_000;

/// How much of a message is shaped, and how much of its shape is kept.
const READ: usize = 2_000;
const KEPT: usize = 400;

/// Records taken from the window in one hold of its lock.
const SLICE: usize = 2_000;

/// Ends a pattern that says only how its messages begin.
const CUT: char = '…';

#[derive(Debug, Clone, PartialEq)]
pub struct Pattern {
    pub key: String,
    /// The worst level it was logged at.
    pub level: Option<Level>,
    pub count: usize,
    pub first: Option<DateTime<Utc>>,
    pub last: Option<DateTime<Utc>>,
}

#[derive(Debug, Default)]
pub struct Patterns {
    pub list: Vec<Pattern>,
    at: HashMap<String, usize>,
    /// Records of patterns past [`MOST`], counted in none.
    pub left_out: usize,
    /// The `Shared::read_upto` mark that was read to.
    pub upto: u64,
    /// Bumped on every change.
    pub version: u64,
}

impl Patterns {
    fn add(&mut self, key: String, level: Option<Level>, ts: Option<DateTime<Utc>>) {
        let i = match self.at.get(&key) {
            Some(i) => *i,
            None if self.list.len() >= MOST => {
                self.left_out += 1;
                return;
            }
            None => {
                self.at.insert(key.clone(), self.list.len());
                self.list.push(Pattern {
                    key,
                    level,
                    count: 0,
                    first: ts,
                    last: ts,
                });
                self.list.len() - 1
            }
        };
        let p = &mut self.list[i];
        p.count += 1;
        p.level = p.level.max(level);
        if let Some(ts) = ts {
            p.first = Some(p.first.map_or(ts, |f| f.min(ts)));
            p.last = Some(p.last.map_or(ts, |l| l.max(ts)));
        }
    }
}

/// What a record says, for its pattern.
pub fn body(r: &Record) -> &str {
    if r.message.is_empty() {
        &r.raw
    } else {
        &r.message
    }
}

/// `text` up to `max` bytes, cut between two words where there are any.
fn begin(text: &str, max: usize) -> (&str, bool) {
    if text.len() <= max {
        return (text, false);
    }
    let head = &text[..text.floor_char_boundary(max)];
    let end = head.rfind(char::is_whitespace).unwrap_or(head.len());
    (head[..end].trim_end(), true)
}

/// The pattern of a message. A secret the redaction rules know is masked
/// first: a pattern becomes a filter, and a filter is kept on disk.
pub fn key(message: &str, red: &Redactor) -> String {
    let (head, cut) = begin(message, READ);
    let shape = crate::shape::key(&red.apply(head));
    let (kept, short) = begin(&shape, KEPT);
    let mut key = kept.to_string();
    if cut || short {
        key.push(CUT);
    }
    key
}

/// The regex that finds a pattern's messages. Shaping every record again
/// would find them too, and take a second of a frame to.
pub fn regex(key: &str) -> Option<Regex> {
    static HOLES: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(&format!(
            r"<str>|<uuid>|<id>|<hex>|<ip>|<path>|<ts>|<time>|<n>|{MASK}|\s+"
        ))
        .expect("holes")
    });
    let (body, cut) = match key.strip_suffix(CUT) {
        Some(b) => (b, true),
        None => (key, false),
    };
    let mut re = String::from(r"(?s)^\s*");
    let mut at = 0;
    for m in HOLES.find_iter(body) {
        re.push_str(&regex::escape(&body[at..m.start()]));
        re.push_str(match m.as_str() {
            "<str>" => r#"(?:"[^"]*"|'[^']*'|<str>)"#,
            "<uuid>" => r"(?:[0-9a-fA-F]{8}(?:-[0-9a-fA-F]{4}){3}-[0-9a-fA-F]{12}|<uuid>)",
            "<id>" => r"(?:[0-9A-HJKMNP-TV-Z]{26}|<id>)",
            "<hex>" => r"(?:[0-9a-fA-F]{16,}|<hex>)",
            "<ip>" => r"(?:[0-9]{1,3}(?:\.[0-9]{1,3}){3}|<ip>)",
            "<path>" => r"(?:[A-Za-z]:\\[^\s,;:]+|(?:/[\w.\-]+){2,}|<path>)",
            "<ts>" => {
                r"(?:\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}:\d{2}(?:\.\d+)?Z?|<ts>)"
            }
            "<time>" => r"(?:\d{2}:\d{2}:\d{2}(?:\.\d+)?|<time>)",
            "<n>" => {
                r"(?:0x[0-9a-fA-F]+|\d+(?:\.\d+)?(?i:ns|us|ms|s|m|h|d|kb|mb|gb|tb|kib|mib|gib|b|%)?|<n>)"
            }
            MASK => ".+?",
            _ => r"\s+",
        });
        at = m.end();
    }
    re.push_str(&regex::escape(&body[at..]));
    if !cut {
        re.push_str(r"\s*$");
    }
    Regex::new(&re).ok()
}

/// Count what `shared` holds past `out.upto` and `filter` lets through,
/// until all is read, `stop` is set, or the window became another one
/// (`Shared::epoch`). `moved` is called after each slice.
pub fn read(
    shared: &Mutex<Shared>,
    epoch: u64,
    filter: &Filter,
    red: &Redactor,
    out: &Mutex<Patterns>,
    stop: &AtomicBool,
    moved: impl Fn(),
) {
    let mut upto = out.lock().upto;
    while !stop.load(Ordering::Relaxed) {
        let (slice, all) = {
            let sh = shared.lock();
            if sh.epoch != epoch {
                return;
            }
            let from = sh.unread_from(upto);
            let to = (from + SLICE).min(sh.records.len());
            let slice: Vec<_> = sh.records[from..to]
                .iter()
                .filter(|r| filter.matches(r))
                // The byte past READ says there was more.
                .map(|r| {
                    let text = body(r);
                    let head = &text[..text.ceil_char_boundary(READ + 1)];
                    (head.to_string(), r.level, r.ts)
                })
                .collect();
            upto = sh.dropped + to as u64;
            (slice, to == sh.records.len())
        };
        let keyed: Vec<_> = slice
            .into_iter()
            .map(|(text, level, ts)| (key(&text, red), level, ts))
            .collect();
        {
            let mut out = out.lock();
            for (key, level, ts) in keyed {
                out.add(key, level, ts);
            }
            out.upto = upto;
            out.version += 1;
        }
        moved();
        if all {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::filter::{Chip, ChipKind};
    use crate::parse::Format;
    use crate::redact::RuleSet;

    fn red() -> Redactor {
        Redactor::compile(&RuleSet::default())
    }

    fn rec(minute: u32, level: Level, message: &str) -> Record {
        let ts = format!("2026-12-30T10:{minute:02}:00Z");
        Record {
            ts: crate::parse::parse_timestamp(&ts),
            level: Some(level),
            message: message.into(),
            raw: format!("{ts} {message}"),
            ..Default::default()
        }
    }

    fn scan(shared: &Mutex<Shared>, chips: &[Chip], out: &Mutex<Patterns>) {
        let epoch = shared.lock().epoch;
        let filter = Filter::compile(chips);
        read(
            shared,
            epoch,
            &filter,
            &red(),
            out,
            &AtomicBool::new(false),
            || {},
        );
    }

    #[test]
    fn one_row_for_each_kind_of_message_with_its_count_and_times() {
        let mut sh = Shared::default();
        for r in [
            rec(1, Level::Warn, "timeout after 30s calling 10.0.0.4"),
            rec(2, Level::Info, "user 4 signed in"),
            rec(3, Level::Error, "timeout after 31s calling 10.0.0.9"),
        ] {
            sh.records.push(r);
        }
        let shared = Mutex::new(sh);
        let out = Mutex::new(Patterns::default());
        scan(&shared, &[], &out);
        {
            let p = out.lock();
            assert_eq!(p.list.len(), 2);
            assert_eq!((p.list[0].count, p.list[0].level), (2, Some(Level::Error)));
            assert_eq!(p.list[0].key, "timeout after <n> calling <ip>");
        }
        // More arrives: only it is read, and the first time stays.
        let first = out.lock().list[0].first;
        let late = rec(9, Level::Warn, "timeout after 2s calling 10.0.0.1");
        shared.lock().records.push(late);
        scan(&shared, &[], &out);
        let p = out.lock();
        assert_eq!((p.list[0].count, p.list[0].first), (3, first));
        assert_eq!(
            p.list[0].last,
            crate::parse::parse_timestamp("2026-12-30T10:09:00Z")
        );
        drop(p);
        // Only what the other filters let through is counted.
        let out = Mutex::new(Patterns::default());
        let errors = Chip::new(ChipKind::LevelAtLeast(Level::Error));
        scan(&shared, &[errors], &out);
        assert_eq!(out.lock().list.len(), 1);
        assert_eq!(out.lock().list[0].count, 1);
    }

    #[test]
    fn a_patterns_filter_finds_its_own_messages() {
        let red = red();
        let long = format!("{} end", "word 12 ".repeat(400));
        let messages = [
            "user 4821 not found",
            "user x not found",
            r#"wrote "a b.csv" to 'disk 2'  in 31ms (0x1F, 4.5 GB, 80%)"#,
            "GET /v1/orders/7 from 10.0.0.4 at 2026-12-30T10:00:00.5Z took 3 ms",
            "session 3f2504e0-4f89-11d3-9a0c-0305e82c3301 of 01MARVXP9V9EZGRMTE4ZMGY1A3 ended",
            r"cannot open D:\data\a.db: locked (os error 32) [x+y]*",
            "blob 9f86d081884c7d659a2feaa0c55ad015 at 10:11:12 is gone",
            "Authorization: Bearer abcdefgh12345678 refused",
            "a <n> that was already there",
            &long,
        ];
        for m in messages {
            let k = key(m, &red);
            let re = regex(&k).expect("a regex");
            for other in messages {
                assert_eq!(re.is_match(other), key(other, &red) == k, "{k}\n{other}");
            }
        }
        assert!(key(&long, &red).len() <= KEPT + CUT.len_utf8());
    }

    #[test]
    fn a_pattern_holds_no_secret() {
        let k = key("Authorization: Bearer abcdefgh12345678 refused", &red());
        assert!(!k.contains("abcdefgh"), "{k}");
    }

    #[test]
    fn a_window_put_together_anew_is_not_counted_into_the_old_one() {
        let shared = Mutex::new(Shared::default());
        shared.lock().records.push(rec(5, Level::Error, "late"));
        let out = Mutex::new(Patterns::default());
        scan(&shared, &[], &out);
        let epoch = shared.lock().epoch;
        shared.lock().prepend(vec![rec(1, Level::Error, "early")]);
        let none = Filter::compile(&[]);
        let go = AtomicBool::new(false);
        read(&shared, epoch, &none, &red(), &out, &go, || {});
        assert_eq!(out.lock().list.len(), 1, "read anew, not on");
    }

    #[test]
    fn what_is_past_the_most_patterns_is_said() {
        let mut p = Patterns::default();
        for i in 0..MOST + 3 {
            p.add(format!("p{i}"), None, None);
        }
        assert_eq!((p.list.len(), p.left_out), (MOST, 3));
    }

    /// A full window is seconds of work: it is taken in slices, so the UI
    /// thread, which needs the same lock each frame, never waits for it.
    #[test]
    fn the_window_is_free_between_slices_and_a_stop_is_heeded() {
        let mut sh = Shared::default();
        for i in 0..SLICE * 3 {
            sh.records
                .push(crate::parse::parse(Format::Plain, i as u64, "ERROR no 1"));
        }
        let shared = Mutex::new(sh);
        let out = Mutex::new(Patterns::default());
        let stop = AtomicBool::new(false);
        let none = Filter::compile(&[]);
        read(&shared, 0, &none, &red(), &out, &stop, || {
            assert!(shared.try_lock().is_some() && out.try_lock().is_some());
            stop.store(true, Ordering::Relaxed);
        });
        assert_eq!(out.lock().upto, SLICE as u64);
        stop.store(false, Ordering::Relaxed);
        read(&shared, 0, &none, &red(), &out, &stop, || {});
        assert_eq!(out.lock().list[0].count, SLICE * 3);
    }
}
