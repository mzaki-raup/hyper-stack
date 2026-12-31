//! Starting a branch for another tool (FEAT-0256).

use std::path::Path;

use hs_core::branches::{Branches, Started};

pub struct Local;

impl Branches for Local {
    fn start(&self, root: &Path, name: &str) -> Result<Started, String> {
        let there = hs_git::write::valid_branch_name(root, name)
            .and_then(|()| hs_git::branches(root))
            .map_err(|e| e.to_string())?
            .iter()
            .any(|b| !b.remote && b.name == name);
        let (done, how) = if there {
            (hs_git::write::checkout(root, name), Started::Switched)
        } else {
            (
                hs_git::write::create_branch(root, name, None),
                Started::Created,
            )
        };
        done.map(|()| how).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_branch_is_made_once_and_then_switched_to() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let run = |args: &[&str]| {
            let mut git = hs_core::paths::background_command("git");
            let out = git.arg("-C").arg(root).args(args).output().unwrap();
            assert!(out.status.success(), "{args:?}: {out:?}");
        };
        run(&["init", "-q", "--initial-branch=main"]);
        run(&["config", "user.name", "Ada"]);
        run(&["config", "user.email", "ada@example.com"]);
        run(&["config", "commit.gpgsign", "false"]);
        std::fs::write(root.join("a.txt"), "one").unwrap();
        run(&["add", "."]);
        run(&["commit", "-q", "-m", "one"]);
        let now = || hs_git::status(root).unwrap().branch.unwrap();

        // What is not committed comes along.
        std::fs::write(root.join("a.txt"), "two").unwrap();
        assert_eq!(Local.start(root, "42-fix"), Ok(Started::Created));
        assert_eq!(now(), "42-fix");
        assert_eq!(std::fs::read_to_string(root.join("a.txt")).unwrap(), "two");
        run(&["commit", "-qam", "two"]);
        run(&["switch", "-q", "main"]);
        assert_eq!(Local.start(root, "42-fix"), Ok(Started::Switched));
        assert_eq!(now(), "42-fix");

        // An option or a broken name is no branch, and git's own refusal
        // comes back: here a change that the switch would lose.
        for bad in ["--orphan", "-d", "a..b", "a b", ""] {
            assert!(Local.start(root, bad).is_err(), "{bad}");
        }
        std::fs::write(root.join("a.txt"), "three").unwrap();
        assert!(Local.start(root, "main").is_err());
        assert_eq!(now(), "42-fix");
        assert!(Local.start(&root.join("none"), "x").is_err());
    }
}
