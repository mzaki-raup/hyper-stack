//! A failed run beside the last good one (docs/tools/automation.md,
//! FEAT-0252): what differs in what they were made from, and the first line
//! of the log that departs. Reading goes through [`Driver`]; the comparing
//! is pure, and all of it runs on the session's task, never on the UI
//! thread.

use std::collections::HashSet;

use hs_core::logging::Redactor;

use crate::driver::{Commit, Driver, Job, Made, Result, Run, RunState};
use crate::logfmt::{self, Kind, Line};

/// Lines shown before the one that departs, and from it on.
const BEFORE: usize = 3;
const AFTER: usize = 40;
/// The most requests made for one log: a finished run answers with one.
const ROUNDS: usize = 64;

/// A parameter whose value is not the same in both runs. `None` is a
/// parameter that run did not have.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Param {
    pub name: String,
    pub good: Option<String>,
    pub bad: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Params {
    pub differ: Vec<Param>,
    /// How many have the same value in both.
    pub same: usize,
}

/// Where the failed run's log departs from the good one's.
#[derive(Debug, Clone, PartialEq)]
pub enum Departs {
    /// Every line of the failed log is in the good one, and it does not
    /// stop early either.
    Nowhere,
    /// The failed run's line, with what came around it; and what the good
    /// run wrote after the last line they share.
    At {
        line: String,
        bad: Vec<Line>,
        /// Which of `bad` is the line.
        at: usize,
        good: Vec<Line>,
    },
    /// The failed log stops where the good one goes on.
    Stops { good: Vec<Line> },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Compared {
    pub good: Run,
    /// The commit (or project revision) each was made from; empty when the
    /// server does not say.
    pub revisions: (String, String),
    pub commits: Result<Vec<Commit>>,
    pub params: Result<Params>,
    pub log: Result<Departs>,
    /// A log was longer than the bound and was read only that far.
    pub cut: bool,
}

/// Whether `a` ran before `b`. Ids are numbers that grow, except Puppet's.
fn before(a: &Run, b: &Run) -> bool {
    match (a.id.parse::<u64>(), b.id.parse::<u64>()) {
        (Ok(a), Ok(b)) => a < b,
        _ => a.started_ms < b.started_ms,
    }
}

/// The newest good run before `bad` in `runs` (newest first): one on the
/// same branch where there is one, else, with `any`, one on another.
pub fn pick(runs: &[Run], bad: &Run, any: bool) -> Option<Run> {
    let mut good = runs
        .iter()
        .filter(|r| r.state == RunState::Success && before(r, bad));
    let same = good.clone().find(|r| r.reference == bad.reference);
    same.or_else(|| any.then(|| good.next()).flatten()).cloned()
}

/// Compare `bad` with the last good run of `job`. `None` when there is no
/// good run before it.
pub async fn read(
    d: &mut dyn Driver,
    job: &Job,
    bad: &Run,
    log_max: usize,
    redactor: &Redactor,
) -> Result<Option<Compared>> {
    let Some(good) = d.last_good(job, bad).await? else {
        return Ok(None);
    };
    let (a, b) = (d.made(job, &good).await, d.made(job, bad).await);
    let (a, b) = match (a, b) {
        (Ok(a), Ok(b)) => (a, b),
        (Err(e), _) | (_, Err(e)) => {
            let none = Made {
                params: Err(e),
                ..Default::default()
            };
            (none.clone(), none)
        }
    };
    let mut commits = d
        .commits(job, (&good, &a.revision), (bad, &b.revision))
        .await;
    for c in commits.iter_mut().flatten() {
        c.title = redactor.apply(&c.title);
    }
    let revisions = (a.revision, b.revision);
    let params = match (a.params, b.params) {
        (Ok(a), Ok(b)) => Ok(params(&a, &b, redactor)),
        (Err(e), _) | (_, Err(e)) => Err(e),
    };
    let mut cut = false;
    let log = async {
        if !d.caps().log {
            return Err("this server's API does not serve run logs".to_string());
        }
        let (x, xcut) = whole_log(d, job, &good, log_max).await?;
        let (y, ycut) = whole_log(d, job, bad, log_max).await?;
        cut = xcut || ycut;
        Ok(departs(&redactor.apply(&x), &redactor.apply(&y)))
    }
    .await;
    Ok(Some(Compared {
        good,
        revisions,
        commits,
        params,
        log,
        cut,
    }))
}

/// A finished run's log from its beginning, at most `max` bytes of it, and
/// whether there was more.
async fn whole_log(d: &mut dyn Driver, job: &Job, run: &Run, max: usize) -> Result<(String, bool)> {
    let (mut text, mut from) = (String::new(), 0);
    for _ in 0..ROUNDS {
        let chunk = d.log(job, run, from).await?;
        text.push_str(&chunk.text);
        if text.len() > max {
            let end = (0..=max).rev().find(|i| text.is_char_boundary(*i));
            text.truncate(end.unwrap_or(0));
            // Not half a line: it would depart from the whole one.
            text.truncate(text.rfind('\n').map_or(text.len(), |i| i + 1));
            return Ok((text, true));
        }
        if !chunk.more || chunk.next <= from {
            break;
        }
        from = chunk.next;
    }
    Ok((text, false))
}

/// The parameters that differ, by name. A secret's value is never shown,
/// only that it is another one.
pub fn params(good: &[(String, String)], bad: &[(String, String)], redactor: &Redactor) -> Params {
    let of = |list: &[(String, String)], name: &str| {
        list.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone())
    };
    let mut names: Vec<&String> = good.iter().chain(bad).map(|(k, _)| k).collect();
    names.sort();
    names.dedup();
    let mut out = Params {
        differ: Vec::new(),
        same: 0,
    };
    for name in names {
        let (a, b) = (of(good, name), of(bad, name));
        if a == b {
            out.same += 1;
            continue;
        }
        let shown = |v: Option<String>| {
            v.map(|v| {
                if hs_core::secrets::looks_secret(name) && !v.is_empty() {
                    "••••".to_string()
                } else {
                    redactor.apply(&v)
                }
            })
        };
        out.differ.push(Param {
            name: name.clone(),
            good: shown(a),
            bad: shown(b),
        });
    }
    out
}

/// Lines that say who started a run, where it ran and from which commit:
/// they differ between any two runs, and the page shows those by themselves.
const ABOUT_THE_RUN: [&str; 8] = [
    "Started by ",
    "Running on ",
    "Building on ",
    "Building remotely on ",
    "Building in workspace ",
    "Commit message: ",
    "Obtained ",
    "Finished: ",
];

/// What a line says once times, durations and ids are left out, so two
/// runs of the same step read the same. `None` for a line that is only
/// about the run. A small plain number stays: `exit code 1` is not
/// `exit code 0`.
fn said(line: &Line) -> Option<String> {
    let text = plain(line.text.trim());
    if line.kind == Kind::Blank
        || text.is_empty()
        || ABOUT_THE_RUN.iter().any(|p| text.starts_with(p))
    {
        return None;
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text.as_str();
    while !rest.is_empty() {
        // A run of characters a time, a date or an id is written with.
        let end = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, ':' | '.' | '-' | '#')))
            .unwrap_or(rest.len());
        if end == 0 {
            let c = rest.chars().next().unwrap_or(' ');
            out.push(c);
            rest = &rest[c.len_utf8()..];
            continue;
        }
        let word = &rest[..end];
        let core = word.trim_end_matches([':', '.', '-']);
        if changes(core) {
            out.push('~');
            out.push_str(&word[core.len()..]);
        } else {
            push_parts(&mut out, word);
        }
        rest = &rest[end..];
    }
    Some(out)
}

/// A word with the ids inside it left out: `script-9f31c2ab.sh`, and a
/// long number that is glued to a name, `jenkins120007993.sh`.
fn push_parts(out: &mut String, word: &str) {
    for part in word.split_inclusive([':', '.', '-', '#']) {
        let core = part.trim_end_matches([':', '.', '-', '#']);
        if core.len() >= 7 && changes(core) {
            out.push('~');
        } else {
            let mut rest = core;
            while let Some(i) = rest.find(|c: char| c.is_ascii_digit()) {
                let digits = rest[i..].bytes().take_while(u8::is_ascii_digit).count();
                out.push_str(&rest[..i]);
                let number = &rest[i..i + digits];
                out.push_str(if digits >= 5 { "~" } else { number });
                rest = &rest[i + digits..];
            }
            out.push_str(rest);
        }
        out.push_str(&part[core.len()..]);
    }
}

/// Whether a word is a time, a duration, a run's number or an id: what is
/// new in every run.
fn changes(word: &str) -> bool {
    let digits = word.bytes().filter(u8::is_ascii_digit).count();
    if digits == 0 {
        return false;
    }
    let number = |w: &str| {
        w.starts_with(|c: char| c.is_ascii_digit())
            && w.bytes().all(|b| b.is_ascii_digit() || b == b'.')
    };
    // 12:03:55, 2026-12-30T12:03:55.123Z, 2026-12-30.
    let clock = word.contains(':') && number(word.split(':').next_back().unwrap_or_default());
    let date = word.len() >= 10
        && word.as_bytes()[4] == b'-'
        && word.as_bytes()[7] == b'-'
        && word[..4].bytes().all(|b| b.is_ascii_digit());
    // 12s, 1.24ms, 3m07s.
    let unit = word.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.');
    let duration = word.len() > unit.len()
        && (matches!(
            unit,
            "ms" | "s" | "sec" | "secs" | "seconds" | "min" | "m" | "h" | "us" | "ns"
        ) || (unit.starts_with(['m', 'h'])
            && unit.ends_with('s')
            && unit[1..unit.len() - 1]
                .bytes()
                .all(|b| b.is_ascii_digit() || b == b'm')));
    // #41, a long number, a commit, a UUID.
    let run_number = word.strip_prefix('#').is_some_and(number);
    let long = number(word) && !word.contains('.') && word.len() >= 5;
    let hex = word.len() >= 7
        && word.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
        && word.bytes().any(|b| b.is_ascii_alphabetic());
    clock || date || duration || run_number || long || hex
}

/// `text` without terminal colours.
fn plain(text: &str) -> String {
    if !text.contains('\u{1b}') {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.push(c);
        } else if chars.next_if_eq(&'[').is_some() {
            for c in chars.by_ref() {
                if ('@'..='~').contains(&c) {
                    break;
                }
            }
        }
    }
    out
}

/// The first line of the failed log that the good one does not have. Two
/// steps that ran side by side write in any order, so a line counts as
/// shared wherever the good log has it.
pub fn departs(good: &str, bad: &str) -> Departs {
    let (good, bad) = (logfmt::lines(good), logfmt::lines(bad));
    let good_said: Vec<Option<String>> = good.iter().map(said).collect();
    let known: HashSet<&str> = good_said.iter().flatten().map(String::as_str).collect();
    let mut last_shared: Option<String> = None;
    let mut found = None;
    for (i, l) in bad.iter().enumerate() {
        let Some(t) = said(l) else { continue };
        if !known.contains(t.as_str()) {
            found = Some(i);
            break;
        }
        last_shared = Some(t);
    }
    // What the good run wrote after the last line they share.
    let after = match &last_shared {
        Some(t) => good_said
            .iter()
            .rposition(|g| g.as_ref() == Some(t))
            .map_or(0, |i| i + 1),
        None => 0,
    };
    let went_on: Vec<Line> = good[after..].iter().take(AFTER).cloned().collect();
    let goes_on = good_said[after..].iter().any(Option::is_some);
    match found {
        Some(i) => {
            let from = i.saturating_sub(BEFORE);
            Departs::At {
                line: plain(bad[i].text.trim()),
                bad: bad[from..].iter().take(BEFORE + AFTER).cloned().collect(),
                at: i - from,
                good: went_on,
            }
        }
        None if goes_on => Departs::Stops { good: went_on },
        None => Departs::Nowhere,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver::{Caps, Listing, LogChunk, RunForm, ServerInfo};

    fn run(id: &str, state: RunState, branch: &str) -> Run {
        Run {
            id: id.into(),
            number: format!("#{id}"),
            state,
            reference: branch.into(),
            ..Default::default()
        }
    }

    #[test]
    fn times_and_ids_do_not_count_as_a_difference() {
        let good = "Started by user dev\n\
                    [Pipeline] { (Build)\n\
                    [shop] $ /bin/sh -xe /tmp/jenkins12000799368745459436.sh\n\
                    running durable-9f31c2ab/script.sh\n\
                    12:03:55 compiling shop at 9f31c2ab77\n\
                    Finished in 12.4s, build #41, 3f2504e0-4f89-11d3-9a0c-0305e82c3301\n\
                    \u{1b}[32mtests passed\u{1b}[0m\n";
        let bad = "Started by timer\n\
                   [Pipeline] { (Build)\n\
                   [shop] $ /bin/sh -xe /tmp/jenkins7745001.sh\n\
                   running durable-0c77aa1b/script.sh\n\
                   14:20:01 compiling shop at 0c77aa1b2e\n\
                   Finished in 9s, build #42, 7c9e6679-7425-40de-944b-e07fc1f90ae7\n\
                   tests passed\n";
        assert_eq!(departs(good, bad), Departs::Nowhere);
    }

    #[test]
    fn the_first_line_that_departs_comes_with_what_is_around_it() {
        let good = "a\nb\nexit code 0\npublished\n";
        let bad = "a\nb\nexit code 1\nERROR no database\n";
        let Departs::At {
            line,
            bad,
            at,
            good,
        } = departs(good, bad)
        else {
            panic!("it departs");
        };
        assert_eq!(line, "exit code 1");
        assert_eq!((bad.len(), at), (4, 2));
        assert_eq!(good[0].text, "exit code 0");
    }

    #[test]
    fn steps_that_ran_in_another_order_are_still_shared() {
        assert_eq!(departs("a\nb\nc\n", "b\na\nc\n"), Departs::Nowhere);
    }

    #[test]
    fn a_log_that_stops_early_says_what_the_good_run_did_next() {
        let Departs::Stops { good } = departs("a\nb\nc\nd\n", "a\nb\nFinished: FAILURE\n") else {
            panic!("it stops");
        };
        assert_eq!(good[0].text, "c");
    }

    #[test]
    fn a_secret_that_changed_is_said_but_never_shown() {
        let p = |v: &[(&str, &str)]| -> Vec<(String, String)> {
            v.iter()
                .map(|(a, b)| (a.to_string(), b.to_string()))
                .collect()
        };
        let redactor = Redactor::default();
        redactor.add("vault-known");
        let r = params(
            &p(&[
                ("DB_PASSWORD", "hunter-1"),
                ("TARGET", "staging"),
                ("SAME", "x"),
                ("URL", "a"),
            ]),
            &p(&[
                ("DB_PASSWORD", "hunter-2"),
                ("TARGET", "production"),
                ("SAME", "x"),
                ("URL", "b?k=vault-known"),
                ("NEW", "1"),
            ]),
            &redactor,
        );
        assert_eq!(r.same, 1);
        assert_eq!(r.differ.len(), 4);
        let text = format!("{r:?}");
        assert!(!text.contains("hunter") && !text.contains("vault-known"));
        assert!(text.contains("production"));
        assert_eq!(r.differ[1].good, None, "NEW was not there before");
    }

    #[test]
    fn the_last_good_run_is_before_the_failed_one_and_on_its_branch_first() {
        let runs = [
            run("9", RunState::Success, "main"),
            run("8", RunState::Failure, "main"),
            run("7", RunState::Success, "feature"),
            run("6", RunState::Success, "main"),
        ];
        let got = |i: usize, any| pick(&runs, &runs[i], any).map(|r| r.id);
        assert_eq!(got(1, false).as_deref(), Some("6"));
        let other = run("8", RunState::Failure, "fix");
        assert_eq!(pick(&runs, &other, false), None);
        assert_eq!(
            pick(&runs, &other, true).map(|r| r.id).as_deref(),
            Some("7")
        );
        assert_eq!(got(3, true), None);
    }

    /// A server that has only ever failed, or whose log is `log`.
    struct Fake {
        info: ServerInfo,
        runs: Vec<Run>,
        log: String,
    }

    #[async_trait::async_trait]
    impl Driver for Fake {
        fn info(&self) -> &ServerInfo {
            &self.info
        }
        fn caps(&self) -> Caps {
            Caps {
                log: true,
                ..Default::default()
            }
        }
        async fn jobs(&mut self) -> Result<Listing> {
            Ok(Listing::default())
        }
        async fn runs(&mut self, _: &Job) -> Result<Vec<Run>> {
            Ok(self.runs.clone())
        }
        async fn form(&mut self, _: &Job) -> Result<RunForm> {
            Ok(RunForm::default())
        }
        async fn trigger(&mut self, _: &Job, _: &[(String, String)]) -> Result<String> {
            Ok(String::new())
        }
        async fn cancel(&mut self, _: &Job, _: &Run) -> Result<String> {
            Ok(String::new())
        }
        async fn log(&mut self, _: &Job, _: &Run, from: u64) -> Result<LogChunk> {
            Ok(crate::driver::slice_from(self.log.clone(), from, false))
        }
    }

    fn wait<T>(f: impl Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("a runtime")
            .block_on(f)
    }

    #[test]
    fn a_job_that_never_passed_has_nothing_to_compare_with() {
        let bad = run("2", RunState::Failure, "main");
        let mut d = Fake {
            info: ServerInfo::default(),
            runs: vec![bad.clone(), run("1", RunState::Failure, "main")],
            log: String::new(),
        };
        let r = wait(read(
            &mut d,
            &Job::default(),
            &bad,
            1000,
            &Redactor::default(),
        ));
        assert_eq!(r, Ok(None));
    }

    #[test]
    fn what_a_server_does_not_give_is_said_and_a_long_log_is_read_to_its_bound() {
        let bad = run("2", RunState::Failure, "main");
        let mut d = Fake {
            info: ServerInfo::default(),
            runs: vec![bad.clone(), run("1", RunState::Success, "main")],
            log: "a line of ten\n".repeat(100),
        };
        let r = wait(read(
            &mut d,
            &Job::default(),
            &bad,
            100,
            &Redactor::default(),
        ))
        .expect("read")
        .expect("a good run");
        assert!(r.cut);
        assert!(r.commits.is_err() && r.params.is_err());
        assert_eq!(r.log, Ok(Departs::Nowhere));
    }
}
