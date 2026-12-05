//! What the tab may change (`docs/tools/email.md` §6): delete and the read
//! flag, nothing else; on a protected environment (or a read-only profile)
//! nothing until Allow Writes is set for the tab; and a verb the server
//! cannot do is drawn disabled with the reason (§4.1's capability table).
//! Every write verb asks [`Guard::why_not`] before it is offered and
//! again before it is sent.

use hs_core::i18n::I18n;

use crate::provider::{Caps, ReadFlag};

/// The write verbs of §6.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verb {
    Delete,
    DeleteAll,
    MarkRead,
    MarkUnread,
}

/// Why a verb is not offered now, as a Fluent key and its argument.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Why {
    /// The profile says read-only; Allow Writes cannot lift it.
    ReadOnlyProfile,
    /// A protected environment, until Allow Writes (the environment's name).
    Protected(String),
    /// The server keeps no read flag.
    NoReadFlag,
    /// The server sets its flag but never clears it.
    ReadOnlyFlag,
    /// Nothing is picked.
    NothingPicked,
}

impl Why {
    pub fn sentence(&self, i18n: &I18n) -> String {
        match self {
            Why::ReadOnlyProfile => i18n.t("email-why-read-only"),
            Why::Protected(env) => i18n.t_args("email-why-protected", &[("env", env)]),
            Why::NoReadFlag => i18n.t("email-why-no-read-flag"),
            Why::ReadOnlyFlag => i18n.t("email-why-read-only-flag"),
            Why::NothingPicked => i18n.t("email-why-nothing-picked"),
        }
    }
}

/// The tab's write guard. `unlocked` is Allow Writes, for this tab only;
/// a reconnect or a new tab is read-only again.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Guard {
    /// The protected environment the server belongs to, if it does.
    pub protected: Option<String>,
    pub profile_read_only: bool,
    pub unlocked: bool,
}

impl Guard {
    /// Why writes are refused, whatever the verb.
    pub fn refusal(&self) -> Option<Why> {
        if self.profile_read_only {
            Some(Why::ReadOnlyProfile)
        } else {
            self.protected
                .as_ref()
                .filter(|_| !self.unlocked)
                .map(|env| Why::Protected(env.clone()))
        }
    }

    /// Take the protected environment as it is now (BUG-0106). The guard
    /// is made when the tab connects, but the environment can become
    /// protected afterwards: the active one is switched, or it is only
    /// known after a restored tab has connected. A change locks the tab
    /// again - Allow Writes was given for the environment it named.
    pub fn follow(&mut self, protected: Option<String>) {
        if self.protected != protected {
            self.protected = protected;
            self.unlocked = false;
        }
    }

    /// Whether the toolbar offers Allow Writes.
    pub fn can_unlock(&self) -> bool {
        self.protected.is_some() && !self.profile_read_only && !self.unlocked
    }

    /// Why `verb` cannot be done now, or `None` when it can. `picked` is
    /// how many messages are selected.
    pub fn why_not(&self, verb: Verb, caps: Caps, picked: usize) -> Option<Why> {
        match (verb, caps.read_flag) {
            (Verb::MarkRead | Verb::MarkUnread, ReadFlag::None) => {
                return Some(Why::NoReadFlag);
            }
            (Verb::MarkUnread, ReadFlag::ReadOnly | ReadFlag::SeenOnly) => {
                return Some(Why::ReadOnlyFlag);
            }
            _ => {}
        }
        if let Some(w) = self.refusal() {
            return Some(w);
        }
        (verb != Verb::DeleteAll && picked == 0).then_some(Why::NothingPicked)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::Product;

    const WRITES: [Verb; 4] = [
        Verb::Delete,
        Verb::DeleteAll,
        Verb::MarkRead,
        Verb::MarkUnread,
    ];

    /// BUG-0106: a tab that connected before its environment was
    /// protected (the active one switched, or a tab restored at start) is
    /// guarded from the frame the environment is; Allow Writes given for
    /// one environment does not carry to another, and an unchanged
    /// environment keeps it.
    #[test]
    fn a_tab_open_before_its_environment_was_protected_is_guarded_too() {
        let caps = Product::Mailpit.caps();
        let mut g = Guard::default();
        assert_eq!(g.why_not(Verb::Delete, caps, 1), None, "not protected yet");
        g.follow(Some("PROD".into()));
        assert!(g.can_unlock());
        for v in WRITES {
            assert_eq!(
                g.why_not(v, caps, 1),
                Some(Why::Protected("PROD".into())),
                "{v:?}"
            );
        }
        g.unlocked = true;
        g.follow(Some("PROD".into()));
        assert!(g.unlocked, "the same environment keeps Allow Writes");
        g.follow(Some("PROD-SUPPORT".into()));
        assert!(!g.unlocked, "another protected environment locks it again");
        g.follow(None);
        assert_eq!(g.why_not(Verb::Delete, caps, 1), None);
    }

    /// §6: every write is refused on a protected server until Allow Writes,
    /// with the environment named; a read-only profile stays refused.
    #[test]
    fn every_write_is_refused_on_a_protected_server_until_allow_writes() {
        let caps = Product::Mailpit.caps();
        let mut g = Guard {
            protected: Some("PROD".into()),
            ..Default::default()
        };
        assert!(g.can_unlock());
        for v in WRITES {
            assert_eq!(
                g.why_not(v, caps, 1),
                Some(Why::Protected("PROD".into())),
                "{v:?}"
            );
        }
        g.unlocked = true;
        assert!(!g.can_unlock());
        for v in WRITES {
            assert_eq!(g.why_not(v, caps, 1), None, "{v:?}");
        }
        let ro = Guard {
            protected: Some("PROD".into()),
            profile_read_only: true,
            unlocked: true,
        };
        assert!(!ro.can_unlock());
        assert_eq!(
            ro.why_not(Verb::Delete, caps, 1),
            Some(Why::ReadOnlyProfile)
        );
        // Not protected: free, once something is picked.
        let free = Guard::default();
        assert_eq!(
            free.why_not(Verb::Delete, caps, 0),
            Some(Why::NothingPicked)
        );
        assert_eq!(free.why_not(Verb::DeleteAll, caps, 0), None);
    }

    /// §4.1: a verb the server cannot do carries its reason, whatever the
    /// environment.
    #[test]
    fn a_disabled_verb_carries_its_reason() {
        let i = I18n::load("en");
        let g = Guard::default();
        let hog = Product::MailHog.caps();
        assert_eq!(g.why_not(Verb::MarkRead, hog, 1), Some(Why::NoReadFlag));
        assert_eq!(g.why_not(Verb::MarkUnread, hog, 1), Some(Why::NoReadFlag));
        assert_eq!(g.why_not(Verb::Delete, hog, 1), None);
        let smtp = Product::Smtp4dev.caps();
        assert_eq!(g.why_not(Verb::MarkRead, smtp, 1), None);
        assert_eq!(
            g.why_not(Verb::MarkUnread, smtp, 1),
            Some(Why::ReadOnlyFlag)
        );
        for w in [
            Why::ReadOnlyProfile,
            Why::Protected("PROD".into()),
            Why::NoReadFlag,
            Why::ReadOnlyFlag,
            Why::NothingPicked,
        ] {
            let t = w.sentence(&i);
            assert!(!t.starts_with("email-why"), "{w:?} has no message");
        }
        assert!(Why::Protected("PROD".into()).sentence(&i).contains("PROD"));
    }
}
