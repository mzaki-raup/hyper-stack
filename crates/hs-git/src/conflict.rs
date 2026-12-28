//! Line-level conflict parsing and resolution (docs/tools/git.md §9).
//!
//! A conflicted file is split into context and conflict blocks, the shape Git
//! writes: `<<<<<<< ours`, optionally `||||||| base` (diff3), `=======`,
//! `>>>>>>> theirs`. [`resolve`] writes the file without markers, with a
//! choice per block. The merge editor merges the [`versions`] in the index
//! and reads the markers only to see whether the file is still as Git left
//! it (docs/tools/editor.md §4.7).
//!
//! A block with no closing marker is kept as context rather than lost: a
//! file that merely contains a line starting with `<<<<<<<` must survive a
//! save unchanged.

use std::path::Path;

use crate::write::ConflictSide;
use crate::{GitError, git};

type GitResult<T> = Result<T, GitError>;

/// One conflict block, with the marker labels (`HEAD`, a branch name, …).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    pub ours: String,
    pub theirs: String,
    /// The `|||||||` section of a diff3 conflict, when present.
    pub base: Option<String>,
    pub ours_label: String,
    pub theirs_label: String,
}

/// A piece of the file: text shared by both sides, or a conflict.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Segment {
    Context(String),
    Conflict(Conflict),
}

/// A parsed conflicted file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parsed {
    pub segments: Vec<Segment>,
}

impl Parsed {
    /// How many conflict blocks the file has.
    pub fn conflicts(&self) -> usize {
        self.segments
            .iter()
            .filter(|s| matches!(s, Segment::Conflict(_)))
            .count()
    }
}

/// What the user chose for one block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice {
    /// Nothing chosen yet; saving is refused.
    Unresolved,
    Ours,
    Theirs,
    /// Ours followed by Theirs.
    Both,
    /// Text typed in the editor, written as it is.
    Custom(String),
}

/// Why a file could not be resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolveError {
    /// This block has no choice yet.
    Unresolved(usize),
}

fn bare(line: &str) -> &str {
    line.trim_end_matches(['\r', '\n'])
}

fn flush(segments: &mut Vec<Segment>, context: &mut String) {
    if !context.is_empty() {
        segments.push(Segment::Context(std::mem::take(context)));
    }
}

/// Split `text` into context and conflict blocks.
pub fn parse(text: &str) -> Parsed {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut segments = Vec::new();
    let mut context = String::new();
    let mut i = 0;
    while i < lines.len() {
        if bare(lines[i]).starts_with("<<<<<<<")
            && let Some((conflict, next)) = parse_block(&lines, i)
        {
            flush(&mut segments, &mut context);
            segments.push(Segment::Conflict(conflict));
            i = next;
            continue;
        }
        context.push_str(lines[i]);
        i += 1;
    }
    flush(&mut segments, &mut context);
    Parsed { segments }
}

/// Read one conflict starting at `start`; `None` when the block is not
/// closed, which leaves its lines to be kept as context.
fn parse_block(lines: &[&str], start: usize) -> Option<(Conflict, usize)> {
    let ours_label = bare(lines[start])
        .trim_start_matches("<<<<<<<")
        .trim()
        .to_string();
    let mut ours = String::new();
    let mut base: Option<String> = None;
    let mut theirs = String::new();
    let mut in_base = false;
    let mut at_separator = false;
    let mut i = start + 1;
    while i < lines.len() {
        let line = bare(lines[i]);
        if !at_separator && line.starts_with("|||||||") {
            in_base = true;
            base = Some(String::new());
            i += 1;
            continue;
        }
        if !at_separator && line.starts_with("=======") {
            at_separator = true;
            in_base = false;
            i += 1;
            continue;
        }
        if at_separator && line.starts_with(">>>>>>>") {
            let theirs_label = line.trim_start_matches(">>>>>>>").trim().to_string();
            return Some((
                Conflict {
                    ours,
                    theirs,
                    base,
                    ours_label,
                    theirs_label,
                },
                i + 1,
            ));
        }
        if at_separator {
            theirs.push_str(lines[i]);
        } else if in_base {
            if let Some(b) = &mut base {
                b.push_str(lines[i]);
            }
        } else {
            ours.push_str(lines[i]);
        }
        i += 1;
    }
    None
}

/// Write the file with one choice applied to every conflict.
pub fn resolve(parsed: &Parsed, choices: &[Choice]) -> Result<String, ResolveError> {
    let mut out = String::new();
    let mut index = 0;
    for segment in &parsed.segments {
        match segment {
            Segment::Context(text) => out.push_str(text),
            Segment::Conflict(conflict) => {
                match choices.get(index).unwrap_or(&Choice::Unresolved) {
                    Choice::Unresolved => return Err(ResolveError::Unresolved(index)),
                    Choice::Ours => out.push_str(&conflict.ours),
                    Choice::Theirs => out.push_str(&conflict.theirs),
                    Choice::Both => {
                        out.push_str(&conflict.ours);
                        out.push_str(&conflict.theirs);
                    }
                    Choice::Custom(text) => {
                        out.push_str(text);
                        // A typed result without a final newline must not run
                        // into the context line that follows.
                        if !text.is_empty() && !text.ends_with('\n') {
                            out.push('\n');
                        }
                    }
                }
                index += 1;
            }
        }
    }
    Ok(out)
}

/// What Git keeps of a conflicted file: the three versions in its index
/// and the file as it is on disk. The index's are what a checkout would
/// write, with the line endings and filters the repository asks for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Versions {
    /// Stage 1; `None` for a file both sides added.
    pub base: Option<Vec<u8>>,
    /// Stage 2; `None` when our side deleted the file.
    pub ours: Option<Vec<u8>>,
    /// Stage 3; `None` when their side deleted it.
    pub theirs: Option<Vec<u8>>,
    pub on_disk: Option<Vec<u8>>,
    /// A symbolic link or a submodule: there is no text to merge.
    pub special: bool,
}

/// The stages of `path` in the index: number, mode and blob.
fn stages(root: &Path, path: &str) -> GitResult<Vec<(u8, String, String)>> {
    let out = git(
        root,
        &["--literal-pathspecs", "ls-files", "-u", "-z", "--", path],
    )?;
    Ok(String::from_utf8_lossy(&out)
        .split('\0')
        .filter_map(|entry| {
            let mut parts = entry.split_once('\t')?.0.split(' ');
            let (mode, blob, stage) = (parts.next()?, parts.next()?, parts.next()?);
            Some((stage.parse().ok()?, mode.to_string(), blob.to_string()))
        })
        .collect())
}

/// Read the versions of a conflicted file.
pub fn versions(root: &Path, path: &str) -> GitResult<Versions> {
    let mut v = Versions {
        on_disk: std::fs::read(root.join(path)).ok(),
        ..Versions::default()
    };
    for (stage, mode, blob) in stages(root, path)? {
        if !mode.starts_with("100") {
            v.special = true;
            // Said to be there, for the choice between the sides.
            let slot = v.stage(stage);
            *slot = Some(Vec::new());
            continue;
        }
        let filtered = format!("--path={path}");
        *v.stage(stage) = Some(git(root, &["cat-file", "--filters", &filtered, &blob])?);
    }
    Ok(v)
}

impl Versions {
    fn stage(&mut self, stage: u8) -> &mut Option<Vec<u8>> {
        match stage {
            1 => &mut self.base,
            2 => &mut self.ours,
            _ => &mut self.theirs,
        }
    }
}

/// Resolve a file by keeping one side whole, which deletes the file where
/// that side did.
pub fn keep(root: &Path, path: &str, side: ConflictSide) -> GitResult<()> {
    let stage = match side {
        ConflictSide::Ours => 2,
        ConflictSide::Theirs => 3,
    };
    if stages(root, path)?.iter().any(|s| s.0 == stage) {
        return crate::write::resolve_conflict(root, path, side);
    }
    git(root, &["--literal-pathspecs", "rm", "-f", "-q", "--", path]).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    const TWO_WAY: &str =
        "line one\n<<<<<<< HEAD\nours a\nours b\n=======\ntheirs a\n>>>>>>> feature\nline two\n";

    #[test]
    fn splits_context_and_both_sides() {
        let parsed = parse(TWO_WAY);
        assert_eq!(parsed.conflicts(), 1);
        let Segment::Conflict(c) = &parsed.segments[1] else {
            panic!("expected a conflict: {:?}", parsed.segments);
        };
        assert_eq!(c.ours_label, "HEAD");
        assert_eq!(c.theirs_label, "feature");
        assert_eq!(c.ours, "ours a\nours b\n");
        assert_eq!(c.theirs, "theirs a\n");
        assert_eq!(c.base, None);
    }

    #[test]
    fn reads_a_diff3_base_section() {
        let text = "<<<<<<< ours\nside\n||||||| base\ncommon\n=======\ntheirs\n>>>>>>> theirs\n";
        let parsed = parse(text);
        let Segment::Conflict(c) = &parsed.segments[0] else {
            panic!("expected a conflict");
        };
        assert_eq!(c.base.as_deref(), Some("common\n"));
        assert_eq!(c.ours, "side\n");
        assert_eq!(c.theirs, "theirs\n");
    }

    #[test]
    fn a_block_without_an_end_stays_as_text() {
        let text = "keep\n<<<<<<< HEAD\nhalf a conflict\n";
        let parsed = parse(text);
        assert_eq!(parsed.conflicts(), 0);
        assert_eq!(
            parsed.segments,
            vec![Segment::Context(text.to_string())],
            "saving must not lose the file"
        );
    }

    #[test]
    fn resolves_every_choice() {
        let parsed = parse(TWO_WAY);
        assert_eq!(
            resolve(&parsed, &[Choice::Ours]).unwrap(),
            "line one\nours a\nours b\nline two\n"
        );
        assert_eq!(
            resolve(&parsed, &[Choice::Theirs]).unwrap(),
            "line one\ntheirs a\nline two\n"
        );
        assert_eq!(
            resolve(&parsed, &[Choice::Both]).unwrap(),
            "line one\nours a\nours b\ntheirs a\nline two\n"
        );
        assert_eq!(
            resolve(&parsed, &[Choice::Custom("typed".into())]).unwrap(),
            "line one\ntyped\nline two\n"
        );
        assert_eq!(
            resolve(&parsed, &[Choice::Unresolved]),
            Err(ResolveError::Unresolved(0))
        );
    }

    #[test]
    fn keeps_crlf_and_a_missing_final_newline() {
        let text = "one\r\n<<<<<<< HEAD\r\nours\r\n=======\r\ntheirs\r\n>>>>>>> x\r\ntwo";
        let parsed = parse(text);
        assert_eq!(
            resolve(&parsed, &[Choice::Ours]).unwrap(),
            "one\r\nours\r\ntwo"
        );
    }

    fn run(root: &Path, args: &[&str]) -> bool {
        std::process::Command::new("git")
            .arg("-C")
            .arg(root)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .output()
            .unwrap()
            .status
            .success()
    }

    /// A repository stopped in a merge: `both.txt` changed on both sides,
    /// `added.txt` added by both, `gone.txt` deleted on ours, `kept [1].txt`
    /// deleted on theirs.
    fn stopped() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let put = |name: &str, text: &str| std::fs::write(root.join(name), text).unwrap();
        assert!(run(root, &["init", "-q", "-b", "main"]));
        run(root, &["config", "core.autocrlf", "false"]);
        put(".gitattributes", "both.txt text eol=crlf\n");
        for name in ["both.txt", "gone.txt", "kept [1].txt"] {
            put(name, "a\nb\nc\n");
        }
        run(root, &["add", "."]);
        assert!(run(root, &["commit", "-qm", "base"]));
        run(root, &["switch", "-qc", "side"]);
        put("both.txt", "a\ntheirs\nc\n");
        put("added.txt", "theirs\n");
        put("gone.txt", "a\ntheirs\nc\n");
        std::fs::remove_file(root.join("kept [1].txt")).unwrap();
        run(root, &["add", "-A"]);
        assert!(run(root, &["commit", "-qm", "theirs"]));
        run(root, &["switch", "-q", "main"]);
        put("both.txt", "a\nours\nc\n");
        put("added.txt", "ours\n");
        put("kept [1].txt", "a\nours\nc\n");
        std::fs::remove_file(root.join("gone.txt")).unwrap();
        run(root, &["add", "-A"]);
        assert!(run(root, &["commit", "-qm", "ours"]));
        assert!(!run(root, &["merge", "side"]), "it conflicts");
        dir
    }

    #[test]
    fn the_versions_come_from_the_index_as_a_checkout_writes_them() {
        let dir = stopped();
        let root = dir.path();
        let both = versions(root, "both.txt").unwrap();
        assert_eq!(both.base.as_deref(), Some(&b"a\r\nb\r\nc\r\n"[..]));
        assert_eq!(both.ours.as_deref(), Some(&b"a\r\nours\r\nc\r\n"[..]));
        assert_eq!(both.theirs.as_deref(), Some(&b"a\r\ntheirs\r\nc\r\n"[..]));
        assert!(both.on_disk.is_some() && !both.special);
        let added = versions(root, "added.txt").unwrap();
        assert_eq!(added.base, None);
        assert!(added.ours.is_some() && added.theirs.is_some());
        let gone = versions(root, "gone.txt").unwrap();
        assert!(gone.ours.is_none() && gone.theirs.is_some());
        let kept = versions(root, "kept [1].txt").unwrap();
        assert!(kept.ours.is_some() && kept.theirs.is_none());
    }

    #[test]
    fn keeping_the_side_that_deleted_deletes_the_file() {
        let dir = stopped();
        let root = dir.path();
        keep(root, "gone.txt", ConflictSide::Ours).unwrap();
        assert!(!root.join("gone.txt").exists());
        keep(root, "kept [1].txt", ConflictSide::Theirs).unwrap();
        assert!(!root.join("kept [1].txt").exists());
        keep(root, "both.txt", ConflictSide::Theirs).unwrap();
        keep(root, "added.txt", ConflictSide::Ours).unwrap();
        assert_eq!(
            std::fs::read_to_string(root.join("both.txt")).unwrap(),
            "a\r\ntheirs\r\nc\r\n"
        );
        assert!(git(root, &["ls-files", "-u"]).unwrap().is_empty());
    }
}
