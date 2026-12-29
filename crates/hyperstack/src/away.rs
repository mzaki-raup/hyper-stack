//! Which work that ended is told to a user who is in another window
//! (FEAT-0231): the shell flashes the taskbar for it and keeps it in the
//! notifications.

use std::collections::HashSet;
use std::time::Duration;

use hs_core::i18n::I18n;
use hs_core::jobs::{Finished, FinishedKind};
use hs_core::tool::ToastLevel;

/// Settings → General.
#[derive(Debug, Clone, Copy)]
pub struct Rule {
    pub on: bool,
    /// The shortest work that counts.
    pub after: Duration,
}

#[derive(Default)]
pub struct Away {
    /// Tabs whose bell was told since the window was last in front: a
    /// program that rings all night is one line, not a thousand.
    rang: HashSet<u64>,
}

impl Away {
    /// Of what has `ended`, what the user is told. With the window in front
    /// (`here`) nothing is: they see it end.
    pub fn worth_telling(&mut self, ended: Vec<Finished>, here: bool, rule: Rule) -> Vec<Finished> {
        if here {
            self.rang.clear();
            return Vec::new();
        }
        if !rule.on {
            return Vec::new();
        }
        ended
            .into_iter()
            .filter(|f| match f.kind {
                FinishedKind::Work { took, .. } => took >= rule.after,
                FinishedKind::Bell => self.rang.insert(f.tab.unwrap_or_default()),
            })
            .collect()
    }
}

/// How the notification says it.
pub fn words(i18n: &I18n, f: &Finished) -> (ToastLevel, String) {
    match f.kind {
        FinishedKind::Work { took, ok } => {
            let key = if ok { "done-ok" } else { "done-failed" };
            let text = i18n.t_args(key, &[("title", &f.title), ("took", &length(took))]);
            let level = if ok {
                ToastLevel::Success
            } else {
                ToastLevel::Error
            };
            (level, text)
        }
        FinishedKind::Bell => (
            ToastLevel::Info,
            i18n.t_args("done-bell", &[("title", &f.title)]),
        ),
    }
}

/// `45 s`, `2 min 5 s`, `1 h 3 min`.
fn length(d: Duration) -> String {
    match d.as_secs() {
        s @ 0..60 => format!("{s} s"),
        s @ 60..3600 => format!("{} min {} s", s / 60, s % 60),
        s => format!("{} h {} min", s / 3600, s % 3600 / 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RULE: Rule = Rule {
        on: true,
        after: Duration::from_secs(10),
    };

    fn work(title: &str, secs: u64, ok: bool) -> Finished {
        Finished {
            kind: FinishedKind::Work {
                took: Duration::from_secs(secs),
                ok,
            },
            tool: "db".into(),
            title: title.into(),
            tab: Some(1),
        }
    }

    fn bell(tab: u64) -> Finished {
        Finished {
            kind: FinishedKind::Bell,
            tool: "terminal".into(),
            title: "bash".into(),
            tab: Some(tab),
        }
    }

    #[test]
    fn only_long_work_with_the_window_away_is_told() {
        let mut away = Away::default();
        let ended = || vec![work("short", 9, true), work("long", 10, false)];
        let told = away.worth_telling(ended(), false, RULE);
        assert_eq!(told, [work("long", 10, false)]);
        assert!(away.worth_telling(ended(), true, RULE).is_empty());
        let off = Rule { on: false, ..RULE };
        assert!(away.worth_telling(ended(), false, off).is_empty());
    }

    #[test]
    fn a_tab_that_keeps_ringing_is_told_once_until_the_user_is_back() {
        let mut away = Away::default();
        let told = away.worth_telling(vec![bell(1), bell(1), bell(2)], false, RULE);
        assert_eq!(told, [bell(1), bell(2)]);
        assert!(away.worth_telling(vec![bell(1)], false, RULE).is_empty());
        away.worth_telling(Vec::new(), true, RULE);
        assert_eq!(away.worth_telling(vec![bell(1)], false, RULE), [bell(1)]);
    }

    #[test]
    fn the_words_say_how_it_went_and_how_long_it_took() {
        let i18n = I18n::load("en");
        let (level, text) = words(&i18n, &work("Export", 125, false));
        assert_eq!(level, ToastLevel::Error);
        assert!(
            text.contains("Export") && text.contains("2 min 5 s"),
            "{text}"
        );
        assert_eq!(length(Duration::from_secs(3780)), "1 h 3 min");
    }
}
