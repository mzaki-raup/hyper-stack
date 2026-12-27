//! Folding (editor.md §4.5): what can fold, what is folded, and which line
//! is drawn on which row.

use std::ops::Range;

use ropey::Rope;
use tree_sitter::{Node, Point};

/// A folded range, as positions in the text: the end of the line that stays
/// and the end of the last one hidden.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Fold {
    head: usize,
    end: usize,
}

/// Lines out of sight, one after the other.
#[derive(Debug, Clone, Copy)]
struct Hidden {
    first: usize,
    last: usize,
    /// How many are hidden before `first`.
    before: usize,
}

impl Hidden {
    fn through(&self) -> usize {
        self.before + self.last + 1 - self.first
    }
}

/// The folded ranges of a buffer, which tells them of every edit.
#[derive(Debug, Default)]
pub(crate) struct Folds {
    list: Vec<Fold>,
    hidden: Vec<Hidden>,
    /// Counts the times the hidden lines were worked out again.
    stamp: u64,
}

impl Folds {
    /// `removed` chars at `pos` gave way to `inserted`.
    pub(crate) fn edit(&mut self, pos: usize, removed: usize, inserted: &str) {
        if self.list.is_empty() {
            return;
        }
        let n = inserted.chars().count();
        let new_line = inserted.contains('\n');
        let gone = pos..pos + removed;
        self.list.retain_mut(|f| {
            if gone.contains(&f.head) || gone.contains(&f.end) || (new_line && gone.end == f.head) {
                return false;
            }
            for at in [&mut f.head, &mut f.end] {
                if gone.end <= *at {
                    *at = *at - removed + n;
                }
            }
            true
        });
    }

    /// Work the hidden lines out again, after edits or a change of folds.
    pub(crate) fn refresh(&mut self, text: &Rope) {
        if self.list.is_empty() && self.hidden.is_empty() {
            return;
        }
        self.stamp += 1;
        self.hidden.clear();
        self.list.retain(|f| f.end <= text.len_chars());
        let mut before = 0;
        self.list.retain(|f| {
            let first = text.char_to_line(f.head) + 1;
            let last = text.char_to_line(f.end);
            if first > last {
                return false;
            }
            match self.hidden.last_mut() {
                Some(h) if first <= h.last + 1 => {
                    let more = last.saturating_sub(h.last);
                    h.last += more;
                    before += more;
                }
                _ => {
                    self.hidden.push(Hidden {
                        first,
                        last,
                        before,
                    });
                    before += last + 1 - first;
                }
            }
            true
        });
    }

    pub(crate) fn add(&mut self, text: &Rope, first: usize, last: usize) {
        if first >= last || last >= text.len_lines() {
            return;
        }
        let end = |line: usize| {
            if line + 1 < text.len_lines() {
                text.line_to_char(line + 1) - 1
            } else {
                text.len_chars()
            }
        };
        let fold = Fold {
            head: end(first),
            end: end(last),
        };
        match self.list.binary_search_by_key(&fold.head, |f| f.head) {
            Ok(i) => self.list[i] = fold,
            Err(i) => self.list.insert(i, fold),
        }
    }

    pub(crate) fn remove(&mut self, keep: impl Fn(usize, usize) -> bool, text: &Rope) -> bool {
        let n = self.list.len();
        self.list
            .retain(|f| keep(text.char_to_line(f.head), text.char_to_line(f.end)));
        self.list.len() != n
    }

    /// The first and the last line of each, in order.
    pub(crate) fn lines(&self, text: &Rope) -> Vec<(usize, usize)> {
        self.list
            .iter()
            .map(|f| (text.char_to_line(f.head), text.char_to_line(f.end)))
            .collect()
    }

    pub(crate) fn clear(&mut self) {
        self.list.clear();
        self.hidden.clear();
        self.stamp += 1;
    }

    pub(crate) fn stamp(&self) -> u64 {
        self.stamp
    }

    pub(crate) fn hidden_lines(&self) -> usize {
        self.hidden.last().map_or(0, Hidden::through)
    }

    pub(crate) fn is_hidden(&self, line: usize) -> bool {
        self.hidden_before(line).is_some_and(|h| line <= h.last)
    }

    fn hidden_before(&self, line: usize) -> Option<&Hidden> {
        let i = self.hidden.partition_point(|h| h.first <= line);
        i.checked_sub(1).map(|i| &self.hidden[i])
    }

    /// The row a line is drawn on; for a hidden one, its fold's.
    pub(crate) fn row_of(&self, line: usize) -> usize {
        match self.hidden_before(line) {
            None => line,
            Some(h) if line <= h.last => h.first - 1 - h.before,
            Some(h) => line - h.through(),
        }
    }

    pub(crate) fn line_at(&self, row: usize) -> usize {
        let i = self.hidden.partition_point(|h| h.first - h.before <= row);
        row + i.checked_sub(1).map_or(0, |i| self.hidden[i].through())
    }
}

/// Lists that begin where their first item does: folding one from that
/// item's line would hide its siblings.
const LISTS: [&str; 9] = [
    "block_mapping",
    "block_node",
    "block_sequence",
    "document",
    "module",
    "program",
    "source_file",
    "statement_list",
    "stream",
];

/// What the tree lets fold and touches `lines`: first and last line, the
/// longest of those that begin on one line.
pub(crate) fn tree_ranges(
    root: Node<'_>,
    text: &Rope,
    lines: &Range<usize>,
) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut cursor = root.walk();
    'walk: loop {
        let node = cursor.node();
        let (first, last) = (node.start_position().row, last_row(node));
        if first < lines.end {
            if last > first && last >= lines.start {
                if node != root
                    && let Some(range) = range_of(node, text)
                {
                    out.push(range);
                }
                let into = if lines.start > first {
                    let from = Point::new(lines.start, 0);
                    cursor.goto_first_child_for_point(from).is_some()
                } else {
                    cursor.goto_first_child()
                };
                if into {
                    continue;
                }
            }
            if cursor.goto_next_sibling() {
                continue;
            }
        }
        loop {
            if !cursor.goto_parent() {
                break 'walk;
            }
            if cursor.goto_next_sibling() {
                break;
            }
        }
    }
    longest(out)
}

pub(crate) fn longest(mut ranges: Vec<(usize, usize)>) -> Vec<(usize, usize)> {
    ranges.sort_unstable_by_key(|&(first, last)| (first, std::cmp::Reverse(last)));
    ranges.dedup_by_key(|r| r.0);
    ranges
}

/// The last line a node has text on: many end with their line's break.
fn last_row(node: Node<'_>) -> usize {
    let end = node.end_position();
    if end.column == 0 {
        end.row.saturating_sub(1)
    } else {
        end.row
    }
}

fn range_of(node: Node<'_>, text: &Rope) -> Option<(usize, usize)> {
    let kind = node.kind();
    // Python's block begins with its first statement.
    if LISTS.contains(&kind) || (kind == "block" && text.byte(node.start_byte()) != b'{') {
        return None;
    }
    // A statement that is only its `if` folds as the `if` does.
    if node
        .child(0)
        .is_some_and(|c| c.byte_range() == node.byte_range())
    {
        return None;
    }
    let first = node.start_position().row;
    let mut last = last_row(node);
    let mut other = None;
    if ["if", "try", "for", "while"]
        .iter()
        .any(|k| kind.starts_with(k))
    {
        let mut cursor = node.walk();
        other = node
            .children(&mut cursor)
            .find(|c| {
                c.start_position().row > first
                    && ["else", "elif", "except", "catch", "finally"]
                        .iter()
                        .any(|k| c.kind().starts_with(k))
            })
            .map(|c| c.start_position().row);
    }
    match other {
        Some(row) => last = row - 1,
        None if closes(text, last) => last -= 1,
        None => {}
    }
    while last > first && blank(text, last) {
        last -= 1;
    }
    (last > first).then_some((first, last))
}

/// A line that only ends what came before it.
fn closes(text: &Rope, line: usize) -> bool {
    let start: String = text
        .line(line)
        .chars()
        .skip_while(|c| c.is_whitespace())
        .take(5)
        .collect();
    start.starts_with(['}', ']', ')'])
        || start.starts_with("</")
        || ["fi", "done", "esac", "end"].contains(
            &start
                .split(|c: char| !c.is_alphanumeric())
                .next()
                .unwrap_or_default(),
        )
}

fn blank(text: &Rope, line: usize) -> bool {
    text.line(line).chars().all(char::is_whitespace)
}

/// How deep a line is indented, a tab as four; `None` for a blank one.
fn depth(text: &Rope, line: usize) -> Option<usize> {
    let mut depth = 0;
    for c in text.line(line).chars() {
        match c {
            ' ' => depth += 1,
            '\t' => depth += 4,
            c if c.is_whitespace() => {}
            _ => return Some(depth),
        }
    }
    None
}

/// Whether deeper lines follow this one, for a text without a tree.
pub(crate) fn indent_begins(text: &Rope, line: usize) -> bool {
    depth(text, line).is_some_and(|own| {
        (line + 1..text.len_lines())
            .find_map(|l| depth(text, l))
            .is_some_and(|next| next > own)
    })
}

/// Every range of a text without a tree.
pub(crate) fn indent_ranges(text: &Rope) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut open: Vec<(usize, usize)> = Vec::new();
    let mut last = 0;
    for line in 0..text.len_lines() {
        let Some(own) = depth(text, line) else {
            continue;
        };
        while let Some(&(first, d)) = open.last() {
            if d < own {
                break;
            }
            open.pop();
            if last > first {
                out.push((first, last));
            }
        }
        open.push((line, own));
        last = line;
    }
    out.extend(open.iter().filter(|o| last > o.0).map(|o| (o.0, last)));
    out.sort_unstable();
    out
}

#[cfg(test)]
mod tests {
    use crate::buffer::{Buffer, Edit, EditKind};
    use crate::cursor::{Cursor, Cursors, Move};
    use crate::highlight;
    use crate::languages;
    use crate::view::EditorView;

    fn ranges(name: &str, text: &str) -> Vec<(usize, usize)> {
        let buf = Buffer::from_text(text);
        let mut h = highlight::colours(&languages::detect(name), true);
        h.spans(&buf, 0);
        while h.parsing() {
            std::thread::sleep(std::time::Duration::from_millis(1));
            h.spans(&buf, 0);
        }
        h.folds(&buf, &(0..buf.len_lines()))
            .unwrap_or_else(|| super::indent_ranges(buf.rope()))
    }

    fn edit(buf: &mut Buffer, edits: &[(usize, &str, &str)]) {
        let edits = edits
            .iter()
            .map(|&(pos, removed, inserted)| Edit {
                pos,
                removed: removed.into(),
                inserted: inserted.into(),
            })
            .collect();
        buf.apply(edits, EditKind::Other, vec![], vec![]);
    }

    fn numbered(n: usize) -> Buffer {
        let lines: Vec<String> = (0..n).map(|i| format!("line {i}")).collect();
        Buffer::from_text(&lines.join("\n"))
    }

    fn shown(buf: &Buffer) -> Vec<usize> {
        (0..buf.rows()).map(|r| buf.line_at(r)).collect()
    }

    #[test]
    fn what_a_syntax_lets_fold() {
        let rust = "/* a\n b */\nfn f(\n    a: u8,\n) {\n    if a > 1 {\n        g();\n    } else {\n        h();\n    }\n}\n";
        assert_eq!(
            ranges("a.rs", rust),
            [(0, 1), (2, 9), (4, 9), (5, 6), (7, 8)]
        );
        let python = "def f(a):\n    if a:\n        g()\n    else:\n        h()\n\nx = 1\n";
        assert_eq!(ranges("a.py", python), [(0, 4), (1, 2), (3, 4)]);
        let json = "{\n  \"a\": [\n    1\n  ],\n  \"b\": {}\n}\n";
        assert_eq!(ranges("a.json", json), [(0, 4), (1, 2)]);
        let yaml = "a:\n  b: 1\n  c:\n    - 2\n    - 3\nd: 4\n";
        assert_eq!(ranges("a.yaml", yaml), [(0, 4), (2, 4)]);
        let html = "<div>\n  <p>\n    x\n  </p>\n  <script>\n    f(\n      1\n    );\n  </script>\n</div>\n";
        assert_eq!(ranges("a.html", html), [(0, 8), (1, 2), (4, 7), (5, 6)]);
        let sh = "if a; then\n  b\nelse\n  c\nfi\n";
        assert_eq!(ranges("a.sh", sh), [(0, 1), (2, 3)]);
    }

    #[test]
    fn without_a_syntax_the_indentation_says() {
        let text = "a\n  b\n\n    c\n  d\n\ne\nf\n\tg\n";
        assert_eq!(ranges("a.txt", text), [(0, 4), (1, 3), (7, 8)]);
        let buf = Buffer::from_text(text);
        let starts: Vec<usize> = (0..buf.len_lines())
            .filter(|&l| super::indent_begins(buf.rope(), l))
            .collect();
        assert_eq!(starts, [0, 1, 7]);
    }

    #[test]
    fn a_window_of_lines_gives_what_touches_it() {
        let text = "fn f() {\n    1;\n}\n".repeat(100);
        let buf = Buffer::from_text(&text);
        let mut h = highlight::colours(&languages::detect("a.rs"), true);
        h.spans(&buf, 0);
        while h.parsing() {
            std::thread::sleep(std::time::Duration::from_millis(1));
            h.spans(&buf, 0);
        }
        assert_eq!(
            h.folds(&buf, &(151..154)),
            Some(vec![(150, 151), (153, 154)])
        );
    }

    #[test]
    fn hidden_lines_have_no_row_and_the_others_keep_their_numbers() {
        let mut buf = numbered(12);
        buf.fold(&[(1, 3), (5, 9), (6, 7)]);
        assert_eq!(shown(&buf), [0, 1, 4, 5, 10, 11]);
        let rows: Vec<usize> = (0..12).map(|l| buf.row_of(l)).collect();
        assert_eq!(rows, [0, 1, 1, 1, 2, 3, 3, 3, 3, 3, 4, 5]);
        // The one inside is still folded once the one around it opens.
        assert!(buf.unfold(5));
        assert_eq!(shown(&buf), [0, 1, 4, 5, 6, 8, 9, 10, 11]);
        assert!(buf.reveal(7) && !buf.reveal(7));
        assert_eq!(buf.folded(), [(1, 3)]);
        buf.unfold_all();
        assert_eq!(buf.rows(), 12);
    }

    #[test]
    fn cursors_step_over_a_fold() {
        let mut buf = numbered(12);
        buf.fold(&[(1, 3), (5, 9)]);
        let mut c = Cursors::single(buf.line_start(1) + 2);
        let mut lines = Vec::new();
        for mv in [
            Move::Down,
            Move::Down,
            Move::Down,
            Move::Up,
            Move::Up,
            Move::Up,
        ] {
            c.move_all(&buf, mv, false);
            lines.push(buf.char_to_line_col(c.primary().head).0);
        }
        assert_eq!(lines, [4, 5, 10, 5, 4, 1]);
        c.move_all(&buf, Move::PageDown(3), false);
        assert_eq!(buf.char_to_line_col(c.primary().head), (10, 2));
        c.move_all(&buf, Move::PageUp(3), false);
        assert_eq!(buf.char_to_line_col(c.primary().head), (1, 2));
        c.add_cursor_vertical(&buf, true);
        assert_eq!(buf.char_to_line_col(c.list[1].head), (4, 2));
    }

    #[test]
    fn edits_move_a_fold_or_open_it() {
        let folded = |edits: &[(usize, &str, &str)]| {
            let mut buf = numbered(12);
            buf.fold(&[(4, 6)]);
            edit(&mut buf, edits);
            let now = buf.folded();
            buf.undo();
            if !now.is_empty() {
                assert_eq!(buf.folded(), [(4, 6)], "undone: {edits:?}");
                buf.redo();
                assert_eq!(buf.folded(), now, "redone: {edits:?}");
            }
            now
        };
        // Each line is seven chars long with its break.
        assert_eq!(folded(&[(0, "", "a\nb\n")]), [(6, 8)], "above");
        assert_eq!(
            folded(&[(0, "line 0\n", "")]),
            [(3, 5)],
            "a line above gone"
        );
        assert_eq!(folded(&[(28, "", "\n")]), [(5, 7)], "before its first line");
        assert_eq!(
            folded(&[(34, "", "x")]),
            [(4, 6)],
            "typing on its first line"
        );
        assert_eq!(folded(&[(49, "", "x\n")]), [(4, 6)], "below");
        // Two cursors, the fold between them.
        assert_eq!(folded(&[(60, "", "x\n"), (3, "", "y\n")]), [(5, 7)]);
        assert_eq!(
            folded(&[(34, "", "\n")]),
            [],
            "Enter at its first line's end"
        );
        assert_eq!(
            folded(&[(30, "ne 4\nli", "")]),
            [],
            "its first line's end gone"
        );
        assert_eq!(
            folded(&[(44, " 6\nline", "")]),
            [],
            "its last line's end gone"
        );
        assert_eq!(
            folded(&[(0, &numbered(12).text(), "new")]),
            [],
            "all replaced"
        );
    }

    #[test]
    fn folding_from_a_cursor_goes_outwards() {
        let text = "fn f() {\n    if a {\n        g();\n    }\n}\n";
        let mut buf = Buffer::from_text(text);
        let id = egui::Id::new("t");
        let mut v = EditorView::new(id, languages::detect("a.txt"), true, 13.0);
        let mut c = Cursors::single(buf.line_start(2) + 3);
        v.fold_at_cursor(&mut buf, &mut c);
        assert_eq!(buf.folded(), [(1, 2)]);
        assert_eq!(c.primary(), Cursor::at(buf.line_start(1) + 10));
        v.fold_at_cursor(&mut buf, &mut c);
        assert_eq!(buf.folded(), [(0, 3), (1, 2)]);
        assert_eq!(buf.char_to_line_col(c.primary().head), (0, 8));
        v.unfold_at_cursor(&mut buf, &c);
        assert_eq!(buf.folded(), [(1, 2)]);
        v.unfold_all(&mut buf);
        v.fold_all(&mut buf, &mut c);
        assert_eq!(shown(&buf), [0, 4, 5]);
    }
}
