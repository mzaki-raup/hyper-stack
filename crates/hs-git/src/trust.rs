//! Commands a repository brings with it for git to run: its own config's
//! filters, ssh command, credential helpers, signing programs, merge and
//! diff drivers, and the scripts in its hooks folder (BUG-0221, BUG-0232).
//!
//! A repository received as a zip or opened from a share brings its
//! `.git` folder along, and git runs these when it compares, stages,
//! commits, merges or talks to a remote. Until the user has seen them and
//! trusted the repository, every git the app starts there has the filters
//! and hooks turned off, and only the verbs that read are run
//! (docs/06 §1).

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

/// One command the repository names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Named {
    /// `filter.crypt.clean`, or `hook pre-commit`.
    pub key: String,
    /// The command; for a hook, its size and a mark of its text.
    pub command: String,
}

type Stamp = Option<(SystemTime, u64)>;

struct Read {
    config: Stamp,
    /// Where its hooks are, and a mark of what is there.
    hooks_dir: Option<PathBuf>,
    hooks: u64,
    found: Arc<Vec<Named>>,
}

#[derive(Default)]
struct State {
    /// What was read per repository.
    read: HashMap<PathBuf, Read>,
    /// A repository with the commands it was trusted with, as [`text`].
    allowed: HashSet<(PathBuf, String)>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    f(guard.get_or_insert_with(State::default))
}

/// The config keys that name a command, as `git config --get-regexp`
/// matches them (section and variable in lower case).
const KEYS: &str = concat!(
    r"^(filter\..*\.(clean|smudge|process)",
    r"|core\.(sshcommand|hookspath|editor|askpass|gitproxy)",
    r"|sequence\.editor",
    r"|credential\.(.*\.)?helper",
    r"|gpg\.(.*\.)?program",
    r"|merge\..*\.driver",
    r"|mergetool\..*\.cmd",
    r"|diff\.external",
    r"|diff\..*\.(command|textconv)",
    r"|remote\..*\.(uploadpack|receivepack|vcs)",
    r"|submodule\..*\.update)$",
);

/// The verbs that only read. In a repository that waits for an answer
/// nothing else is run: a write would go without its filter or its hook,
/// and a fetch, a push, a signed commit or a merge would run the ssh
/// command, the helper, the signing program or the driver it names.
const READS: &[&str] = &[
    "blame",
    "branch",
    "cat-file",
    "check-ref-format",
    "config",
    "describe",
    "diff",
    "diff-tree",
    "for-each-ref",
    "log",
    "ls-files",
    "ls-tree",
    "merge-base",
    "rev-list",
    "rev-parse",
    "show",
    "show-ref",
    "status",
];

/// Verbs that read with one of these words after them, and write or
/// reach a remote otherwise.
const READS_WITH: &[(&str, &[&str])] = &[
    ("stash", &["list", "show"]),
    ("worktree", &["list"]),
    ("submodule", &["status"]),
    ("bisect", &["log", "terms"]),
    ("tag", &["-l", "--list"]),
    ("remote", &["-v", "get-url"]),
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

/// The folder of the repository's own files at `root`: `.git`, or a
/// linked worktree's main repository's.
fn common_dir(root: &Path) -> Option<PathBuf> {
    let dot = root.join(".git");
    if dot.is_dir() {
        return Some(dot);
    }
    let dir = crate::git_dir(root)?;
    Some(match std::fs::read_to_string(dir.join("commondir")) {
        Ok(c) => dir.join(c.trim()),
        Err(_) => dir,
    })
}

fn stamp(root: &Path) -> Stamp {
    let meta = std::fs::metadata(common_dir(root)?.join("config")).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

/// The scripts git would run from `dir`: every file but the samples.
fn hook_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_none_or(|x| x != "sample") && p.is_file())
        .collect();
    files.sort();
    files
}

/// A mark of the hooks in `dir`, from their names, sizes and times: it
/// changes when one is added, removed or written.
fn hooks_stamp(dir: Option<&Path>) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for file in dir.map(hook_files).unwrap_or_default() {
        file.file_name().hash(&mut h);
        if let Ok(meta) = std::fs::metadata(&file) {
            meta.len().hash(&mut h);
            meta.modified().ok().hash(&mut h);
        }
    }
    h.finish()
}

/// The most of one hook that is read for its mark.
const HOOK_MAX: u64 = 1024 * 1024;

fn hooks(dir: &Path) -> Vec<Named> {
    hook_files(dir)
        .into_iter()
        .map(|file| {
            use std::io::Read as _;
            let mut bytes = Vec::new();
            if let Ok(f) = std::fs::File::open(&file) {
                let _ = f.take(HOOK_MAX).read_to_end(&mut bytes);
            }
            let mut h = std::collections::hash_map::DefaultHasher::new();
            bytes.hash(&mut h);
            let name = file
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            Named {
                key: format!("hook {name}"),
                command: format!("script, {} bytes, {:016x}", bytes.len(), h.finish()),
            }
        })
        .collect()
}

/// Read the commands the repository's own config (and what it includes)
/// names, and where its hooks are. `git config` reads; it runs nothing.
fn read_config(root: &Path) -> (Vec<Named>, Option<PathBuf>) {
    let out = hs_core::paths::background_command("git")
        .arg("-C")
        .arg(root)
        .args([
            "config",
            "--show-scope",
            "--includes",
            "-z",
            "--get-regexp",
            KEYS,
        ])
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .output();
    let mut hooks_dir = common_dir(root).map(|d| d.join("hooks"));
    let Ok(out) = out else {
        return (Vec::new(), hooks_dir);
    };
    // scope NUL key LF value NUL, per entry.
    let text = String::from_utf8_lossy(&out.stdout);
    let mut parts = text.split('\0');
    let mut found = Vec::new();
    while let (Some(scope), Some(entry)) = (parts.next(), parts.next()) {
        let (key, command) = entry.split_once('\n').unwrap_or((entry, ""));
        if key == "core.hookspath" && !command.trim().is_empty() {
            // Whoever set it, that is where git looks; the last one wins.
            hooks_dir = Some(root.join(command.trim()));
        }
        if scope != "local" && scope != "worktree" {
            continue;
        }
        if command.trim().is_empty() {
            continue;
        }
        found.push(Named {
            key: key.to_string(),
            command: command.to_string(),
        });
    }
    (found, hooks_dir)
}

/// The commands of the repository at `root`, read again only when its
/// config file or its hooks changed.
pub fn commands(root: &Path) -> Arc<Vec<Named>> {
    let now = stamp(root);
    if now.is_some()
        && let Some(hit) = with(|s| {
            s.read
                .get(root)
                .filter(|r| r.config == now && r.hooks == hooks_stamp(r.hooks_dir.as_deref()))
                .map(|r| r.found.clone())
        })
    {
        return hit;
    }
    let (mut found, hooks_dir) = read_config(root);
    let mark = hooks_stamp(hooks_dir.as_deref());
    if let Some(dir) = &hooks_dir {
        found.extend(hooks(dir));
    }
    let found = Arc::new(found);
    with(|s| {
        s.read.insert(
            root.to_path_buf(),
            Read {
                config: now,
                hooks_dir,
                hooks: mark,
                found: found.clone(),
            },
        );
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

/// The `-c` values that turn the waiting commands off for one git: each
/// filter by name, every hook, and a signature check on `log`.
pub(crate) fn off(root: &Path) -> Vec<String> {
    let found = pending(root);
    if found.is_empty() {
        return Vec::new();
    }
    let mut names: Vec<&str> = found
        .iter()
        .filter_map(|c| c.key.strip_prefix("filter."))
        .filter_map(|rest| rest.rsplit_once('.'))
        .map(|(name, _)| name)
        .collect();
    names.sort_unstable();
    names.dedup();
    let mut args = Vec::with_capacity(names.len() * 4 + 2);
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
    // A folder that is not there: no hook is found.
    args.push("core.hooksPath=/dev/null".to_string());
    args.push("log.showSignature=false".to_string());
    args
}

/// The verb of a git command line, past the options before it, with what
/// follows it.
fn verb<'a>(args: &'a [&'a str]) -> Option<(&'a str, &'a [&'a str])> {
    let mut i = 0;
    while i < args.len() {
        match args[i] {
            "-c" => i += 2,
            a if a.starts_with('-') => i += 1,
            _ => return Some((args[i], &args[i + 1..])),
        }
    }
    None
}

/// Whether `args` must wait for the answer in this repository: anything
/// but a read, and a `diff` that could run an external diff.
pub(crate) fn waits(root: &Path, args: &[&str]) -> bool {
    let Some((verb, rest)) = verb(args) else {
        return false;
    };
    let reads = match verb {
        "diff" => rest.contains(&"--no-ext-diff"),
        v if READS.contains(&v) => true,
        v => READS_WITH
            .iter()
            .any(|(w, subs)| *w == v && rest.first().is_some_and(|sub| subs.contains(sub))),
    };
    !reads && !pending(root).is_empty()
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
        crate::git(&root, &["diff", "--no-ext-diff"]).unwrap();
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

    /// A hook, an ssh command and a credential helper are asked about
    /// too; before the answer the hook does not run and a commit and a
    /// fetch wait, and after it the hook runs (BUG-0232).
    #[test]
    fn a_repositorys_hooks_and_commands_wait_for_trust() {
        let (dir, root) = repo();
        let mark = dir
            .path()
            .join("hooked")
            .to_string_lossy()
            .replace('\\', "/");
        let hook = root
            .join(".git")
            .join("hooks")
            .join("reference-transaction");
        std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
        std::fs::write(&hook, format!("#!/bin/sh\necho ran >> \"{mark}\"\n")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        crate::git(&root, &["config", "core.sshCommand", "ssh -i key"]).unwrap();
        crate::git(&root, &["config", "credential.helper", "store"]).unwrap();
        std::fs::write(root.join("a.txt"), "hello\n").unwrap();

        let found = pending(&root);
        let keys: Vec<&str> = found.iter().map(|c| c.key.as_str()).collect();
        assert_eq!(
            keys,
            [
                "core.sshcommand",
                "credential.helper",
                "hook reference-transaction"
            ]
        );
        // Reads work; a branch moves a ref, and the hook stays quiet.
        crate::status(&root).unwrap();
        crate::git(&root, &["branch", "--list"]).unwrap();
        assert!(
            !Path::new(&mark).exists(),
            "the hook ran before it was trusted"
        );
        for args in [
            &["add", "a.txt"][..],
            &["commit", "-m", "one"],
            &["fetch", "--all"],
            &["push"],
            &["-c", "tag.gpgSign=false", "tag", "v1"],
            &["--literal-pathspecs", "rm", "-f", "--", "a.txt"],
            &["diff"],
            &["remote", "update"],
        ] {
            let err = crate::git(&root, args).unwrap_err();
            assert!(matches!(err, crate::GitError::Untrusted), "{args:?}: {err}");
        }
        assert!(!Path::new(&mark).exists());

        allow(&root, &text(&found));
        crate::git(&root, &["add", "a.txt"]).unwrap();
        crate::git(&root, &["commit", "-q", "-m", "one"]).unwrap();
        assert!(
            Path::new(&mark).exists(),
            "a trusted repository's hook runs"
        );

        // A hook that is written again is another question.
        std::fs::write(&hook, "#!/bin/sh\necho other\n").unwrap();
        assert!(!pending(&root).is_empty());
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
