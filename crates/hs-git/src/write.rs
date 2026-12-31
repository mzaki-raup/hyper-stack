//! The write side of Git (docs/tools/git.md §5, §8, §10): stage, unstage,
//! discard, commit, stash, branches, and the network operations. Every
//! call runs the user's own `git`, so hooks, signing, credential helpers
//! and config all apply exactly as they do on the command line - and
//! every call blocks while `git` runs, so it belongs on the blocking pool,
//! never on the UI thread (ADR-013).
//!
//! Nothing here asks a question or forces anything: the guards that make
//! a destructive operation confirm, or refuse it on a protected remote,
//! live in the tool, because that is where the user is.

use std::path::Path;

use crate::{Result, git};

/// `git` with the paths after `--` taken as names, not patterns: without
/// it, `[id].tsx` also means `i.tsx` and `d.tsx` (BUG-0201). Set for these
/// commands only, because the hooks of a commit would inherit it.
fn git_literal(root: &Path, args: &[&str]) -> Result<Vec<u8>> {
    crate::git_with_env(root, args, &[("GIT_LITERAL_PATHSPECS", "1")])
}

/// Add `paths` to the index (`git add --`). An empty list is a no-op.
pub fn stage(root: &Path, paths: &[&str]) -> Result<()> {
    if paths.is_empty() {
        return Ok(());
    }
    let mut args = vec!["add", "--"];
    args.extend(paths);
    git_literal(root, &args).map(|_| ())
}

/// Stage everything, including new files (`git add -A`).
pub fn stage_all(root: &Path) -> Result<()> {
    git(root, &["add", "-A"]).map(|_| ())
}

/// Take `paths` out of the index, keeping the work tree as it is.
/// `git reset -- <paths>` rather than `restore --staged`: the latter
/// resolves HEAD and fails before the first commit, where `reset` treats
/// the unborn branch as an empty tree.
pub fn unstage(root: &Path, paths: &[&str]) -> Result<()> {
    if paths.is_empty() {
        return Ok(());
    }
    let mut args = vec!["reset", "-q", "--"];
    args.extend(paths);
    git_literal(root, &args).map(|_| ())
}

pub fn unstage_all(root: &Path) -> Result<()> {
    git(root, &["reset", "-q"]).map(|_| ())
}

/// Throw away the work-tree changes of tracked `paths`, so they match the
/// index again. Untracked files are not touched: see [`remove_untracked`].
pub fn discard(root: &Path, paths: &[&str]) -> Result<()> {
    if paths.is_empty() {
        return Ok(());
    }
    let mut args = vec!["restore", "--worktree", "--"];
    args.extend(paths);
    git_literal(root, &args).map(|_| ())
}

/// Delete untracked `paths` (`git clean -f --`), which is the only way an
/// untracked file is "discarded".
pub fn remove_untracked(root: &Path, paths: &[&str]) -> Result<()> {
    if paths.is_empty() {
        return Ok(());
    }
    let mut args = vec!["clean", "-f", "--"];
    args.extend(paths);
    git_literal(root, &args).map(|_| ())
}

/// What a commit is made of, beyond the staged changes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommitOptions {
    /// Replace the last commit instead of adding one.
    pub amend: bool,
    /// Add a `Signed-off-by` trailer.
    pub signoff: bool,
}

/// Commit the index with `message`. The user's `commit.gpgsign`, hooks and
/// template apply as on the command line; a signing prompt that cannot be
/// shown fails rather than hangs (`GIT_TERMINAL_PROMPT=0`).
pub fn commit(root: &Path, message: &str, opts: &CommitOptions) -> Result<()> {
    let mut args = vec!["commit", "-q", "-m", message];
    if opts.amend {
        args.push("--amend");
    }
    if opts.signoff {
        args.push("--signoff");
    }
    git(root, &args).map(|_| ())
}

/// One stash entry as `git stash list` shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stash {
    /// `stash@{0}`
    pub id: String,
    pub message: String,
}

pub fn stash_list(root: &Path) -> Result<Vec<Stash>> {
    let out = git(root, &["stash", "list", "--format=%gd%x00%gs"])?;
    Ok(parse_stash_list(&String::from_utf8_lossy(&out)))
}

pub fn parse_stash_list(text: &str) -> Vec<Stash> {
    text.lines()
        .filter_map(|l| {
            let (id, message) = l.split_once('\0')?;
            Some(Stash {
                id: id.trim().to_string(),
                message: message.trim().to_string(),
            })
        })
        .collect()
}

/// Stash the work tree and index (`-u` takes untracked files too).
pub fn stash_push(root: &Path, message: &str, untracked: bool) -> Result<()> {
    let mut args = vec!["stash", "push", "-q"];
    if untracked {
        args.push("-u");
    }
    if !message.is_empty() {
        args.push("-m");
        args.push(message);
    }
    git(root, &args).map(|_| ())
}

pub fn stash_apply(root: &Path, id: &str) -> Result<()> {
    git(root, &["stash", "apply", "-q", id]).map(|_| ())
}

pub fn stash_pop(root: &Path, id: &str) -> Result<()> {
    git(root, &["stash", "pop", "-q", id]).map(|_| ())
}

pub fn stash_drop(root: &Path, id: &str) -> Result<()> {
    git(root, &["stash", "drop", "-q", id]).map(|_| ())
}

/// Switch to an existing branch.
pub fn checkout(root: &Path, branch: &str) -> Result<()> {
    git(root, &["switch", "-q", branch]).map(|_| ())
}

/// Whether git takes `name` as the name of a branch. A shorthand for
/// another one (`@{-1}`) is none.
pub fn valid_branch_name(root: &Path, name: &str) -> Result<()> {
    let out = git(root, &["check-ref-format", "--branch", name])?;
    if String::from_utf8_lossy(&out).trim() == name {
        return Ok(());
    }
    Err(crate::GitError::Failed {
        command: "check-ref-format".into(),
        message: format!("{name} is not a branch name"),
    })
}

/// Create `name` at HEAD (or at `from`) and switch to it.
pub fn create_branch(root: &Path, name: &str, from: Option<&str>) -> Result<()> {
    let mut args = vec!["switch", "-q", "-c", name];
    if let Some(f) = from {
        args.push(f);
    }
    git(root, &args).map(|_| ())
}

/// Rename a local branch without switching to it. Git refuses to rename the
/// branch currently checked out in another worktree.
pub fn rename_branch(root: &Path, old: &str, new: &str) -> Result<()> {
    git(root, &["branch", "-m", old, new]).map(|_| ())
}

/// Set the current branch's upstream (tracking) branch.
pub fn set_upstream(root: &Path, remote: &str, branch: &str) -> Result<()> {
    git(
        root,
        &["branch", "--set-upstream-to", &format!("{remote}/{branch}")],
    )
    .map(|_| ())
}

/// Delete a local branch. `force` is `-D`, which drops unmerged work; the
/// caller asks first (docs/tools/git.md §10).
pub fn delete_branch(root: &Path, name: &str, force: bool) -> Result<()> {
    git(root, &["branch", if force { "-D" } else { "-d" }, name]).map(|_| ())
}

/// A remote and where it pushes to, for the protected-remote guard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Remote {
    pub name: String,
    pub url: String,
}

pub fn remotes(root: &Path) -> Result<Vec<Remote>> {
    let out = git(root, &["remote", "-v"])?;
    Ok(parse_remotes(&String::from_utf8_lossy(&out)))
}

/// List local tags by their short names, in refname order.
pub fn tags(root: &Path) -> Result<Vec<String>> {
    let out = git(root, &["tag", "--list", "--sort=refname"])?;
    Ok(String::from_utf8_lossy(&out)
        .lines()
        .map(str::to_string)
        .collect())
}

pub fn add_remote(root: &Path, name: &str, url: &str) -> Result<()> {
    git(root, &["remote", "add", name, url]).map(|_| ())
}

pub fn set_remote_url(root: &Path, name: &str, url: &str) -> Result<()> {
    git(root, &["remote", "set-url", name, url]).map(|_| ())
}

pub fn remove_remote(root: &Path, name: &str) -> Result<()> {
    git(root, &["remote", "remove", name]).map(|_| ())
}

/// Create a tag. An empty `message` makes a lightweight tag; otherwise an
/// annotated one. `tag.gpgSign` is forced off for this command: the app
/// cannot answer a pinentry prompt, and a signed tag would hang the
/// blocking task. A user who wants signed tags can run `git tag -s` in a
/// terminal.
pub fn create_tag(root: &Path, name: &str, target: Option<&str>, message: &str) -> Result<()> {
    let mut args = vec!["-c", "tag.gpgSign=false", "tag"];
    if !message.trim().is_empty() {
        args.push("-a");
        args.push("-m");
        args.push(message);
    }
    args.push(name);
    if let Some(target) = target {
        args.push(target);
    }
    git(root, &args).map(|_| ())
}

pub fn delete_tag(root: &Path, name: &str) -> Result<()> {
    git(root, &["tag", "-d", name]).map(|_| ())
}

pub fn push_tag(root: &Path, remote: &str, tag: &str) -> Result<String> {
    git(root, &["push", remote, tag]).map(|out| String::from_utf8_lossy(&out).to_string())
}

/// Merge a branch or ref into the current branch. Git may return an error
/// when conflicts are found; operation state and the index remain for the
/// user to resolve or abort.
pub fn merge(root: &Path, source: &str, no_commit: bool, squash: bool) -> Result<String> {
    let mut args = vec!["merge"];
    if no_commit {
        args.push("--no-commit");
    }
    if squash {
        args.push("--squash");
    }
    args.push(source);
    git(root, &args).map(|out| String::from_utf8_lossy(&out).to_string())
}

/// [`merge`] with every switch the Git activity's panel offers:
/// `--no-ff` keeps a merge commit even for a fast-forward (what git-flow
/// does when finishing a branch), the rest as in [`merge`].
pub fn merge_with(
    root: &Path,
    source: &str,
    no_ff: bool,
    no_commit: bool,
    squash: bool,
) -> Result<String> {
    let mut args = vec!["merge"];
    if no_ff {
        args.push("--no-ff");
    }
    if no_commit {
        args.push("--no-commit");
    }
    if squash {
        args.push("--squash");
    }
    args.push(source);
    git(root, &args).map(|o| String::from_utf8_lossy(&o).to_string())
}

/// Fetch one remote (`--prune` drops the remote-tracking branches it no
/// longer has).
pub fn fetch_remote(root: &Path, remote: &str, prune: bool) -> Result<String> {
    let mut args = vec!["fetch", remote];
    if prune {
        args.push("--prune");
    }
    git(root, &args).map(|o| String::from_utf8_lossy(&o).to_string())
}

/// Delete a branch on a remote (`push <remote> --delete <branch>`).
pub fn delete_remote_branch(root: &Path, remote: &str, branch: &str) -> Result<String> {
    git(root, &["push", remote, "--delete", branch])
        .map(|o| String::from_utf8_lossy(&o).to_string())
}

/// Push one branch to a remote, optionally setting it as the upstream.
pub fn push_branch(root: &Path, remote: &str, branch: &str, set_upstream: bool) -> Result<String> {
    let mut args = vec!["push"];
    if set_upstream {
        args.push("-u");
    }
    args.push(remote);
    args.push(branch);
    git(root, &args).map(|o| String::from_utf8_lossy(&o).to_string())
}

/// The environment that makes git read its credentials from `file` - a
/// two-line `username=…` / `password=…` text the caller writes for the
/// duration of one command and deletes after (docs/tools/git-activity.md
/// §2.2). Git runs the helper through its shell, so the file is read by
/// `cat` and the token never appears on a command line or in a config.
///
/// Git asks its helpers in the order it read them, and the environment is
/// read last: the helper alone would come after the machine's own (Git
/// for Windows sets `manager`), which then answers with whatever it has
/// stored, or opens a sign-in window for a host it does not know. An
/// empty value first clears the list, so the saved credential is the only
/// helper asked for this one command (BUG-0103).
pub fn credential_env(file: &Path) -> Vec<(String, String)> {
    let path = file.display().to_string().replace('\\', "/");
    vec![
        ("GIT_CONFIG_COUNT".into(), "2".into()),
        ("GIT_CONFIG_KEY_0".into(), "credential.helper".into()),
        ("GIT_CONFIG_VALUE_0".into(), String::new()),
        ("GIT_CONFIG_KEY_1".into(), "credential.helper".into()),
        (
            "GIT_CONFIG_VALUE_1".into(),
            format!("!f() {{ cat \"{path}\"; }}; f"),
        ),
        ("GIT_TERMINAL_PROMPT".into(), "0".into()),
    ]
}

/// The scheme, host and port of an `http(s)` address, or `None` for any
/// other (an SSH remote needs no token).
fn http_origin(url: &str) -> Option<String> {
    let (scheme, rest) = url.trim().split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = authority.rsplit('@').next()?;
    (matches!(scheme.as_str(), "http" | "https") && !host.is_empty())
        .then(|| format!("{scheme}://{host}"))
}

/// [`credential_env`] for the server at `address` alone: git asks the
/// helper only for a sign-in there, so a second remote, a submodule or an
/// LFS server elsewhere never gets the token (BUG-0200). An address that is
/// not `http(s)` has no helper at all.
pub fn scoped_credential_env(env: &[(String, String)], address: &str) -> Vec<(String, String)> {
    let mut env = env.to_vec();
    let origin = http_origin(address);
    for (key, value) in &mut env {
        match (key.as_str(), &origin) {
            ("GIT_CONFIG_KEY_1", Some(at)) => *value = format!("credential.{at}.helper"),
            ("GIT_CONFIG_COUNT", None) => *value = "1".into(),
            _ => {}
        }
    }
    env
}

fn borrowed(env: &[(String, String)]) -> Vec<(&str, &str)> {
    env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect()
}

/// `git fetch --all --prune` with `env` (see [`credential_env`]).
pub fn fetch_env(root: &Path, env: &[(String, String)]) -> Result<String> {
    crate::git_with_env(root, &["fetch", "--all", "--prune"], &borrowed(env))
        .map(|o| String::from_utf8_lossy(&o).to_string())
}

/// Fetch one refspec from `remote` with `env`: a branch into its
/// remote-tracking branch, or a pull request's head - which the host
/// keeps under a ref of its own - into a local branch. Nothing else is
/// fetched and nothing is pruned. A refspec without a leading `+` is
/// refused by git when it would not be a fast-forward, so a local branch
/// with commits of its own is never overwritten.
pub fn fetch_ref_env(
    root: &Path,
    remote: &str,
    refspec: &str,
    env: &[(String, String)],
) -> Result<String> {
    crate::git_with_env(root, &["fetch", remote, refspec], &borrowed(env))
        .map(|o| String::from_utf8_lossy(&o).to_string())
}

/// [`pull`] with `env`.
pub fn pull_env(root: &Path, rebase: bool, env: &[(String, String)]) -> Result<String> {
    let args: &[&str] = if rebase {
        &["pull", "--rebase"]
    } else {
        &["pull"]
    };
    crate::git_with_env(root, args, &borrowed(env)).map(|o| String::from_utf8_lossy(&o).to_string())
}

/// [`push`] with `env`.
pub fn push_env(root: &Path, opts: &PushOptions, env: &[(String, String)]) -> Result<String> {
    let mut args: Vec<&str> = vec!["push"];
    if opts.force_with_lease {
        args.push("--force-with-lease");
    }
    if let Some((remote, branch)) = &opts.set_upstream {
        args.push("-u");
        args.push(remote);
        args.push(branch);
    }
    crate::git_with_env(root, &args, &borrowed(env))
        .map(|o| String::from_utf8_lossy(&o).to_string())
}

/// `git clone url dest`, streaming git's progress lines to `on_line`
/// (they arrive on stderr, one `\r`-separated step at a time), with
/// `env` for the credentials and `cancel` polled between reads. The
/// destination's parent is created; the destination itself must not
/// exist yet, as git requires. `depth` makes it a shallow clone
/// (`--depth N`).
pub fn clone(
    url: &str,
    dest: &Path,
    depth: Option<u32>,
    env: &[(String, String)],
    cancel: &dyn Fn() -> bool,
    on_line: &mut dyn FnMut(&str),
) -> Result<()> {
    use std::io::Read as _;
    use std::process::Stdio;
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(|e| crate::GitError::Failed {
            command: "clone".into(),
            message: e.to_string(),
        })?;
    }
    let mut cmd = hs_core::paths::background_command("git");
    cmd.args(["clone", "--progress"]);
    if let Some(d) = depth {
        cmd.arg(format!("--depth={d}"));
    }
    cmd.arg(url)
        .arg(dest)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    for (k, v) in env {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            crate::GitError::NotInstalled
        } else {
            crate::GitError::Failed {
                command: "clone".into(),
                message: e.to_string(),
            }
        }
    })?;
    let mut stderr = child.stderr.take();
    let mut collected = String::new();
    if let Some(err) = stderr.as_mut() {
        let mut buf = [0u8; 512];
        let mut line = String::new();
        loop {
            if cancel() {
                let _ = child.kill();
                let _ = child.wait();
                return Err(crate::GitError::Failed {
                    command: "clone".into(),
                    message: "cancelled".into(),
                });
            }
            let n = match err.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(_) => break,
            };
            for ch in String::from_utf8_lossy(&buf[..n]).chars() {
                if ch == '\r' || ch == '\n' {
                    if !line.trim().is_empty() {
                        on_line(line.trim());
                        collected.push_str(line.trim());
                        collected.push('\n');
                    }
                    line.clear();
                } else {
                    line.push(ch);
                }
            }
        }
        if !line.trim().is_empty() {
            on_line(line.trim());
            collected.push_str(line.trim());
        }
    }
    let status = child.wait().map_err(|e| crate::GitError::Failed {
        command: "clone".into(),
        message: e.to_string(),
    })?;
    if status.success() {
        Ok(())
    } else {
        // The last lines of stderr are the reason.
        let tail: Vec<&str> = collected.lines().rev().take(3).collect();
        let mut tail: Vec<&str> = tail.into_iter().rev().collect();
        tail.retain(|l| !l.starts_with("Receiving") && !l.starts_with("Resolving"));
        Err(crate::GitError::Failed {
            command: "clone".into(),
            message: if tail.is_empty() {
                format!("exit status {status}")
            } else {
                tail.join(" ")
            },
        })
    }
}

/// The two lines git's credential helper answers with, for
/// [`credential_env`]'s file.
pub fn credential_file_text(username: &str, token: &str) -> String {
    format!("username={username}\npassword={token}\n")
}

pub fn merge_continue(root: &Path) -> Result<String> {
    git(root, &["-c", "core.editor=true", "merge", "--continue"])
        .map(|out| String::from_utf8_lossy(&out).to_string())
}

pub fn merge_abort(root: &Path) -> Result<String> {
    git(root, &["merge", "--abort"]).map(|out| String::from_utf8_lossy(&out).to_string())
}

pub fn rebase(root: &Path, onto: &str) -> Result<String> {
    git(root, &["rebase", onto]).map(|out| String::from_utf8_lossy(&out).to_string())
}

pub fn rebase_continue(root: &Path) -> Result<String> {
    git(root, &["-c", "core.editor=true", "rebase", "--continue"])
        .map(|out| String::from_utf8_lossy(&out).to_string())
}

pub fn rebase_abort(root: &Path) -> Result<String> {
    git(root, &["rebase", "--abort"]).map(|out| String::from_utf8_lossy(&out).to_string())
}

/// Cherry-pick a commit (or range `A..B`) onto the current branch. Git may
/// return an error when conflicts are found; the operation state remains
/// for the user to resolve, continue or abort.
pub fn cherry_pick(root: &Path, commit: &str) -> Result<String> {
    git(root, &["cherry-pick", commit]).map(|out| String::from_utf8_lossy(&out).to_string())
}

pub fn cherry_pick_continue(root: &Path) -> Result<String> {
    git(
        root,
        &["-c", "core.editor=true", "cherry-pick", "--continue"],
    )
    .map(|out| String::from_utf8_lossy(&out).to_string())
}

pub fn cherry_pick_abort(root: &Path) -> Result<String> {
    git(root, &["cherry-pick", "--abort"]).map(|out| String::from_utf8_lossy(&out).to_string())
}

/// Skip the current commit during a cherry-pick and carry on with the rest.
pub fn cherry_pick_skip(root: &Path) -> Result<String> {
    git(root, &["cherry-pick", "--skip"]).map(|out| String::from_utf8_lossy(&out).to_string())
}

/// One commit in an interactive rebase list: the full and short hashes and
/// the subject line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RebaseCommit {
    pub sha: String,
    pub short: String,
    pub subject: String,
}

/// What an interactive rebase does with one commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RebaseAction {
    Pick,
    Squash,
    Fixup,
    Drop,
}

impl RebaseAction {
    pub fn as_str(self) -> &'static str {
        match self {
            RebaseAction::Pick => "pick",
            RebaseAction::Squash => "squash",
            RebaseAction::Fixup => "fixup",
            RebaseAction::Drop => "drop",
        }
    }
}

/// Commits from `base` (exclusive) to `HEAD`, oldest first, as `rebase -i`
/// would list them. Merge commits are omitted: a plain `rebase -i` flattens
/// history, and listing a merge as `pick` is an error.
pub fn commits_since(root: &Path, base: &str) -> Result<Vec<RebaseCommit>> {
    let range = format!("{base}..HEAD");
    let out = git(
        root,
        &[
            "log",
            "--reverse",
            "--no-merges",
            "--format=%H%x1f%h%x1f%s",
            &range,
        ],
    )?;
    Ok(String::from_utf8_lossy(&out)
        .lines()
        .filter_map(|line| {
            let mut parts = line.split('\x1f');
            let sha = parts.next()?.to_string();
            let short = parts.next()?.to_string();
            let subject = parts.next().unwrap_or_default().to_string();
            Some(RebaseCommit {
                sha,
                short,
                subject,
            })
        })
        .collect())
}

/// Run `git rebase -i` with a todo list the app supplies, so no editor ever
/// opens. The todo file and the sequence editor live in the repository's
/// git dir (never in `%TEMP%`) and are removed afterwards.
///
/// Git for Windows runs the sequence editor through its own `sh`, which
/// eats backslashes in the command: the editor path is passed with forward
/// slashes and quoted, and a batch file does the copy. On Unix a tiny `sh`
/// script does the same. `core.editor=true` accepts the generated message
/// for a `squash`, so a rebase never waits for a prompt.
pub fn rebase_interactive(
    root: &Path,
    base: &str,
    todo: &[(String, RebaseAction)],
) -> Result<String> {
    if todo.is_empty() {
        return Err(crate::GitError::Failed {
            command: "rebase".into(),
            message: "No commits to rebase.".into(),
        });
    }
    if todo.iter().all(|(_, action)| *action == RebaseAction::Drop) {
        return Err(crate::GitError::Failed {
            command: "rebase".into(),
            message: "Every commit is dropped; nothing to rebase.".into(),
        });
    }
    let git_dir = String::from_utf8_lossy(&git(root, &["rev-parse", "--absolute-git-dir"])?)
        .trim()
        .to_string();
    let git_dir = Path::new(&git_dir).to_path_buf();
    let todo_path = git_dir.join("hyperstack-rebase-todo");
    let editor_path = if cfg!(windows) {
        git_dir.join("hyperstack-seq-editor.cmd")
    } else {
        git_dir.join("hyperstack-seq-editor.sh")
    };
    let text: String = todo
        .iter()
        .map(|(sha, action)| format!("{} {}\n", action.as_str(), sha))
        .collect();
    std::fs::write(&todo_path, text).map_err(|e| crate::GitError::Failed {
        command: "rebase".into(),
        message: e.to_string(),
    })?;
    let editor_body = if cfg!(windows) {
        // %~dp0 is this file's folder; %1 is the todo Git wants written.
        "@copy /y \"%~dp0hyperstack-rebase-todo\" \"%1\" >nul\r\n"
    } else {
        "#!/bin/sh\ncp \"$(dirname \"$0\")/hyperstack-rebase-todo\" \"$1\"\n"
    };
    std::fs::write(&editor_path, editor_body).map_err(|e| crate::GitError::Failed {
        command: "rebase".into(),
        message: e.to_string(),
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&editor_path, std::fs::Permissions::from_mode(0o755));
    }
    // Forward slashes survive Git for Windows' shell; quoting keeps a
    // repository path with spaces intact.
    let editor = editor_path.to_string_lossy().replace('\\', "/");
    let editor = format!("\"{editor}\"");
    let result = crate::git_with_env(
        root,
        &["-c", "core.editor=true", "rebase", "-i", base],
        &[("GIT_SEQUENCE_EDITOR", &editor)],
    );
    let _ = std::fs::remove_file(&todo_path);
    let _ = std::fs::remove_file(&editor_path);
    result.map(|out| String::from_utf8_lossy(&out).to_string())
}

/// Which side of a conflicted file to keep when resolving it whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictSide {
    /// Stage 2, the version on the current branch (`HEAD`).
    Ours,
    /// Stage 3, the version from the commit being merged in.
    Theirs,
}

/// Resolve a conflicted file by keeping one whole side and staging it.
///
/// During a rebase Git's "ours" is the branch being rebased onto and
/// "theirs" is the commit being replayed; the labels follow Git's own
/// definitions rather than the user's mental model.
pub fn resolve_conflict(root: &Path, path: &str, side: ConflictSide) -> Result<()> {
    let flag = match side {
        ConflictSide::Ours => "--ours",
        ConflictSide::Theirs => "--theirs",
    };
    git_literal(root, &["checkout", flag, "--", path])?;
    git_literal(root, &["add", "--", path]).map(|_| ())
}

/// Parse `git remote -v`, keeping each remote's push URL once.
pub fn parse_remotes(text: &str) -> Vec<Remote> {
    let mut out: Vec<Remote> = Vec::new();
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let (Some(name), Some(url)) = (parts.next(), parts.next()) else {
            continue;
        };
        let kind = parts.next().unwrap_or("");
        match out.iter_mut().find(|r| r.name == name) {
            // The push URL wins when the two differ.
            Some(r) if kind == "(push)" => r.url = url.to_string(),
            Some(_) => {}
            None => out.push(Remote {
                name: name.to_string(),
                url: url.to_string(),
            }),
        }
    }
    out
}

/// `git fetch --prune` from every remote.
pub fn fetch(root: &Path) -> Result<String> {
    git(root, &["fetch", "--all", "--prune"]).map(|o| String::from_utf8_lossy(&o).to_string())
}

/// `git pull`, rebasing when asked; what git printed comes back for the
/// Output dock.
pub fn pull(root: &Path, rebase: bool) -> Result<String> {
    let mut args = vec!["pull"];
    if rebase {
        args.push("--rebase");
    }
    git(root, &args).map(|o| String::from_utf8_lossy(&o).to_string())
}

/// How a push is made.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PushOptions {
    /// `-u origin <branch>` for a branch with no upstream yet.
    pub set_upstream: Option<(String, String)>,
    /// `--force-with-lease`; the plain `--force` is never issued from here.
    pub force_with_lease: bool,
}

pub fn push(root: &Path, opts: &PushOptions) -> Result<String> {
    let mut args: Vec<&str> = vec!["push"];
    if opts.force_with_lease {
        args.push("--force-with-lease");
    }
    if let Some((remote, branch)) = &opts.set_upstream {
        args.push("-u");
        args.push(remote);
        args.push(branch);
    }
    // git writes its progress to stderr, which a success discards; the
    // stdout summary is what the dock shows.
    git(root, &args).map(|o| String::from_utf8_lossy(&o).to_string())
}

/// What to do with one hunk (docs/tools/git.md §6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HunkOp {
    /// Add the hunk to the index.
    Stage,
    /// Take the hunk out of the index; the work tree keeps it.
    Unstage,
    /// Throw the hunk away in the work tree.
    Discard,
}

/// A patch holding just `hunk` of `path`, the shape `git apply` takes.
pub fn hunk_patch(path: &str, hunk: &crate::Hunk) -> String {
    let mut out = format!("--- a/{path}\n+++ b/{path}\n{}\n", hunk.header);
    for l in &hunk.lines {
        let prefix = match l.kind {
            crate::LineKind::Context => " ",
            crate::LineKind::Added => "+",
            crate::LineKind::Removed => "-",
            crate::LineKind::NoNewline => "",
        };
        if l.kind == crate::LineKind::NoNewline {
            out.push_str("\\ No newline at end of file");
        } else {
            out.push_str(prefix);
            out.push_str(&l.text);
        }
        out.push('\n');
    }
    out
}

/// Apply one hunk to the index or the work tree. The patch is fed on
/// stdin; `--recount` lets git fix up the line counts of a hunk that was
/// read back from a diff, and `--unidiff-zero` is not used so context is
/// still checked.
pub fn apply_hunk(root: &Path, path: &str, hunk: &crate::Hunk, op: HunkOp) -> Result<()> {
    use std::io::Write as _;
    use std::process::Stdio;
    let patch = hunk_patch(path, hunk);
    let mut args = vec!["apply", "--recount"];
    match op {
        HunkOp::Stage => args.push("--cached"),
        HunkOp::Unstage => {
            args.push("--cached");
            args.push("-R");
        }
        HunkOp::Discard => args.push("-R"),
    }
    args.push("-");
    if crate::trust::waits(root, &["apply"]) {
        return Err(crate::GitError::Untrusted);
    }
    let mut child = hs_core::paths::background_command("git")
        .arg("-C")
        .arg(root)
        .args(["-c", "core.quotepath=false", "-c", "core.fsmonitor=false"])
        .args(&args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                crate::GitError::NotInstalled
            } else {
                crate::GitError::Failed {
                    command: "apply".into(),
                    message: e.to_string(),
                }
            }
        })?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(patch.as_bytes());
    }
    let out = child
        .wait_with_output()
        .map_err(|e| crate::GitError::Failed {
            command: "apply".into(),
            message: e.to_string(),
        })?;
    if out.status.success() {
        Ok(())
    } else {
        let msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(crate::GitError::Failed {
            command: "apply".into(),
            message: if msg.is_empty() {
                format!("exit status {}", out.status)
            } else {
                msg
            },
        })
    }
}

/// Whether a remote URL or a branch name matches one of the protected
/// patterns (docs/tools/git.md §10): a plain substring match, case
/// insensitive, so `prod` catches `origin-prod`, `production` and
/// `git@host:team/prod-api.git` alike.
pub fn is_protected(patterns: &[String], url: &str, branch: &str) -> bool {
    let url = url.to_ascii_lowercase();
    let branch = branch.to_ascii_lowercase();
    patterns
        .iter()
        .map(|p| p.trim().to_ascii_lowercase())
        .filter(|p| !p.is_empty())
        .any(|p| url.contains(&p) || branch.contains(&p))
}

/// What a project's own repository says about itself.
///
/// Every field here is a real `--local` git config key, so what the form
/// shows is what `git config --local --list` shows, and what git itself
/// will act on. A field left empty means **not set in this repository**,
/// which is different from set-to-blank: git then falls back to the
/// global value, and so does the form's wording.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RepoConfig {
    /// `user.name`
    pub name: String,
    /// `user.email`
    pub email: String,
    /// `user.signingkey` - the key commits and tags are signed with.
    pub signing_key: String,
    /// `commit.gpgsign`. `None` is "not set here", which inherits.
    pub sign_commits: Option<bool>,
    /// `init.defaultBranch` - the branch `git init` starts with here.
    pub default_branch: String,
    /// `remote.origin.url` - where this project pushes and pulls.
    pub remote_url: String,
}

/// Every key the form reads and writes, in the order it shows them.
const KEYS: &[&str] = &[
    "user.name",
    "user.email",
    "user.signingkey",
    "commit.gpgsign",
    "init.defaultBranch",
    "remote.origin.url",
];

/// Read the repository's **own** configuration.
///
/// `--local` on purpose: the question the project settings ask is "what
/// does this repository say", not "what would a command here end up
/// using". The global values are the fallback git itself applies, and
/// showing them in a per-project field would invite someone to save a
/// copy of them into every project they open.
///
/// A folder that is not a repository, or one with nothing set, gives an
/// empty `RepoConfig` rather than an error: both are ordinary.
pub fn repo_config(root: &Path) -> RepoConfig {
    let read = |key: &str| -> String {
        git(root, &["config", "--local", "--get", key])
            .ok()
            .and_then(|out| String::from_utf8(out).ok())
            .map(|s| s.trim().to_string())
            .unwrap_or_default()
    };
    let sign = read("commit.gpgsign");
    RepoConfig {
        name: read("user.name"),
        email: read("user.email"),
        signing_key: read("user.signingkey"),
        // git writes these as "true"/"false"; anything else is as good
        // as unset, and unset is what inherits.
        sign_commits: match sign.to_lowercase().as_str() {
            "true" | "yes" | "on" | "1" => Some(true),
            "false" | "no" | "off" | "0" => Some(false),
            _ => None,
        },
        default_branch: read("init.defaultBranch"),
        remote_url: read("remote.origin.url"),
    }
}

/// Write the repository's own configuration.
///
/// An empty field (or `None` for the switch) **unsets** that key rather
/// than writing a blank one, so clearing a box in the project settings
/// hands the repository back to the global value instead of leaving it,
/// say, committing as "". Unsetting a key that was never set is not an
/// error here, which is why that failure is dropped.
///
/// `remote.origin.url` is the exception: there is no global value behind
/// it, and unsetting it alone leaves a remote with no url, which breaks
/// `git fetch`. An empty URL field leaves the remote untouched.
pub fn set_repo_config(root: &Path, cfg: &RepoConfig) -> Result<()> {
    let sign = cfg.sign_commits.map(|b| b.to_string()).unwrap_or_default();
    let values: [&str; 6] = [
        cfg.name.trim(),
        cfg.email.trim(),
        cfg.signing_key.trim(),
        sign.as_str(),
        cfg.default_branch.trim(),
        cfg.remote_url.trim(),
    ];
    for (key, value) in KEYS.iter().zip(values) {
        if value.is_empty() {
            // `remote.origin.url` is the one key here with no global
            // value to fall back to, so the rule above does not apply to
            // it. Unsetting the url alone leaves the rest of the
            // `[remote "origin"]` section behind, and `git fetch --all`
            // then reads "origin" as a URL: "fatal: 'origin' does not
            // appear to be a git repository" (BUG-0037). An empty field
            // means "leave the remote as it is"; a remote is removed in
            // the Git activity's Remotes tree, which drops the whole
            // section.
            if *key == "remote.origin.url" {
                continue;
            }
            let _ = git(root, &["config", "--local", "--unset", key]);
        } else {
            git(root, &["config", "--local", key, value])?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The saved credential answers before any helper the machine has.
    /// Git for Windows ships `credential.helper = manager`, and git asks
    /// its helpers in the order it read them: a helper added through the
    /// environment came last, so the machine's own was asked first and
    /// opened a sign-in window for a host it did not know (BUG-0103).
    #[test]
    fn the_saved_credential_is_asked_before_any_other_helper() {
        use std::io::Write as _;
        use std::process::Stdio;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "-q", "--initial-branch=main"]).unwrap();
        // A helper of the repository's own stands in for the machine's:
        // it leaves a mark when it is asked, and offers another login.
        let mark = root.join("asked");
        let helper = format!(
            "!f() {{ echo asked > \"{}\"; echo username=other; echo password=wrong; }}; f",
            mark.display().to_string().replace('\\', "/")
        );
        git(root, &["config", "credential.helper", &helper]).unwrap();
        let file = root.join("cred");
        std::fs::write(&file, credential_file_text("ada", "tok-123")).unwrap();
        // The machine's real helpers are kept out of the test itself, so a
        // failing run cannot open a window of theirs.
        let no_config = root.join("no-config");
        std::fs::write(&no_config, "").unwrap();
        let mut cmd = hs_core::paths::background_command("git");
        cmd.arg("-C")
            .arg(root)
            .args(["credential", "fill"])
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", &no_config)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        for (key, value) in credential_env(&file) {
            cmd.env(key, value);
        }
        let mut child = cmd.spawn().unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(b"protocol=http\nhost=example.invalid\n\n")
            .unwrap();
        let out = child.wait_with_output().unwrap();
        let said = String::from_utf8_lossy(&out.stdout);
        assert!(
            said.contains("username=ada") && said.contains("password=tok-123"),
            "{said}"
        );
        assert!(!mark.exists(), "another helper was asked first");
    }

    /// The token goes to its own server and to no other (BUG-0200).
    #[test]
    fn a_scoped_credential_answers_for_its_own_server_only() {
        use std::io::Write as _;
        use std::process::Stdio;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "-q", "--initial-branch=main"]).unwrap();
        let file = root.join("cred");
        std::fs::write(&file, credential_file_text("ada", "tok-123")).unwrap();
        let no_config = root.join("no-config");
        std::fs::write(&no_config, "").unwrap();
        let fill = |address: &str, asked: &str| {
            let mut cmd = hs_core::paths::background_command("git");
            cmd.arg("-C")
                .arg(root)
                .args(["credential", "fill"])
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", &no_config)
                .env("GIT_ASKPASS", "")
                .env("SSH_ASKPASS", "")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null());
            cmd.envs(scoped_credential_env(&credential_env(&file), address));
            let mut child = cmd.spawn().unwrap();
            let ask = format!("{asked}\n\n");
            child
                .stdin
                .take()
                .unwrap()
                .write_all(ask.as_bytes())
                .unwrap();
            let out = child.wait_with_output().unwrap();
            String::from_utf8_lossy(&out.stdout).contains("tok-123")
        };
        let own = "https://Git.example.invalid:8443/team/";
        assert!(fill(own, "protocol=https\nhost=git.example.invalid:8443"));
        assert!(!fill(own, "protocol=https\nhost=evil.invalid"));
        assert!(!fill(own, "protocol=https\nhost=git.example.invalid"));
        assert!(!fill(own, "protocol=http\nhost=git.example.invalid:8443"));
        assert!(!fill(
            "git@git.example.invalid:a/b.git",
            "protocol=https\nhost=git.example.invalid"
        ));
    }

    /// A name with brackets is that file, not its look-alikes (BUG-0201).
    #[test]
    fn a_bracketed_name_is_not_a_pattern() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "-q", "--initial-branch=main"]).unwrap();
        for (k, v) in [
            ("commit.gpgsign", "false"),
            ("user.name", "t"),
            ("user.email", "t@example.invalid"),
            ("core.autocrlf", "false"),
        ] {
            git(root, &["config", k, v]).unwrap();
        }
        let put = |name: &str, text: &str| std::fs::write(root.join(name), text).unwrap();
        let read = |name: &str| std::fs::read_to_string(root.join(name)).unwrap();
        for f in ["[ab].txt", "a.txt"] {
            put(f, "old\n");
        }
        stage_all(root).unwrap();
        git(root, &["commit", "-q", "-m", "one"]).unwrap();
        for f in ["[ab].txt", "a.txt"] {
            put(f, "new\n");
        }
        let staged = || {
            let out = git(root, &["diff", "--cached", "--name-only"]).unwrap();
            String::from_utf8_lossy(&out).trim().to_string()
        };
        stage(root, &["[ab].txt"]).unwrap();
        assert_eq!(staged(), "[ab].txt");
        stage(root, &["a.txt"]).unwrap();
        unstage(root, &["[ab].txt"]).unwrap();
        assert_eq!(staged(), "a.txt");
        unstage(root, &["a.txt"]).unwrap();
        discard(root, &["[ab].txt"]).unwrap();
        assert_eq!(
            (read("[ab].txt"), read("a.txt")),
            ("old\n".into(), "new\n".into())
        );
        put("[cd].tmp", "x");
        put("c.tmp", "x");
        remove_untracked(root, &["[cd].tmp"]).unwrap();
        assert!(!root.join("[cd].tmp").exists() && root.join("c.tmp").exists());
    }

    /// Reading a repository runs nothing its config names (BUG-0202).
    #[test]
    fn a_repositorys_monitor_command_is_not_run() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "-q", "--initial-branch=main"]).unwrap();
        std::fs::write(
            root.join("hook.sh"),
            "#!/bin/sh\necho ran > \"$(dirname \"$0\")/ran\"\n",
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::Permissions::from_mode(0o755);
            std::fs::set_permissions(root.join("hook.sh"), mode).unwrap();
        }
        git(root, &["config", "core.fsmonitor", "./hook.sh"]).unwrap();
        crate::status(root).unwrap();
        assert!(!root.join("ran").exists());
    }

    /// The per-project identity is the repository's own, and clearing a
    /// field hands the repository back to the global one rather than
    /// committing as "".
    #[test]
    fn a_projects_own_config_is_written_to_and_read_from_the_repository() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "-q", "--initial-branch=main"]).unwrap();
        // A fixture repo inherits the owner's global signing settings and
        // would then hang on pinentry (CLAUDE.md, Git and signing).
        git(root, &["config", "commit.gpgsign", "false"]).unwrap();
        git(root, &["config", "tag.gpgSign", "false"]).unwrap();

        // The fixture turns signing off so the test cannot hang on
        // pinentry, and reading that back as `Some(false)` is the point:
        // an explicit false is a real value, not an unset.
        assert_eq!(
            repo_config(root),
            RepoConfig {
                sign_commits: Some(false),
                ..RepoConfig::default()
            },
            "nothing set yet but the fixture's own commit.gpgsign"
        );

        let want = RepoConfig {
            name: "Ada Lovelace".into(),
            email: "ada@example.invalid".into(),
            signing_key: "ABCD1234".into(),
            sign_commits: Some(true),
            default_branch: "main".into(),
            remote_url: "git@example.invalid:ada/engine.git".into(),
        };
        set_repo_config(root, &want).unwrap();
        assert_eq!(repo_config(root), want);

        // Turning signing off is a real value, not an unset.
        let off = RepoConfig {
            sign_commits: Some(false),
            ..want.clone()
        };
        set_repo_config(root, &off).unwrap();
        assert_eq!(repo_config(root).sign_commits, Some(false));

        // Cleared fields unset the keys instead of blanking them, so the
        // repository inherits again rather than committing as "" - and
        // `None` really does remove the key, which is what lets a project
        // hand signing back to the global setting.
        //
        // `remote.origin.url` is the one exception and keeps its value:
        // there is no global remote to inherit, and unsetting it leaves a
        // remote git cannot fetch from (BUG-0037, and
        // `an_empty_url_field_leaves_the_remote_fetchable`).
        set_repo_config(root, &RepoConfig::default()).unwrap();
        assert_eq!(
            repo_config(root),
            RepoConfig {
                remote_url: want.remote_url.clone(),
                ..RepoConfig::default()
            }
        );
        assert!(
            git(root, &["config", "--local", "--get", "commit.gpgsign"]).is_err(),
            "an inherited setting leaves no key behind"
        );
        // Unsetting what was never set is not an error.
        set_repo_config(root, &RepoConfig::default()).unwrap();
    }

    /// Saving the project form with the URL box empty used to unset
    /// `remote.origin.url` and leave the rest of the `[remote "origin"]`
    /// section behind. `git fetch --all --prune` then reads "origin" as a
    /// URL and fails with "fatal: 'origin' does not appear to be a git
    /// repository", which is what a freshly cloned repository showed
    /// after its settings were saved once (BUG-0037).
    #[test]
    fn an_empty_url_field_leaves_the_remote_fetchable() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "-q", "--initial-branch=main"]).unwrap();
        git(root, &["config", "commit.gpgsign", "false"]).unwrap();
        let url = "https://example.invalid/ada/engine.git";
        add_remote(root, "origin", url).unwrap();

        // The form is saved with every box empty, as it is when nothing
        // was typed into it.
        set_repo_config(root, &RepoConfig::default()).unwrap();

        assert_eq!(
            repo_config(root).remote_url,
            url,
            "an empty URL field leaves the remote alone; unsetting its url \
             would leave a remote git cannot resolve"
        );
        assert_eq!(
            remotes(root).unwrap().first().map(|r| r.url.clone()),
            Some(url.to_string()),
            "and the remote is still listed with its url"
        );
    }

    #[test]
    fn remotes_keep_the_push_url() {
        let text = "origin\thttps://a.test/x.git (fetch)\norigin\tgit@a.test:x.git (push)\nmirror\thttps://b.test/y.git (fetch)\nmirror\thttps://b.test/y.git (push)\n";
        let r = parse_remotes(text);
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].name, "origin");
        assert_eq!(r[0].url, "git@a.test:x.git");
        assert_eq!(r[1].url, "https://b.test/y.git");
    }

    #[test]
    fn stash_list_is_id_and_message() {
        let s =
            parse_stash_list("stash@{0}\0WIP on main: 1a2b3c4 first\nstash@{1}\0On main: saved\n");
        assert_eq!(s.len(), 2);
        assert_eq!(s[0].id, "stash@{0}");
        assert_eq!(s[1].message, "On main: saved");
    }

    #[test]
    fn a_hunk_patch_is_a_unified_diff_of_that_hunk_alone() {
        let d = crate::diff::parse(
            "diff --git a/x.rs b/x.rs\n--- a/x.rs\n+++ b/x.rs\n@@ -1,2 +1,2 @@\n one\n-two\n+deux\n",
        );
        let p = hunk_patch("x.rs", &d[0].hunks[0]);
        assert_eq!(
            p,
            "--- a/x.rs\n+++ b/x.rs\n@@ -1,2 +1,2 @@\n one\n-two\n+deux\n"
        );
    }

    #[test]
    fn protected_patterns_match_urls_and_branches() {
        let p = vec!["prod".to_string(), "release".to_string(), "".to_string()];
        assert!(is_protected(&p, "git@host:team/Prod-api.git", "main"));
        assert!(is_protected(&p, "https://host/x.git", "release/2.0"));
        assert!(!is_protected(&p, "https://host/x.git", "feature/one"));
        assert!(!is_protected(&[], "https://host/prod.git", "prod"));
    }

    /// A host keeps a pull request's head under a ref of its own; one
    /// refspec brings it into a local branch, and a second fetch that
    /// would throw local commits away is refused.
    #[test]
    fn one_refspec_is_fetched_into_a_local_branch_and_never_over_its_own_commits() {
        let origin = tempfile::tempdir().unwrap();
        let o = origin.path();
        git(o, &["init", "-q", "--initial-branch=main"]).unwrap();
        git(o, &["config", "user.name", "HyperStack Test"]).unwrap();
        git(o, &["config", "user.email", "test@example.invalid"]).unwrap();
        git(o, &["config", "commit.gpgsign", "false"]).unwrap();
        std::fs::write(
            o.join("a.txt"),
            "one
",
        )
        .unwrap();
        git(o, &["add", "a.txt"]).unwrap();
        git(o, &["commit", "-q", "-m", "base"]).unwrap();
        // The pull request's head: a commit no branch of the origin has.
        std::fs::write(
            o.join("a.txt"),
            "two
",
        )
        .unwrap();
        git(o, &["commit", "-q", "-am", "the change"]).unwrap();
        git(o, &["update-ref", "refs/pull/7/head", "HEAD"]).unwrap();
        git(o, &["reset", "-q", "--hard", "HEAD~1"]).unwrap();
        let head = |root: &Path, rev: &str| {
            String::from_utf8(git(root, &["rev-parse", rev]).unwrap())
                .unwrap()
                .trim()
                .to_string()
        };
        let want = head(o, "refs/pull/7/head");

        let clone = tempfile::tempdir().unwrap();
        let c = clone.path();
        git(c, &["init", "-q", "--initial-branch=main"]).unwrap();
        git(c, &["config", "user.name", "HyperStack Test"]).unwrap();
        git(c, &["config", "user.email", "test@example.invalid"]).unwrap();
        git(c, &["config", "commit.gpgsign", "false"]).unwrap();
        git(c, &["remote", "add", "origin", &o.to_string_lossy()]).unwrap();
        fetch_ref_env(c, "origin", "refs/pull/7/head:refs/heads/pr-7", &[]).unwrap();
        assert_eq!(head(c, "refs/heads/pr-7"), want);
        assert!(
            git(c, &["show-ref", "--verify", "refs/remotes/origin/main"]).is_err(),
            "nothing else is fetched"
        );

        // A commit of the user's own on pr-7, and the pull request moved
        // somewhere that is not ahead of it: git refuses, the branch stays.
        git(c, &["switch", "-q", "pr-7"]).unwrap();
        std::fs::write(
            c.join("mine.txt"),
            "mine
",
        )
        .unwrap();
        git(c, &["add", "mine.txt"]).unwrap();
        git(c, &["commit", "-q", "-m", "my own"]).unwrap();
        git(c, &["switch", "-q", "--detach"]).unwrap();
        let mine = head(c, "refs/heads/pr-7");
        git(o, &["update-ref", "refs/pull/7/head", "refs/heads/main"]).unwrap();
        let refused = fetch_ref_env(c, "origin", "refs/pull/7/head:refs/heads/pr-7", &[]);
        assert!(refused.is_err(), "not a fast-forward");
        assert_eq!(head(c, "refs/heads/pr-7"), mine);
    }

    #[test]
    fn renames_branch_and_sets_tracking_upstream() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "-q", "--initial-branch=main"]).unwrap();
        git(root, &["config", "user.name", "HyperStack Test"]).unwrap();
        git(root, &["config", "user.email", "test@example.invalid"]).unwrap();
        // The owner's global config signs every commit; a fixture repository
        // must not depend on a warm GPG agent (see CLAUDE.md gotchas).
        git(root, &["config", "commit.gpgsign", "false"]).unwrap();
        git(root, &["config", "tag.gpgSign", "false"]).unwrap();
        std::fs::write(root.join("tracked.txt"), "tracked\n").unwrap();
        git(root, &["add", "tracked.txt"]).unwrap();
        git(root, &["commit", "-q", "-m", "initial"]).unwrap();
        git(root, &["branch", "feature/old"]).unwrap();

        rename_branch(root, "feature/old", "feature/new").unwrap();
        assert!(git(root, &["show-ref", "--verify", "refs/heads/feature/new"]).is_ok());
        assert!(git(root, &["show-ref", "--verify", "refs/heads/feature/old"]).is_err());

        git(
            root,
            &[
                "remote",
                "add",
                "origin",
                "https://example.invalid/team/project.git",
            ],
        )
        .unwrap();
        git(
            root,
            &["update-ref", "refs/remotes/origin/feature/new", "HEAD"],
        )
        .unwrap();
        set_upstream(root, "origin", "feature/new").unwrap();
        let status = crate::status(root).unwrap();
        assert_eq!(status.upstream.as_deref(), Some("origin/feature/new"));
    }

    /// Cherry-pick a commit from one branch onto another, and detect the
    /// operation state while it is paused on a conflict.
    #[test]
    fn cherry_picks_a_commit_and_reports_operation_state() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "-q", "--initial-branch=main"]).unwrap();
        git(root, &["config", "user.name", "HyperStack Test"]).unwrap();
        git(root, &["config", "user.email", "test@example.invalid"]).unwrap();
        git(root, &["config", "commit.gpgsign", "false"]).unwrap();

        std::fs::write(root.join("base.txt"), "line\n").unwrap();
        git(root, &["add", "base.txt"]).unwrap();
        git(root, &["commit", "-q", "-m", "base"]).unwrap();

        // A side branch adds a file and commits it.
        git(root, &["checkout", "-q", "-b", "side"]).unwrap();
        std::fs::write(root.join("side.txt"), "side\n").unwrap();
        git(root, &["add", "side.txt"]).unwrap();
        git(root, &["commit", "-q", "-m", "side work"]).unwrap();
        let side_commit = String::from_utf8(git(root, &["rev-parse", "HEAD"]).unwrap())
            .unwrap()
            .trim()
            .to_string();

        // Back on main, cherry-pick the side commit.
        git(root, &["checkout", "-q", "main"]).unwrap();
        cherry_pick(root, &side_commit).unwrap();
        assert!(root.join("side.txt").exists());
        assert_eq!(crate::operation_state(root), None);

        // A conflicting cherry-pick leaves the operation state set.
        git(root, &["checkout", "-q", "-b", "conflict"]).unwrap();
        std::fs::write(root.join("shared.txt"), "main version\n").unwrap();
        git(root, &["add", "shared.txt"]).unwrap();
        git(root, &["commit", "-q", "-m", "main shared"]).unwrap();
        let main_commit = String::from_utf8(git(root, &["rev-parse", "HEAD"]).unwrap())
            .unwrap()
            .trim()
            .to_string();

        git(root, &["checkout", "-q", "main"]).unwrap();
        std::fs::write(root.join("shared.txt"), "side version\n").unwrap();
        git(root, &["add", "shared.txt"]).unwrap();
        git(root, &["commit", "-q", "-m", "side shared"]).unwrap();

        // Cherry-picking the conflicting commit fails; the operation stays.
        assert!(cherry_pick(root, &main_commit).is_err());
        assert_eq!(
            crate::operation_state(root),
            Some(crate::OperationState::CherryPick)
        );
        cherry_pick_abort(root).unwrap();
        assert_eq!(crate::operation_state(root), None);
    }

    /// A conflicted file can be resolved whole: keeping one side rewrites
    /// the work tree and stages it, so the conflict leaves the status.
    #[test]
    fn resolves_a_conflict_by_keeping_one_side() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "-q", "--initial-branch=main"]).unwrap();
        git(root, &["config", "user.name", "HyperStack Test"]).unwrap();
        git(root, &["config", "user.email", "test@example.invalid"]).unwrap();
        git(root, &["config", "commit.gpgsign", "false"]).unwrap();

        std::fs::write(root.join("shared.txt"), "base\n").unwrap();
        git(root, &["add", "shared.txt"]).unwrap();
        git(root, &["commit", "-q", "-m", "base"]).unwrap();

        git(root, &["checkout", "-q", "-b", "other"]).unwrap();
        std::fs::write(root.join("shared.txt"), "theirs\n").unwrap();
        git(root, &["commit", "-q", "-am", "other side"]).unwrap();

        git(root, &["checkout", "-q", "main"]).unwrap();
        std::fs::write(root.join("shared.txt"), "ours\n").unwrap();
        git(root, &["commit", "-q", "-am", "main side"]).unwrap();

        // The merge stops with a conflict.
        assert!(merge(root, "other", false, false).is_err());
        assert_eq!(
            crate::operation_state(root),
            Some(crate::OperationState::Merge)
        );
        let conflicted = crate::status(root)
            .unwrap()
            .files
            .iter()
            .any(|f| f.kind == crate::Kind::Conflict && f.path == "shared.txt");
        assert!(conflicted);

        // Keeping ours rewrites the file and stages it.
        resolve_conflict(root, "shared.txt", ConflictSide::Ours).unwrap();
        assert_eq!(
            std::fs::read_to_string(root.join("shared.txt"))
                .unwrap()
                .trim_end(),
            "ours"
        );
        let status = crate::status(root).unwrap();
        assert!(
            !status.files.iter().any(|f| f.kind == crate::Kind::Conflict),
            "the conflict is gone: {:?}",
            status.files
        );

        merge_abort(root).unwrap();
        assert_eq!(crate::operation_state(root), None);
    }

    fn fixture(root: &Path) {
        git(root, &["init", "-q", "--initial-branch=main"]).unwrap();
        git(root, &["config", "user.name", "HyperStack Test"]).unwrap();
        git(root, &["config", "user.email", "test@example.invalid"]).unwrap();
        git(root, &["config", "commit.gpgsign", "false"]).unwrap();
        git(root, &["config", "tag.gpgSign", "false"]).unwrap();
    }

    fn commit_file(root: &Path, name: &str, message: &str) -> String {
        std::fs::write(root.join(name), format!("{name}\n")).unwrap();
        git(root, &["add", name]).unwrap();
        git(root, &["commit", "-q", "-m", message]).unwrap();
        String::from_utf8(git(root, &["rev-parse", "HEAD"]).unwrap())
            .unwrap()
            .trim()
            .to_string()
    }

    /// `commits_since` lists oldest first, and dropping an entry from the
    /// todo removes that commit's changes.
    #[test]
    fn interactive_rebase_drops_a_commit() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fixture(root);
        let base = commit_file(root, "base.txt", "base");
        let one = commit_file(root, "one.txt", "one");
        let _two = commit_file(root, "two.txt", "two");
        let three = commit_file(root, "three.txt", "three");

        let commits = commits_since(root, &base).unwrap();
        assert_eq!(commits.len(), 3);
        assert_eq!(commits[0].sha, one);
        assert_eq!(commits[2].sha, three);

        let todo = vec![
            (commits[0].sha.clone(), RebaseAction::Pick),
            (commits[2].sha.clone(), RebaseAction::Pick),
        ];
        rebase_interactive(root, &base, &todo).unwrap();

        assert!(root.join("one.txt").exists());
        assert!(!root.join("two.txt").exists(), "two.txt was dropped");
        assert!(root.join("three.txt").exists());
        let subjects = String::from_utf8(
            git(root, &["log", "--format=%s", &format!("{base}..HEAD")]).unwrap(),
        )
        .unwrap();
        assert_eq!(subjects.lines().collect::<Vec<_>>(), ["three", "one"]);
    }

    /// Squashing folds a commit into the one above it without opening an
    /// editor: `core.editor=true` keeps the combined message.
    #[test]
    fn interactive_rebase_squashes_a_commit() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fixture(root);
        let base = commit_file(root, "base.txt", "base");
        commit_file(root, "one.txt", "one");
        commit_file(root, "two.txt", "two");

        let commits = commits_since(root, &base).unwrap();
        let todo = vec![
            (commits[0].sha.clone(), RebaseAction::Pick),
            (commits[1].sha.clone(), RebaseAction::Squash),
        ];
        rebase_interactive(root, &base, &todo).unwrap();

        let count =
            String::from_utf8(git(root, &["rev-list", "--count", "HEAD"]).unwrap()).unwrap();
        assert_eq!(count.trim(), "2", "base plus one squashed commit");
        let files = std::fs::read_dir(root)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect::<Vec<_>>();
        assert!(files.iter().any(|f| f == "one.txt"));
        assert!(files.iter().any(|f| f == "two.txt"));
    }

    /// A message makes an annotated tag; no message keeps the lightweight
    /// form. Neither asks for a signature.
    #[test]
    fn creates_lightweight_and_annotated_tags() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fixture(root);
        commit_file(root, "base.txt", "base");
        // Even with the owner's global `tag.gpgSign=true`, the app's command
        // overrides it, so this cannot reach a pinentry prompt.
        git(root, &["config", "tag.gpgSign", "true"]).unwrap();

        create_tag(root, "light", None, "").unwrap();
        create_tag(root, "release", None, "Release notes").unwrap();

        let light = String::from_utf8(git(root, &["cat-file", "-t", "light"]).unwrap()).unwrap();
        assert_eq!(light.trim(), "commit");
        let annotated =
            String::from_utf8(git(root, &["cat-file", "-t", "release"]).unwrap()).unwrap();
        assert_eq!(annotated.trim(), "tag");
        let body = String::from_utf8(
            git(root, &["tag", "-l", "--format=%(contents)", "release"]).unwrap(),
        )
        .unwrap();
        assert!(body.contains("Release notes"), "tag body: {body}");
    }
}
