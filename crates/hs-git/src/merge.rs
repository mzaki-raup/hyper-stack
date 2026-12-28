//! A three-way merge by lines (docs/tools/git.md §9): what each side made
//! of the base, put together where they agree or only one of them changed
//! something, and left to the user where both did.

use std::ops::Range;

use similar::{Algorithm, DiffTag, capture_diff_slices};

/// A stretch of the merged text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Chunk {
    /// The same in all three, or changed the same way by both sides.
    Same(String),
    /// Only our side changed it: base and ours.
    Ours { base: String, ours: String },
    /// Only their side changed it: base and theirs.
    Theirs { base: String, theirs: String },
    /// Both changed it, each its own way.
    Conflict {
        base: String,
        ours: String,
        theirs: String,
    },
}

/// A changed stretch: lines of the base, and what one side has for them.
type Hunk = (Range<usize>, Range<usize>);

fn hunks(base: &[&str], side: &[&str]) -> Vec<Hunk> {
    let mut out: Vec<Hunk> = Vec::new();
    for op in capture_diff_slices(Algorithm::Myers, base, side) {
        if op.tag() == DiffTag::Equal {
            continue;
        }
        let (old, new) = (op.old_range(), op.new_range());
        match out.last_mut() {
            Some(h) if h.0.end == old.start && h.1.end == new.start => {
                h.0.end = old.end;
                h.1.end = new.end;
            }
            _ => out.push((old, new)),
        }
    }
    out
}

/// The side's lines for a stretch of the base that holds its hunks whole.
/// `shift` is how far the side is ahead before the stretch.
fn side_range(at: &Range<usize>, taken: &[Hunk], shift: &mut isize) -> Range<usize> {
    let start = at.start.saturating_add_signed(*shift);
    for (old, new) in taken {
        *shift += new.len() as isize - old.len() as isize;
    }
    start..at.end.saturating_add_signed(*shift)
}

/// Merge what `ours` and `theirs` made of `base`. Two changes with no
/// unchanged line between them count as one, as in Git.
pub fn merge(base: &str, ours: &str, theirs: &str) -> Vec<Chunk> {
    let lines = |s| -> Vec<&str> { str::split_inclusive(s, '\n').collect() };
    let (b, o, t) = (lines(base), lines(ours), lines(theirs));
    let (ho, ht) = (hunks(&b, &o), hunks(&b, &t));
    let (mut io, mut it, mut at) = (0, 0, 0);
    let (mut ahead_o, mut ahead_t) = (0isize, 0isize);
    let mut out = Vec::new();
    loop {
        let next = [ho.get(io), ht.get(it)]
            .into_iter()
            .flatten()
            .map(|h| h.0.start)
            .min();
        let Some(start) = next else {
            break;
        };
        // Take in every hunk that meets what is already taken.
        let (from_o, from_t) = (io, it);
        let mut end = start;
        loop {
            let before = (io, it);
            while let Some(h) = ho.get(io).filter(|h| h.0.start <= end) {
                end = end.max(h.0.end);
                io += 1;
            }
            while let Some(h) = ht.get(it).filter(|h| h.0.start <= end) {
                end = end.max(h.0.end);
                it += 1;
            }
            if (io, it) == before {
                break;
            }
        }
        same(&mut out, b[at..start].concat());
        let range = start..end;
        let (taken_o, taken_t) = (&ho[from_o..io], &ht[from_t..it]);
        let ours = &o[side_range(&range, taken_o, &mut ahead_o)];
        let theirs = &t[side_range(&range, taken_t, &mut ahead_t)];
        let base = b[range].concat();
        if taken_t.is_empty() {
            let ours = ours.concat();
            out.push(Chunk::Ours { base, ours });
        } else if taken_o.is_empty() {
            let theirs = theirs.concat();
            out.push(Chunk::Theirs { base, theirs });
        } else if ours == theirs {
            same(&mut out, ours.concat());
        } else {
            // What both sides begin and end with is no matter of choice.
            let short = ours.len().min(theirs.len());
            let head = (0..short).take_while(|&i| ours[i] == theirs[i]).count();
            let tail = (0..short - head)
                .take_while(|&i| ours[ours.len() - 1 - i] == theirs[theirs.len() - 1 - i])
                .count();
            same(&mut out, ours[..head].concat());
            out.push(Chunk::Conflict {
                base,
                ours: ours[head..ours.len() - tail].concat(),
                theirs: theirs[head..theirs.len() - tail].concat(),
            });
            same(&mut out, ours[ours.len() - tail..].concat());
        }
        at = end;
    }
    same(&mut out, b[at..].concat());
    out
}

fn same(out: &mut Vec<Chunk>, text: String) {
    if text.is_empty() {
        return;
    }
    match out.last_mut() {
        Some(Chunk::Same(s)) => s.push_str(&text),
        _ => out.push(Chunk::Same(text)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The merge as `git merge-file` writes it.
    fn written(chunks: &[Chunk]) -> String {
        chunks
            .iter()
            .map(|c| match c {
                Chunk::Same(s) => s.clone(),
                Chunk::Ours { ours, .. } => ours.clone(),
                Chunk::Theirs { theirs, .. } => theirs.clone(),
                Chunk::Conflict { ours, theirs, .. } => {
                    format!("<<<<<<< ours\n{ours}=======\n{theirs}>>>>>>> theirs\n")
                }
            })
            .collect()
    }

    #[test]
    fn a_change_on_one_side_is_taken_and_one_on_both_is_a_conflict() {
        let base = "a\nb\nc\nd\ne\nf\ng\n";
        let ours = "a\nB\nc\nd\nours\nf\ng\n";
        let theirs = "a\nb\nc\nd\ntheirs\nf\nG\n";
        let s = str::to_string;
        assert_eq!(
            merge(base, ours, theirs),
            [
                Chunk::Same(s("a\n")),
                Chunk::Ours {
                    base: s("b\n"),
                    ours: s("B\n")
                },
                Chunk::Same(s("c\nd\n")),
                Chunk::Conflict {
                    base: s("e\n"),
                    ours: s("ours\n"),
                    theirs: s("theirs\n")
                },
                Chunk::Same(s("f\n")),
                Chunk::Theirs {
                    base: s("g\n"),
                    theirs: s("G\n")
                },
            ]
        );
    }

    #[test]
    fn a_side_that_deleted_and_a_file_added_twice() {
        let deleted = merge("a\nb\nc\n", "a\nc\n", "a\nB\nc\n");
        assert!(
            matches!(&deleted[1], Chunk::Conflict { ours, theirs, .. } if ours.is_empty() && theirs == "B\n")
        );
        let added = merge("", "x\nsame\n", "y\nsame\n");
        assert_eq!(added.len(), 2);
        assert!(
            matches!(&added[0], Chunk::Conflict { base, ours, .. } if base.is_empty() && ours == "x\n")
        );
        assert_eq!(merge("a\n", "b\n", "b\n"), [Chunk::Same("b\n".into())]);
        assert_eq!(merge("a", "a", "a"), [Chunk::Same("a".into())]);
        assert_eq!(merge("", "", ""), []);
    }

    /// Made-up edits of a made-up file, each merged by Git too.
    #[test]
    fn the_merge_is_the_one_git_makes() {
        let dir = tempfile::tempdir().unwrap();
        let mut seed = 7u64;
        let mut roll = |n: usize| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            ((seed >> 33) as usize) % n
        };
        let mut clean = 0;
        for case in 0..60 {
            // Every line its own, so there is one shortest difference.
            let base: Vec<String> = (0..20).map(|i| format!("line {i}\n")).collect();
            let mut edit = |name: &str| {
                let mut side = base.clone();
                for n in 0..1 + roll(3) {
                    let at = roll(side.len());
                    match roll(3) {
                        0 => side[at] = format!("{name} {n}\n"),
                        1 => side.insert(at, format!("{name} new {n}\n")),
                        _ => {
                            side.remove(at);
                        }
                    }
                }
                side.concat()
            };
            let (ours, theirs) = (edit("ours"), edit("theirs"));
            let base = base.concat();
            for (name, text) in [("ours", &ours), ("base", &base), ("theirs", &theirs)] {
                std::fs::write(dir.path().join(name), text).unwrap();
            }
            let out = std::process::Command::new("git")
                .args([
                    "merge-file",
                    "-p",
                    "-L",
                    "ours",
                    "-L",
                    "base",
                    "-L",
                    "theirs",
                ])
                .args(["ours", "base", "theirs"])
                .current_dir(dir.path())
                .output()
                .unwrap();
            let git = String::from_utf8(out.stdout).unwrap();
            let chunks = merge(&base, &ours, &theirs);
            assert_eq!(written(&chunks), git, "case {case}\n{ours}---\n{theirs}");
            clean += usize::from(!git.contains("<<<<<<<"));
        }
        assert!(
            (10..50).contains(&clean),
            "{clean} of 60 without a conflict"
        );
    }
}
