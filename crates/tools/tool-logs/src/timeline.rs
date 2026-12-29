//! The errors in the open Logs tabs, for the incident timeline (docs/04,
//! FEAT-0235). A record without a time of its own cannot be placed.

use chrono::{DateTime, Utc};
use hs_core::Services;
use hs_core::loglevel::Level;
use hs_core::problems::Origin;
use hs_core::timeline::{Found, Goto, Mark, PLACE_MAX, Place, Source, Weight, Window};

use crate::engine::Shared;
use crate::redact::{Redactor, RuleSet};

pub struct Errors;

impl Source for Errors {
    fn id(&self) -> &str {
        "logs"
    }

    fn label_key(&self) -> &str {
        "timeline-logs"
    }

    fn places(&self, s: &Services, w: Window) -> Vec<Place> {
        let rules = s.workspace.read().root().join("logs");
        crate::searcher::tabs()
            .into_iter()
            .map(|(uri, label, shared)| {
                let (handle, name) = (s.runtime.handle(), label.clone());
                let rules = rules.clone();
                let read = async move {
                    handle
                        .spawn_blocking(move || {
                            let (hits, whole) = errors(&shared.lock(), w);
                            // Masked as what leaves the tab is, whether or
                            // not the tab itself is showing secrets.
                            let mask = Redactor::compile(&RuleSet::load(&rules));
                            let marks = hits.into_iter().map(|(at, line, text)| Mark {
                                at,
                                weight: Weight::Error,
                                title: mask.apply(&text),
                                detail: label.clone(),
                                goto: Goto::Tab(Origin {
                                    tool: "logs".into(),
                                    uri: uri.clone(),
                                    label: label.clone(),
                                    line: Some(line),
                                }),
                            });
                            Found {
                                marks: marks.collect(),
                                whole,
                            }
                        })
                        .await
                        .map_err(|e| e.to_string())
                };
                Place {
                    name,
                    signs_in: false,
                    read: Ok(Box::pin(read)),
                }
            })
            .collect()
    }
}

/// The newest errors in the window, and whether they are all of them. The
/// tab waits for its lock meanwhile, so this only looks and copies.
fn errors(sh: &Shared, w: Window) -> (Vec<(DateTime<Utc>, u64, String)>, bool) {
    let mut hits =
        sh.records.iter().rev().filter(|r| {
            r.level.is_some_and(|l| l >= Level::Error) && r.ts.is_some_and(|t| w.holds(t))
        });
    let some = hits
        .by_ref()
        .take(PLACE_MAX)
        .filter_map(|r| Some((r.ts?, r.line, first_line(&r.message))))
        .collect();
    (some, hits.next().is_none())
}

/// A stack trace is one record; its first line says what it is. Cut well
/// past what is shown, so a secret in it is still whole when it is hidden.
fn first_line(text: &str) -> String {
    let line = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    line.chars().take(4_000).collect()
}
