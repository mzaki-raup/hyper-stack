//! What a server tab may do (`docs/tools/etl.md` §4.9.5). Status,
//! transforms and logs are always readable; **Run** and **Stop** change
//! the server, so on a protected tab they are refused until Allow Writes
//! is set for that tab, and a read-only profile refuses them always.
//! Every run verb asks [`Guard::why_not`] before it is offered and again
//! before it is sent.

use hs_core::i18n::I18n;

/// The verbs that change the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verb {
    Run,
    Stop,
}

/// Why a verb is not offered now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Why {
    /// The profile says read-only; Allow Writes cannot lift it.
    ReadOnlyProfile,
    /// A protected environment, until Allow Writes (its name).
    Protected(String),
    /// The Hop environment's name reads as production, until Allow Writes.
    HopEnvironment(String),
    /// Stop: no run is picked.
    NothingPicked,
    /// Stop: the picked run has ended.
    Ended,
}

impl Why {
    pub fn sentence(&self, i18n: &I18n) -> String {
        match self {
            Why::ReadOnlyProfile => i18n.t("etl-server-why-read-only"),
            Why::Protected(env) => i18n.t_args("etl-server-why-protected", &[("env", env)]),
            Why::HopEnvironment(env) => {
                i18n.t_args("etl-server-why-hop-environment", &[("env", env)])
            }
            Why::NothingPicked => i18n.t("etl-server-why-nothing-picked"),
            Why::Ended => i18n.t("etl-server-why-ended"),
        }
    }
}

/// The Hop environment's name when it reads as production (production
/// and production support, by `environments::matched_tier`).
pub fn production_hop_environment(name: &str) -> Option<String> {
    let name = name.trim();
    hs_core::environments::matched_tier(name)
        .filter(|t| t.is_production())
        .map(|_| name.to_string())
}

/// The tab's guard. `unlocked` is Allow Writes, for this tab only; a
/// reconnect or a new tab is guarded again.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Guard {
    /// The protected environment the connection belongs to, if it does.
    pub protected: Option<String>,
    /// The Hop environment, when its name reads as production.
    pub hop_environment: Option<String>,
    pub profile_read_only: bool,
    pub unlocked: bool,
}

impl Guard {
    /// Why the run verbs are refused, whichever it is. The connection's
    /// environment is named before the Hop environment's.
    pub fn refusal(&self) -> Option<Why> {
        if self.profile_read_only {
            return Some(Why::ReadOnlyProfile);
        }
        if self.unlocked {
            return None;
        }
        self.protected
            .clone()
            .map(Why::Protected)
            .or_else(|| self.hop_environment.clone().map(Why::HopEnvironment))
    }

    /// Take the protected environment as it is now (BUG-0106): it can
    /// become protected after the tab connected. A change locks the tab
    /// again - Allow Writes was given for the environment it named.
    pub fn follow(&mut self, protected: Option<String>) {
        if self.protected != protected {
            self.protected = protected;
            self.unlocked = false;
        }
    }

    /// Whether the tab is a protected one, unlocked or not.
    pub fn is_protected(&self) -> bool {
        self.protected.is_some() || self.hop_environment.is_some()
    }

    /// Whether the toolbar offers Allow Writes.
    pub fn can_unlock(&self) -> bool {
        self.is_protected() && !self.profile_read_only && !self.unlocked
    }

    /// Why `verb` cannot be done now, or `None` when it can. `picked` is
    /// the selected run: `None` for none, else whether it has ended.
    pub fn why_not(&self, verb: Verb, picked: Option<bool>) -> Option<Why> {
        if let Some(w) = self.refusal() {
            return Some(w);
        }
        match (verb, picked) {
            (Verb::Stop, None) => Some(Why::NothingPicked),
            (Verb::Stop, Some(true)) => Some(Why::Ended),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VERBS: [Verb; 2] = [Verb::Run, Verb::Stop];
    const RUNNING: Option<bool> = Some(false);

    #[test]
    fn a_protected_environment_refuses_every_run_verb_until_allow_writes() {
        let mut g = Guard {
            protected: Some("PROD".into()),
            ..Default::default()
        };
        assert!(g.can_unlock());
        for v in VERBS {
            assert_eq!(
                g.why_not(v, RUNNING),
                Some(Why::Protected("PROD".into())),
                "{v:?}"
            );
        }
        g.unlocked = true;
        for v in VERBS {
            assert_eq!(g.why_not(v, RUNNING), None, "{v:?}");
        }
        assert!(!g.can_unlock());
    }

    #[test]
    fn a_hop_environment_named_like_production_protects_the_tab_too() {
        assert_eq!(
            production_hop_environment(" prod-eu "),
            Some("prod-eu".into())
        );
        assert_eq!(
            production_hop_environment("PROD-SUPPORT"),
            Some("PROD-SUPPORT".into())
        );
        for name in ["", "dev", "preprod", "uat2", "samples"] {
            assert_eq!(production_hop_environment(name), None, "{name}");
        }
        let mut g = Guard {
            hop_environment: production_hop_environment("production"),
            ..Default::default()
        };
        assert!(g.is_protected() && g.can_unlock());
        for v in VERBS {
            assert_eq!(
                g.why_not(v, RUNNING),
                Some(Why::HopEnvironment("production".into())),
                "{v:?}"
            );
        }
        // Both: the connection's environment is the one named.
        g.protected = Some("LIVE".into());
        assert_eq!(g.refusal(), Some(Why::Protected("LIVE".into())));
    }

    #[test]
    fn a_read_only_profile_refuses_whatever_is_unlocked() {
        let g = Guard {
            profile_read_only: true,
            unlocked: true,
            ..Default::default()
        };
        for v in VERBS {
            assert_eq!(g.why_not(v, RUNNING), Some(Why::ReadOnlyProfile), "{v:?}");
        }
        assert!(!g.can_unlock());
    }

    /// BUG-0106's rule: Allow Writes given for one environment does not
    /// carry to another, and an unchanged environment keeps it.
    #[test]
    fn a_change_of_environment_locks_the_tab_again() {
        let mut g = Guard::default();
        assert_eq!(g.why_not(Verb::Run, None), None, "not protected");
        g.follow(Some("PROD".into()));
        assert!(g.why_not(Verb::Run, None).is_some());
        g.unlocked = true;
        g.follow(Some("PROD".into()));
        assert!(g.unlocked);
        g.follow(Some("PROD-EU".into()));
        assert!(!g.unlocked);
    }

    #[test]
    fn stop_needs_a_run_that_is_still_going() {
        let g = Guard::default();
        assert_eq!(g.why_not(Verb::Stop, None), Some(Why::NothingPicked));
        assert_eq!(g.why_not(Verb::Stop, Some(true)), Some(Why::Ended));
        assert_eq!(g.why_not(Verb::Stop, RUNNING), None);
        assert_eq!(g.why_not(Verb::Run, None), None);
    }
}
