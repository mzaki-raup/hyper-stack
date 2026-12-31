//! Starting a branch in a local repository, asked for by a tool that is not
//! the Git activity (the Tracker's Start Work, FEAT-0256). A tool may not
//! depend on another (ADR-004), so the shell hands in what does it.

use std::path::Path;
use std::sync::{Arc, OnceLock};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Started {
    /// A new branch, from what was checked out.
    Created,
    /// It was there already, and is checked out now.
    Switched,
}

/// Runs git and waits for it: never on the UI thread.
pub trait Branches: Send + Sync {
    /// Check `name` out in the repository at `root`, making it when it is
    /// not there. Changes that are not committed are carried over, or git
    /// refuses.
    fn start(&self, root: &Path, name: &str) -> Result<Started, String>;
}

#[derive(Clone, Default)]
pub struct Slot(Arc<OnceLock<Arc<dyn Branches>>>);

impl Slot {
    /// The first one stays.
    pub fn register(&self, b: Arc<dyn Branches>) {
        let _ = self.0.set(b);
    }

    pub fn get(&self) -> Option<Arc<dyn Branches>> {
        self.0.get().cloned()
    }
}

/// The longest name [`name_for`] makes, in characters.
const NAME_MAX: usize = 60;

/// A branch name for an issue: its key, then the words of its summary -
/// `42-fix-the-login`, `OPS-12-rotate-the-keys`. Only letters, digits and
/// single dashes, so git and a shell take it as it is.
pub fn name_for(key: &str, summary: &str) -> String {
    let words = |text: &str| -> Vec<String> {
        text.split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(str::to_string)
            .collect()
    };
    let mut name = words(key).join("-");
    for w in words(&summary.to_lowercase()) {
        if name.chars().count() + 1 + w.chars().count() > NAME_MAX {
            break;
        }
        if !name.is_empty() {
            name.push('-');
        }
        name.push_str(&w);
    }
    name
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_branch_is_named_after_its_issue() {
        for (key, summary, name) in [
            ("#42", "Fix the login", "42-fix-the-login"),
            (
                "OPS-12",
                "Rotate the *keys* (again)!",
                "OPS-12-rotate-the-keys-again",
            ),
            ("7", "--force; rm -rf $HOME `x`", "7-force-rm-rf-home-x"),
            ("7", "Größe ändern", "7-größe-ändern"),
            ("7", "../../etc", "7-etc"),
            ("7", "?!", "7"),
        ] {
            assert_eq!(name_for(key, summary), name);
        }
        // It ends at a whole word.
        let long = name_for("9", &"word ".repeat(40));
        assert!(long.len() <= NAME_MAX && long.ends_with("-word"), "{long}");
    }
}
