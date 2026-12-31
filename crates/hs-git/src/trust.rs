//! Commands a repository's own config names for git to run on its files:
//! `filter.<name>.clean`, `.smudge` and `.process` (BUG-0221).
//!
//! A repository received as a zip or opened from a share brings its
//! `.git/config` with it, and git runs these when it compares, stages or
//! checks out a file. Until the user has seen the commands and trusted
//! the repository, every git the app starts there has them turned off,
//! and the verbs that would write a file or the index without them are
//! refused (docs/06 §1).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

/// One command the repository's own config names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Named {
    /// `filter.crypt.clean`
    pub key: String,
    pub command: String,
}

type Stamp = Option<(SystemTime, u64)>;

#[derive(Default)]
struct State {
    /// What was read per repository, with its config file's stamp.
    read: HashMap<PathBuf, (Stamp, Arc<Vec<Named>>)>,
    /// A repository with the commands it was trusted with, as [`text`].
    allowed: HashSet<(PathBuf, String)>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    f(guard.get_or_insert_with(State::default))
}

/// The verbs that write a file or the index through a filter. With the
/// filters off they would write the wrong bytes - an encrypted file in
/// plain text - so they wait for the answer.
const WAITS: &[&str] = &[
    "add",
    "am",
    "apply",
    "bisect",
    "checkout",
    "cherry-pick",
    "commit",
    "merge",
    "pull",
    "rebase",
    "reset",
    "restore",
    "revert",
    "stash",
    "submodule",
    "switch",
    "worktree",
];

/// The verbs among [`WAITS`] that only read with one of these words
/// after them (`stash list`, `worktree list`).
const READS: &[(&str, &[&str])] = &[
    ("stash", &["list", "show"]),
    ("worktree", &["list"]),
    ("submodule", &["status"]),
    ("bisect", &["log", "terms"]),
];

/// The commands as one text: what a trust is given for, so a repository
/// whose commands change is asked about again.
pub fn text(commands: &[Named]) -> String {
    let mut lines: Vec<String> = commands
        .iter()
        .map(|c| format!("{}={}", c.key, c.command))
        .collect();
    lines.sort();
    lines.join("\n")
}

/// The config file of the repository at `root`, for its stamp. A linked
/// worktree's is its main repository's.
fn config_file(root: &Path) -> Option<PathBuf> {
    let dot = root.join(".git");
    if dot.is_dir() {
        return Some(dot.join("config"));
    }
    let dir = crate::git_dir(root)?;
    let common = std::fs::read_to_string(dir.join("commondir")).ok();
    Some(match common {
        Some(c) => dir.join(c.trim()).join("config"),
        None => dir.join("config"),
    })
}

fn stamp(root: &Path) -> Stamp {
    let meta = std::fs::metadata(config_file(root)?).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

/// Read the filter commands the repository's own config (and what it
/// includes) names. `git config` reads; it runs nothing.
fn read(root: &Path) -> Vec<Named> {
    let out = hs_core::paths::background_command("git")
        .arg("-C")
        .arg(root)
        .args([
            "config",
            "--show-scope",
            "--includes",
            "-z",
            "--get-regexp",
            r"^filter\..*\.(clean|smudge|process)$",
        ])
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .output();
    let Ok(out) = out else { return Vec::new() };
    // scope NUL key LF value NUL, per entry.
    let text = String::from_utf8_lossy(&out.stdout);
    let mut parts = text.split('\0');
    let mut found = Vec::new();
    while let (Some(scope), Some(entry)) = (parts.next(), parts.next()) {
        if scope != "local" && scope != "worktree" {
            continue;
        }
        let (key, command) = entry.split_once('\n').unwrap_or((entry, ""));
        if command.trim().is_empty() {
            continue;
        }
        found.push(Named {
            key: key.to_string(),
            command: command.to_string(),
        });
    }
    found
}

/// The filter commands of the repository at `root`, read again only when
/// its config file changed.
pub fn commands(root: &Path) -> Arc<Vec<Named>> {
    let now = stamp(root);
    if now.is_some()
        && let Some(hit) = with(|s| {
            s.read
                .get(root)
                .filter(|(at, _)| *at == now)
                .map(|(_, c)| c.clone())
        })
    {
        return hit;
    }
    let found = Arc::new(read(root));
    with(|s| {
        s.read.insert(root.to_path_buf(), (now, found.clone()));
    });
    found
}

/// The commands still waiting for an answer: empty for a repository that
/// names none, or that was trusted with exactly these.
pub fn pending(root: &Path) -> Arc<Vec<Named>> {
    let found = commands(root);
    if found.is_empty() {
        return found;
    }
    let key = (root.to_path_buf(), text(&found));
    if with(|s| s.allowed.contains(&key)) {
        Arc::new(Vec::new())
    } else {
        found
    }
}

/// Trust the repository at `root` with the commands in `commands`
/// ([`text`]).
pub fn allow(root: &Path, commands: &str) {
    with(|s| {
        s.allowed.insert((root.to_path_buf(), commands.to_string()));
    });
}

/// Replace what is trusted, from the settings.
pub fn set_allowed(list: impl IntoIterator<Item = (PathBuf, String)>) {
    with(|s| s.allowed = list.into_iter().collect());
}

/// Trust the repository at `root` with `commands`, and keep the answer
/// in the settings.
pub fn keep(
    s: &hs_core::Services,
    root: &Path,
    commands: &[Named],
) -> hs_core::storage::Result<()> {
    let commands = text(commands);
    allow(root, &commands);
    let path = root.to_string_lossy().to_string();
    {
        let mut st = s.settings.write();
        st.git.trusted_repos.retain(|r| r.path != path);
        st.git
            .trusted_repos
            .push(hs_core::settings::TrustedRepo { path, commands });
    }
    s.save_settings()
}

/// Take what is trusted from the settings: at start, and when they change.
pub fn load(settings: &hs_core::settings::Settings) {
    set_allowed(
        settings
            .git
            .trusted_repos
            .iter()
            .map(|r| (PathBuf::from(&r.path), r.commands.clone())),
    );
}

/// The `-c` values that turn the waiting commands off for one git.
pub(crate) fn off(root: &Path) -> Vec<String> {
    let found = pending(root);
    let mut names: Vec<&str> = found
        .iter()
        .filter_map(|c| c.key.strip_prefix("filter."))
        .filter_map(|rest| rest.rsplit_once('.'))
        .map(|(name, _)| name)
        .collect();
    names.sort_unstable();
    names.dedup();
    let mut args = Vec::with_capacity(names.len() * 4);
    for name in names {
        for (what, value) in [
            ("clean", ""),
            ("smudge", ""),
            ("process", ""),
            ("required", "false"),
        ] {
            args.push(format!("filter.{name}.{what}={value}"));
        }
    }
    args
}

/// Whether `args` is a verb that waits for the answer in this repository.
pub(crate) fn waits(root: &Path, args: &[&str]) -> bool {
    let Some(verb) = args.first() else {
        return false;
    };
    let reads = READS
        .iter()
        .any(|(v, subs)| v == verb && args.get(1).is_some_and(|sub| subs.contains(sub)));
    WAITS.contains(verb) && !reads && !pending(root).is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        std::fs::create_dir(&root).unwrap();
        for args in [
            &["init", "-q", "--initial-branch=main"][..],
            &["config", "user.name", "Ada"],
            &["config", "user.email", "ada@example.com"],
            &["config", "commit.gpgsign", "false"],
        ] {
            crate::git(&root, args).unwrap();
        }
        (dir, root)
    }

    /// A filter that leaves a file behind when it runs, and passes the
    /// text through in capitals.
    fn add_filter(root: &Path, mark: &Path) -> String {
        let mark = mark.to_string_lossy().replace('\\', "/");
        let command = format!("sh -c 'echo ran >> \"{mark}\"; tr a-z A-Z'");
        crate::git(root, &["config", "filter.loud.clean", &command]).unwrap();
        std::fs::write(root.join(".gitattributes"), "*.txt filter=loud\n").unwrap();
        std::fs::write(root.join("a.txt"), "hello\n").unwrap();
        command
    }

    /// An untrusted repository's filter does not run on a read, and the
    /// verbs that would write without it are refused; trusted, it runs.
    #[test]
    fn a_repositorys_own_filter_waits_for_trust() {
        let (dir, root) = repo();
        let mark = dir.path().join("ran");
        let command = add_filter(&root, &mark);

        let found = pending(&root);
        assert_eq!(
            *found,
            [Named {
                key: "filter.loud.clean".into(),
                command: command.clone()
            }]
        );
        // Reads work, and nothing ran.
        let st = crate::status(&root).unwrap();
        assert!(st.files.iter().any(|f| f.path == "a.txt"), "{st:?}");
        crate::git(&root, &["diff"]).unwrap();
        assert!(!mark.exists(), "the filter ran before it was trusted");
        // Staging would store the file without its filter: refused.
        let err = crate::git(&root, &["add", "a.txt"]).unwrap_err();
        assert!(matches!(err, crate::GitError::Untrusted), "{err}");
        assert!(!mark.exists());
        // A list is only read.
        crate::git(&root, &["stash", "list"]).unwrap();
        assert!(waits(&root, &["stash", "push"]));

        allow(&root, &text(&found));
        assert!(pending(&root).is_empty());
        crate::git(&root, &["add", "a.txt"]).unwrap();
        assert!(mark.exists(), "a trusted repository's filter runs");
        let stored = crate::git(&root, &["show", ":a.txt"]).unwrap();
        assert_eq!(String::from_utf8_lossy(&stored), "HELLO\n");

        // Another command is another question.
        crate::git(&root, &["config", "filter.loud.smudge", "cat"]).unwrap();
        assert_eq!(pending(&root).len(), 2);
    }

    /// A repository with no command of its own is never asked about.
    #[test]
    fn a_plain_repository_has_nothing_pending() {
        let (_dir, root) = repo();
        assert!(pending(&root).is_empty());
        assert!(off(&root).is_empty());
        assert!(!waits(&root, &["add", "."]));
    }
}
