//! The search for the commit that broke something (`git bisect`). What is
//! shown is read from git's own files and refs each time, so a search that
//! was begun on the command line, or before the app was closed, is the same
//! search (docs/tools/git-activity.md, FEAT-0255).

use std::path::Path;

use crate::{Commit, GitError, Result, git};

/// How a commit did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    Good,
    Bad,
    /// It cannot be told (it does not build).
    Skip,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    /// `commit` is checked out to be tried; `left` can still be the one,
    /// it among them.
    Try { commit: Commit, left: usize },
    /// The first bad commit.
    Found(Commit),
    /// Every commit left was skipped: it is one of these.
    OneOf(Vec<Commit>),
    /// A good or a bad commit is still to be named.
    Waiting,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Bisect {
    /// The branch, or the commit, Stop goes back to.
    pub from: String,
    pub step: Step,
}

impl Bisect {
    pub fn is_over(&self) -> bool {
        matches!(self.step, Step::Found(_) | Step::OneOf(_))
    }
}

/// The most skipped commits that are listed.
const MAX_LISTED: usize = 50;

/// The tries that are left at the most, the one checked out among them.
pub fn tries(left: usize) -> u32 {
    // The bad one is in `left` too, and needs no try.
    usize::BITS - left.saturating_sub(1).leading_zeros()
}

/// Whether a search is under way. Reads one file name.
pub fn is_on(root: &Path) -> bool {
    dir(root).join("BISECT_START").exists()
}

fn dir(root: &Path) -> std::path::PathBuf {
    crate::git_dir(root).unwrap_or_else(|| root.join(".git"))
}

fn text(root: &Path, args: &[&str]) -> Result<String> {
    Ok(String::from_utf8_lossy(&git(root, args)?)
        .trim()
        .to_string())
}

/// git's words for bad and good: `bad` and `good` unless the search was
/// begun with others (`--term-old`).
fn terms(root: &Path) -> (String, String) {
    let file = std::fs::read_to_string(dir(root).join("BISECT_TERMS")).unwrap_or_default();
    let mut lines = file.lines().map(str::trim).filter(|l| !l.is_empty());
    let bad = lines.next().unwrap_or("bad").to_string();
    (bad, lines.next().unwrap_or("good").to_string())
}

fn commits(root: &Path, ids: &[&str]) -> Result<Vec<Commit>> {
    let mut args = vec!["log", "--no-walk=unsorted", crate::LOG_FORMAT];
    args.extend(ids);
    Ok(crate::parse_log(&text(root, &args)?))
}

fn commit(root: &Path, id: &str) -> Result<Commit> {
    commits(root, &[id])?.pop().ok_or_else(|| GitError::Failed {
        command: "log".into(),
        message: format!("no commit {id}"),
    })
}

/// The search under way, or `None`. Blocks: runs git.
pub fn state(root: &Path) -> Result<Option<Bisect>> {
    if !is_on(root) {
        return Ok(None);
    }
    let from = std::fs::read_to_string(dir(root).join("BISECT_START"))
        .unwrap_or_default()
        .trim()
        .to_string();
    let (bad_term, good_term) = terms(root);
    let refs = text(
        root,
        &[
            "for-each-ref",
            "refs/bisect",
            "--format=%(objectname) %(refname:lstrip=2)",
        ],
    )?;
    let (mut bad, mut good, mut skipped) = (None, Vec::new(), Vec::new());
    for (id, name) in refs.lines().filter_map(|l| l.split_once(' ')) {
        if name == bad_term {
            bad = Some(id.to_string());
        } else if name
            .strip_prefix(&good_term)
            .is_some_and(|r| r.starts_with('-'))
        {
            good.push(format!("^{id}"));
        } else if name.starts_with("skip-") {
            skipped.push(id.to_string());
        }
    }
    let Some(bad) = bad.filter(|_| !good.is_empty()) else {
        return Ok(Some(Bisect {
            from,
            step: Step::Waiting,
        }));
    };
    // What the bad commit has and no good one: the broken one is in it.
    let mut args = vec!["rev-list", bad.as_str()];
    args.extend(good.iter().map(String::as_str));
    let left = text(root, &args)?;
    let left: Vec<&str> = left.lines().collect();
    let open = left
        .iter()
        .any(|id| *id != bad && !skipped.iter().any(|s| s == id));
    let step = if open {
        Step::Try {
            commit: commit(root, "HEAD")?,
            left: left.len(),
        }
    } else if left.len() <= 1 {
        Step::Found(commit(root, &bad)?)
    } else {
        Step::OneOf(commits(root, &left[..left.len().min(MAX_LISTED)])?)
    };
    Ok(Some(Bisect { from, step }))
}

/// Why a search did not begin.
#[derive(Debug)]
pub enum StartError {
    /// Files are changed: each step checks another commit out over them.
    Dirty,
    /// Another operation, or another search, has to end first.
    Busy,
    Git(GitError),
}

impl From<GitError> for StartError {
    fn from(e: GitError) -> Self {
        Self::Git(e)
    }
}

/// Begin: `bad` is broken, `good` was not. Checks a commit between them
/// out.
pub fn start(root: &Path, bad: &str, good: &str) -> std::result::Result<(), StartError> {
    if is_on(root) || crate::operation_state(root).is_some() {
        return Err(StartError::Busy);
    }
    let changed = text(root, &["status", "--porcelain", "--untracked-files=no"])?;
    if !changed.is_empty() {
        return Err(StartError::Dirty);
    }
    // Both are commits before anything is begun, and never an option.
    let id = |name: &str| {
        let name = format!("{}^{{commit}}", name.trim());
        text(
            root,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                "--end-of-options",
                &name,
            ],
        )
    };
    let (bad, good) = (id(bad)?, id(good)?);
    if let Err(e) = git(root, &["bisect", "start", &bad, &good, "--"]) {
        // "Some good revs are not ancestors of the bad rev": nothing to do
        // with a search that was not begun.
        let _ = stop(root);
        return Err(e.into());
    }
    Ok(())
}

/// Say how the commit that is checked out did, and go to the next.
pub fn mark(root: &Path, mark: Mark) -> Result<()> {
    let (bad, good) = terms(root);
    let word = match mark {
        Mark::Good => good.as_str(),
        Mark::Bad => bad.as_str(),
        Mark::Skip => "skip",
    };
    match git(root, &["bisect", word]) {
        Ok(_) => Ok(()),
        // It ends with an error when only skipped commits are left; that is
        // an answer too.
        Err(e) => match state(root) {
            Ok(Some(b)) if b.is_over() => Ok(()),
            _ => Err(e),
        },
    }
}

/// End the search and check out what was checked out before it.
pub fn stop(root: &Path) -> Result<()> {
    git(root, &["bisect", "reset"]).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Eleven commits on `main`, `c0` to `c10`; from `c6` on the file says
    /// `broken`.
    fn history() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let run = |args: &[&str]| git(root, args).unwrap();
        run(&["init", "-q", "--initial-branch=main"]);
        run(&["config", "user.name", "Ada"]);
        run(&["config", "user.email", "ada@example.com"]);
        run(&["config", "commit.gpgsign", "false"]);
        for i in 0..=10 {
            let state = if i >= 6 { "broken" } else { "fine" };
            std::fs::write(root.join("app.txt"), format!("{i} {state}\n")).unwrap();
            run(&["add", "app.txt"]);
            run(&["commit", "-q", "-m", &format!("c{i}")]);
        }
        dir
    }

    fn step(root: &Path) -> Step {
        state(root).unwrap().expect("a search").step
    }

    fn broken(root: &Path) -> bool {
        std::fs::read_to_string(root.join("app.txt"))
            .unwrap()
            .contains("broken")
    }

    fn branch(root: &Path) -> String {
        text(root, &["rev-parse", "--abbrev-ref", "HEAD"]).unwrap()
    }

    #[test]
    fn the_first_bad_commit_is_found_and_stop_goes_back() {
        let dir = history();
        let root = dir.path();
        assert_eq!(state(root).unwrap(), None);
        start(root, "HEAD", "HEAD~10").unwrap();
        let mut last = usize::MAX;
        let found = loop {
            match step(root) {
                Step::Try { commit, left } => {
                    assert!(left < last, "{left} of {last}");
                    last = left;
                    assert_ne!(commit.subject, "c10");
                    let m = if broken(root) { Mark::Bad } else { Mark::Good };
                    mark(root, m).unwrap();
                }
                Step::Found(c) => break c,
                s => panic!("{s:?}"),
            }
        };
        assert_eq!(
            (found.subject.as_str(), found.author.as_str()),
            ("c6", "Ada")
        );
        assert_eq!(state(root).unwrap().unwrap().from, "main");
        assert!(matches!(
            start(root, "main", "main~2"),
            Err(StartError::Busy)
        ));
        stop(root).unwrap();
        assert_eq!(branch(root), "main");
        assert_eq!(state(root).unwrap(), None);
    }

    #[test]
    fn a_dirty_tree_and_a_wrong_name_begin_nothing() {
        let dir = history();
        let root = dir.path();
        for (bad, good) in [("HEAD", "no-such"), ("--help", "HEAD~3")] {
            assert!(matches!(start(root, bad, good), Err(StartError::Git(_))));
        }
        // The wrong way round.
        assert!(matches!(
            start(root, "HEAD~3", "HEAD"),
            Err(StartError::Git(_))
        ));
        assert!(!is_on(root));
        assert_eq!(branch(root), "main");
        // A file git does not know is in no one's way; a changed one is.
        std::fs::write(root.join("new.txt"), "x").unwrap();
        start(root, "HEAD", "HEAD~3").unwrap();
        stop(root).unwrap();
        std::fs::write(root.join("app.txt"), "mine").unwrap();
        assert!(matches!(
            start(root, "HEAD", "HEAD~3"),
            Err(StartError::Dirty)
        ));
        assert!(!is_on(root));
        let text = std::fs::read_to_string(root.join("app.txt")).unwrap();
        assert_eq!(text, "mine");
    }

    #[test]
    fn skipped_commits_and_other_words_are_understood() {
        let dir = history();
        let root = dir.path();
        // c4 is good, c7 is bad, and what is between them cannot be told.
        start(root, "HEAD~3", "HEAD~6").unwrap();
        mark(root, Mark::Skip).unwrap();
        mark(root, Mark::Skip).unwrap();
        match step(root) {
            Step::OneOf(list) => {
                let names: Vec<_> = list.iter().map(|c| c.subject.as_str()).collect();
                assert_eq!(names, ["c7", "c6", "c5"]);
            }
            s => panic!("{s:?}"),
        }
        stop(root).unwrap();
        // Begun on the command line, with words of its own.
        let words = ["bisect", "start", "--term-old=fast", "--term-new=slow"];
        git(root, &words).unwrap();
        assert_eq!(step(root), Step::Waiting);
        git(root, &["bisect", "slow", "HEAD"]).unwrap();
        git(root, &["bisect", "fast", "HEAD~2"]).unwrap();
        assert!(matches!(step(root), Step::Try { left: 2, .. }));
        mark(root, Mark::Good).unwrap();
        assert!(matches!(step(root), Step::Found(c) if c.subject == "c10"));
        stop(root).unwrap();
    }

    #[test]
    fn the_tries_left_are_counted() {
        assert_eq!([1, 2, 3, 4, 9, 17].map(tries), [0, 1, 2, 2, 4, 5]);
    }
}
