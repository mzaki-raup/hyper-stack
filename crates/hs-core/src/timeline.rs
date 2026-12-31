//! What happened in a window of time, wherever it was seen (docs/04,
//! FEAT-0235): errors in open logs, builds, commits, container events and
//! the audit log, on one line of time.
//!
//! Only a tool can read its own places, and **a tool may never depend on
//! another** (ADR-004), so each registers a [`Source`] here and the shell
//! asks them all. Nothing is written, and nothing found is kept.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use parking_lot::RwLock;

use crate::Services;
use crate::audit::Outcome;
use crate::connections::ConnectionProfile;
use crate::logging::Redactor;
use crate::problems::Origin;
use crate::search::Jump;

/// The most kept of what one place answered.
pub const PLACE_MAX: usize = 2_000;
/// The longest title or detail kept, in characters.
const TEXT_MAX: usize = 300;

/// From and to, both included.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window {
    pub from: DateTime<Utc>,
    pub to: DateTime<Utc>,
}

impl Window {
    pub fn holds(&self, at: DateTime<Utc>) -> bool {
        self.from <= at && at <= self.to
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Weight {
    #[default]
    Info,
    Warning,
    Error,
}

/// Where an event is shown.
#[derive(Debug, Clone, PartialEq)]
pub enum Goto {
    /// A line of a tab that is open.
    Tab(Origin),
    Tool(Jump),
    AuditLog,
}

/// One thing that happened.
#[derive(Debug, Clone, PartialEq)]
pub struct Mark {
    pub at: DateTime<Utc>,
    pub weight: Weight,
    pub title: String,
    pub detail: String,
    pub goto: Goto,
}

/// What a place answered.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Found {
    pub marks: Vec<Mark>,
    /// Whether this is all there was.
    pub whole: bool,
}

pub type Read = Pin<Box<dyn Future<Output = Result<Found, String>> + Send>>;

/// One log, repository or server to ask.
pub struct Place {
    pub name: String,
    /// Asking it signs in to a server, so it waits for the user to say so.
    pub signs_in: bool,
    pub read: Result<Read, String>,
}

pub trait Source: Send + Sync {
    /// Stable id, used to dedupe registrations.
    fn id(&self) -> &str;
    /// `en.ftl` key of its name.
    fn label_key(&self) -> &str;
    /// Get ready to ask every place of this source. Called on the UI
    /// thread: it only takes what it needs from `s`, and the futures do the
    /// rest elsewhere, read-only.
    fn places(&self, s: &Services, w: Window) -> Vec<Place>;
}

/// The sources this app has, in the order they are drawn. Cheap to clone;
/// every clone is the same registry.
#[derive(Clone, Default)]
pub struct Registry {
    inner: Arc<RwLock<Vec<Arc<dyn Source>>>>,
}

impl Registry {
    /// Add a source, in place of one registered under the same id.
    pub fn register(&self, source: Arc<dyn Source>) {
        let mut all = self.inner.write();
        all.retain(|x| x.id() != source.id());
        all.push(source);
    }

    pub fn all(&self) -> Vec<Arc<dyn Source>> {
        self.inner.read().clone()
    }
}

pub fn now() -> DateTime<Utc> {
    Utc::now()
}

/// A time a server gave in milliseconds since 1970.
pub fn at_ms(ms: i64) -> Option<DateTime<Utc>> {
    DateTime::from_timestamp_millis(ms)
}

/// The servers of the active environment and those of none, which every
/// environment shares: a production server is not signed in to because
/// something happened in development.
pub fn connections(s: &Services, handles: impl Fn(&str) -> bool) -> Vec<ConnectionProfile> {
    let active = s.environments.read().active.clone();
    let mut list: Vec<_> = s
        .connections
        .read()
        .all()
        .iter()
        .filter(|c| handles(&c.kind))
        .filter(|c| c.environment.is_none() || c.environment == active)
        .cloned()
        .collect();
    list.sort_by_cached_key(|c| c.name.to_lowercase());
    list
}

/// Make an answer fit to show: inside the window, in order, the newest
/// [`PLACE_MAX`], each text one line without the vault's secrets.
pub fn fit(mut found: Found, w: Window, redactor: &Redactor) -> Found {
    found.marks.retain(|m| w.holds(m.at));
    found.marks.sort_by_key(|m| m.at);
    let over = found.marks.len().saturating_sub(PLACE_MAX);
    if over > 0 {
        found.marks.drain(..over);
        found.whole = false;
    }
    for m in &mut found.marks {
        for text in [&mut m.title, &mut m.detail] {
            // Hidden before it is cut, or half a secret is left at the end.
            let clean = redactor.apply(text);
            let line = clean.split_whitespace().collect::<Vec<_>>().join(" ");
            *text = match line.char_indices().nth(TEXT_MAX) {
                Some((at, _)) => format!("{}…", &line[..at]),
                None => line,
            };
        }
    }
    found
}

/// The writes this app sent, or refused to send, in this workspace.
pub struct AuditLog;

impl Source for AuditLog {
    fn id(&self) -> &str {
        "audit"
    }

    fn label_key(&self) -> &str {
        "timeline-audit"
    }

    fn places(&self, s: &Services, w: Window) -> Vec<Place> {
        let (audit, handle) = (s.audit.clone(), s.runtime.handle());
        let workspace = s.workspace.read().meta.name.clone();
        let read = async move {
            let (records, bad) = handle
                .spawn_blocking(move || audit.read())
                .await
                .map_err(|e| e.to_string())?
                .map_err(|e| e.to_string())?;
            let marks = records
                .into_iter()
                .filter(|r| r.workspace == workspace)
                .filter_map(|r| {
                    let at = DateTime::parse_from_rfc3339(&r.at).ok()?.to_utc();
                    w.holds(at).then(|| {
                        let who = if r.connection.is_empty() {
                            &r.tool
                        } else {
                            &r.connection
                        };
                        Mark {
                            at,
                            weight: match r.outcome {
                                Outcome::Ok => Weight::Info,
                                Outcome::Failed => Weight::Error,
                                Outcome::Refused => Weight::Warning,
                            },
                            title: format!("{} {}", r.verb, r.target),
                            detail: [who, &r.detail, &r.error]
                                .into_iter()
                                .filter(|t| !t.is_empty())
                                .cloned()
                                .collect::<Vec<_>>()
                                .join(" · "),
                            goto: Goto::AuditLog,
                        }
                    })
                })
                .collect();
            Ok(Found {
                marks,
                whole: bad == 0,
            })
        };
        vec![Place {
            name: String::new(),
            signs_in: false,
            read: Ok(Box::pin(read)),
        }]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(text).unwrap().to_utc()
    }

    fn mark(when: &str, title: &str) -> Mark {
        Mark {
            at: at(when),
            weight: Weight::Info,
            title: title.into(),
            detail: String::new(),
            goto: Goto::AuditLog,
        }
    }

    #[test]
    fn events_are_in_order_across_time_zones_and_inside_the_window() {
        let w = Window {
            from: at("2026-12-29T10:00:00Z"),
            to: at("2026-12-29T11:00:00Z"),
        };
        let found = Found {
            marks: vec![
                mark("2026-12-29T18:30:00+08:00", "third"),
                mark("2026-12-29T05:10:00-05:00", "second"),
                mark("2026-12-29T10:00:00Z", "first"),
                mark("2026-12-29T10:30:00+08:00", "hours before"),
                mark("2026-12-29T11:00:01Z", "after"),
            ],
            whole: true,
        };
        let got = fit(found, w, &Redactor::default());
        let titles: Vec<_> = got.marks.iter().map(|m| m.title.as_str()).collect();
        assert_eq!(titles, ["first", "second", "third"]);
        assert!(got.whole);
    }

    #[test]
    fn too_many_are_cut_to_the_newest_and_say_so() {
        let w = Window {
            from: at("2026-12-29T00:00:00Z"),
            to: at("2026-12-30T00:00:00Z"),
        };
        let marks = (0..PLACE_MAX as i64 + 5)
            .map(|i| Mark {
                at: w.from + chrono::Duration::seconds(i),
                ..mark("2026-12-29T00:00:00Z", &format!("a\n{i}  b"))
            })
            .collect();
        let got = fit(Found { marks, whole: true }, w, &Redactor::default());
        assert_eq!(got.marks.len(), PLACE_MAX);
        assert_eq!(got.marks[0].title, "a 5 b");
        assert!(!got.whole);
    }
}
