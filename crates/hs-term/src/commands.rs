//! The commands a shell ran, told by the marks its prompt sends (OSC 133;
//! docs/tools/terminal.md, FEAT-0248): where each one's output is, how long
//! it took and its exit code.
//!
//! The marks: `A` before the prompt, `B` after it, `C` when the command
//! starts, `D;<code>` when it has ended. The grid's own parser drops them,
//! so [`Scanner`] reads the same bytes beside it and [`Commands`] notes the
//! cursor's place at each one.
//!
//! Anything that prints can send a mark, so nothing here is acted on: a
//! forged one gives a wrong line in the gutter and nothing more.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Term, TermMode};
use alacritty_terminal::vte::ansi::Processor;

/// The most commands kept for one terminal.
const MOST: usize = 1000;

/// The grid is fed this much at a time, and keeps this many lines beyond
/// its scrollback meanwhile: a byte makes at most a line, so what is cut
/// afterwards is what scrolled away, counted.
const PIECE: usize = 1024;

/// The longest mark read. Shells add notes of their own after the letter.
const LONGEST_MARK: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    Prompt,
    Input,
    Output,
    End(Option<i32>),
}

/// Finds the marks in a stream that may be cut anywhere.
#[derive(Default)]
pub struct Scanner {
    /// What has been read of a sequence, from its ESC.
    held: Vec<u8>,
}

impl Scanner {
    /// The next mark in `bytes` and how many bytes it ends at.
    pub fn next(&mut self, bytes: &[u8]) -> Option<(usize, Mark)> {
        const HEAD: &[u8] = b"\x1b]133;";
        let mut at = 0;
        while at < bytes.len() {
            if self.held.is_empty() {
                at += bytes[at..].iter().position(|b| *b == 0x1b)?;
            }
            let b = bytes[at];
            at += 1;
            if self.held.len() < HEAD.len() {
                if b == HEAD[self.held.len()] {
                    self.held.push(b);
                } else {
                    self.held.clear();
                    if b == 0x1b {
                        self.held.push(b);
                    }
                }
                continue;
            }
            // BEL ends it, and so does ESC with the backslash after it.
            if b == 0x07 || b == 0x1b {
                let mark = mark_of(&self.held[HEAD.len()..]);
                self.held.clear();
                if b == 0x1b {
                    self.held.push(b);
                }
                if let Some(mark) = mark {
                    return Some((at, mark));
                }
            } else if self.held.len() < LONGEST_MARK {
                self.held.push(b);
            } else {
                self.held.clear();
            }
        }
        None
    }
}

fn mark_of(body: &[u8]) -> Option<Mark> {
    let body = std::str::from_utf8(body).ok()?;
    let mut parts = body.split(';');
    Some(match parts.next()? {
        "A" => Mark::Prompt,
        "B" => Mark::Input,
        "C" => Mark::Output,
        "D" => Mark::End(parts.next().and_then(|c| c.parse().ok())),
        _ => return None,
    })
}

/// A place in everything the terminal has shown, counted from its first
/// line: a line keeps its number while the grid scrolls under it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Place {
    line: i64,
    col: usize,
}

#[derive(Debug, Clone)]
pub struct Command {
    pub id: u64,
    prompt: Place,
    input: Place,
    /// The prompt said where it ends, so `input` is what was typed and not
    /// the prompt's last line with it.
    exact: bool,
    output: Place,
    end: Option<Place>,
    started: Instant,
    /// `None` while it runs.
    pub took: Option<Duration>,
    /// `None` while it runs, and where the shell did not say.
    pub code: Option<i32>,
}

impl Command {
    pub fn running(&self) -> bool {
        self.end.is_none()
    }

    fn places(&mut self) -> impl Iterator<Item = &mut Place> {
        [&mut self.prompt, &mut self.input, &mut self.output]
            .into_iter()
            .chain(self.end.as_mut())
    }
}

/// A command that has just ended, for [`crate::session::Session::on_command`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ended {
    /// The program it ran, without what it was given: arguments can hold a
    /// password, and this goes into a notification. Empty where the prompt
    /// did not say what was typed.
    pub program: String,
    pub took: Duration,
    pub code: Option<i32>,
}

/// Where a command is on the grid, in the grid's own lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub prompt: i32,
    pub input: i32,
    /// The last line of its output, or of the command where it had none.
    pub last: i32,
}

pub struct Commands {
    list: VecDeque<Command>,
    prompt: Option<Place>,
    input: Option<Place>,
    /// Lines that have left the scrollback.
    gone: i64,
    /// The scrollback's length when last looked at.
    history: usize,
    limit: usize,
    /// The grid was resized behind a full-screen program: take its
    /// scrollback as it is found.
    unsure: bool,
    next_id: u64,
}

impl Commands {
    /// For a grid that keeps `scrollback` lines.
    pub fn new<T: EventListener>(term: &mut Term<T>, scrollback: usize) -> Self {
        term.grid_mut().update_history(scrollback + PIECE);
        Self {
            list: VecDeque::new(),
            prompt: None,
            input: None,
            gone: 0,
            history: 0,
            limit: scrollback,
            unsure: false,
            next_id: 1,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &Command> {
        self.list.iter()
    }

    pub fn get(&self, id: u64) -> Option<&Command> {
        self.list.iter().find(|c| c.id == id)
    }

    /// Give `bytes` to the grid, noting the marks in them. What ended is
    /// put in `ended`.
    pub fn feed<T: EventListener>(
        &mut self,
        term: &mut Term<T>,
        parser: &mut Processor,
        scanner: &mut Scanner,
        mut bytes: &[u8],
        ended: &mut Vec<Ended>,
    ) {
        while let Some((end, mark)) = scanner.next(bytes) {
            self.advance(term, parser, &bytes[..end]);
            // A full-screen program's own screen has no commands in it.
            if !term.mode().contains(TermMode::ALT_SCREEN) {
                ended.extend(self.note(term, mark));
            }
            bytes = &bytes[end..];
        }
        self.advance(term, parser, bytes);
    }

    fn advance<T: EventListener>(
        &mut self,
        term: &mut Term<T>,
        parser: &mut Processor,
        bytes: &[u8],
    ) {
        for piece in bytes.chunks(PIECE) {
            parser.advance(term, piece);
            self.settle(term);
        }
    }

    /// Count what scrolled away, and cut the scrollback to its length.
    fn settle<T: EventListener>(&mut self, term: &mut Term<T>) {
        // The other screen has no scrollback, and the shell's is out of
        // reach until the program ends.
        if term.mode().contains(TermMode::ALT_SCREEN) {
            return;
        }
        let mut history = term.history_size();
        if std::mem::take(&mut self.unsure) {
            self.history = history;
        } else if history < self.history {
            // The scrollback was cleared: `clear`, `cls`.
            self.gone += (self.history - history) as i64;
            self.list.retain(Command::running);
        }
        if history > self.limit {
            self.gone += (history - self.limit) as i64;
            let grid = term.grid_mut();
            grid.update_history(self.limit);
            grid.update_history(self.limit + PIECE);
            history = self.limit;
        }
        self.history = history;
        let gone = self.gone;
        while self
            .list
            .front()
            .is_some_and(|c| c.end.is_some_and(|e| e.line < gone))
            || self.list.len() > MOST
        {
            self.list.pop_front();
        }
    }

    fn cursor<T>(&self, term: &Term<T>) -> Place {
        let at = term.grid().cursor.point;
        Place {
            line: self.gone + self.history as i64 + at.line.0 as i64,
            col: at.column.0,
        }
    }

    fn note<T>(&mut self, term: &Term<T>, mark: Mark) -> Option<Ended> {
        let here = self.cursor(term);
        match mark {
            Mark::Prompt => {
                // A command whose end was never told: a shell inside this
                // one has taken over.
                if let Some(c) = self.list.back_mut().filter(|c| c.running()) {
                    c.end = Some(here);
                }
                // The screen was cleared and is written again from here.
                self.list.retain(|c| c.prompt.line < here.line);
                self.prompt = Some(here);
                self.input = None;
            }
            Mark::Input => self.input = Some(here),
            Mark::Output => {
                let prompt = self.prompt.take()?;
                let input = self.input.take();
                self.list.push_back(Command {
                    id: self.next_id,
                    prompt,
                    exact: input.is_some(),
                    input: input.unwrap_or(Place {
                        line: prompt.line.max(here.line - 1),
                        col: 0,
                    }),
                    output: here,
                    end: None,
                    started: Instant::now(),
                    took: None,
                    code: None,
                });
                self.next_id += 1;
            }
            Mark::End(code) => {
                let c = self.list.back_mut().filter(|c| c.running())?;
                let took = c.started.elapsed();
                c.end = Some(here);
                c.took = Some(took);
                c.code = code;
                let c = self.list.back()?;
                let program = if c.exact {
                    program(&self.typed(term, c))
                } else {
                    String::new()
                };
                return Some(Ended {
                    program,
                    took,
                    code,
                });
            }
        }
        None
    }

    fn line_of(&self, line: i64) -> i32 {
        (line - self.gone - self.history as i64) as i32
    }

    /// Where `c` is on the grid; `None` when its prompt has left it.
    pub fn span(&self, c: &Command) -> Option<Span> {
        if c.prompt.line < self.gone {
            return None;
        }
        let last = match c.end {
            // The end is where the next prompt starts.
            Some(e) if e.col == 0 => e.line - 1,
            Some(e) => e.line,
            None => i64::MAX,
        };
        Some(Span {
            prompt: self.line_of(c.prompt.line),
            input: self.line_of(c.input.line),
            last: if last == i64::MAX {
                i32::MAX
            } else {
                self.line_of(last.max(c.input.line))
            },
        })
    }

    /// What was typed, after the prompt's last line where the prompt did
    /// not say where it ends.
    pub fn typed<T>(&self, term: &Term<T>, c: &Command) -> String {
        self.text(term, c.input, c.output).trim().to_string()
    }

    /// What it printed, and whether its beginning is still there.
    pub fn output<T>(&self, term: &Term<T>, c: &Command) -> (String, bool) {
        let end = c.end.unwrap_or_else(|| self.cursor(term));
        (
            self.text(term, c.output, end),
            c.output.line >= self.gone || end <= c.output,
        )
    }

    /// The text from `from` up to, not with, `to`.
    fn text<T>(&self, term: &Term<T>, from: Place, to: Place) -> String {
        let from = from.max(Place {
            line: self.gone,
            col: 0,
        });
        if to <= from || term.mode().contains(TermMode::ALT_SCREEN) {
            return String::new();
        }
        let (line, col) = match to.col {
            0 => (to.line - 1, term.columns() - 1),
            n => (to.line, n - 1),
        };
        let last = term.screen_lines() as i32 - 1;
        let start = Point::new(Line(self.line_of(from.line)), Column(from.col));
        let end = Point::new(Line(self.line_of(line).min(last)), Column(col));
        if end < start {
            return String::new();
        }
        term.bounds_to_string(start, end)
    }

    /// Resize the grid, and keep each command on its lines.
    pub fn resize<T: EventListener, S: Dimensions>(&mut self, term: &mut Term<T>, size: S) {
        if term.mode().contains(TermMode::ALT_SCREEN) {
            // The shell's screen is resized out of sight.
            if size.columns() != term.columns() {
                self.list.clear();
                self.prompt = None;
                self.input = None;
            }
            self.unsure = true;
            term.resize(size);
            return;
        }
        let columns = term.columns();
        if size.columns() == columns {
            term.resize(size);
            self.history = term.history_size();
            return;
        }
        // Other columns wrap the lines anew. What stays the same is which
        // unwrapped line a place is on, counted from the cursor's.
        let before = Unwrapped::of(term);
        let base = self.gone + self.history as i64;
        term.resize(size);
        self.history = term.history_size();
        let after = Unwrapped::of(term);
        let (gone, now, width) = (self.gone, self.history as i64, term.columns());
        let place = |p: &mut Place| {
            let moved = before
                .nth((p.line - base) as i32)
                .and_then(|(nth, rows)| Some((after.line(nth)?, rows)));
            match moved {
                Some((line, rows)) => {
                    let col = rows * columns + p.col;
                    p.line = gone + now + line as i64 + (col / width) as i64;
                    p.col = col % width;
                }
                None => p.line = gone - 1,
            }
        };
        for c in &mut self.list {
            c.places().for_each(place);
        }
        self.prompt.iter_mut().for_each(place);
        self.input.iter_mut().for_each(place);
    }

    /// The command to go to from `current`, or from the newest.
    pub fn step(&self, current: Option<u64>, older: bool) -> Option<u64> {
        let kept = |c: &&Command| self.span(c).is_some();
        match (current, older) {
            (None, true) => self.iter().rev().find(kept),
            (None, false) => None,
            (Some(id), true) => self
                .iter()
                .rev()
                .filter(|c| c.id < id)
                .find(kept)
                // The oldest one stays where it is.
                .or_else(|| self.get(id)),
            (Some(id), false) => self.iter().filter(|c| c.id > id).find(kept),
        }
        .map(|c| c.id)
    }

    /// Scroll so the prompt of `id` is the first line shown.
    pub fn reveal<T: EventListener>(&self, term: &mut Term<T>, id: u64) {
        let Some(span) = self.get(id).and_then(|c| self.span(c)) else {
            return;
        };
        let offset = term.grid().display_offset() as i32;
        term.scroll_display(Scroll::Delta((-span.prompt).max(0) - offset));
    }
}

/// The lines that start an unwrapped line, and which of them the cursor's
/// is.
struct Unwrapped {
    starts: Vec<i32>,
    cursor: usize,
}

impl Unwrapped {
    fn of<T>(term: &Term<T>) -> Self {
        let grid = term.grid();
        let (top, end) = (-(term.history_size() as i32), term.screen_lines() as i32);
        let last = Column(term.columns() - 1);
        let starts: Vec<i32> = (top..end)
            .filter(|l| *l == top || !grid[Line(l - 1)][last].flags.contains(Flags::WRAPLINE))
            .collect();
        let at = grid.cursor.point.line.0;
        let cursor = starts.partition_point(|s| *s <= at).saturating_sub(1);
        Self { starts, cursor }
    }

    /// Which unwrapped line `line` is on, from the cursor's, and how many
    /// rows into it.
    fn nth(&self, line: i32) -> Option<(i64, usize)> {
        let i = self.starts.partition_point(|s| *s <= line).checked_sub(1)?;
        Some((
            i as i64 - self.cursor as i64,
            (line - self.starts[i]) as usize,
        ))
    }

    fn line(&self, nth: i64) -> Option<i32> {
        let i = usize::try_from(self.cursor as i64 + nth).ok()?;
        self.starts.get(i).copied()
    }
}

/// The program a command line runs: no folder, no arguments, and no
/// variable set before it.
fn program(typed: &str) -> String {
    typed
        .split_whitespace()
        .find(|w| !w.contains('=') && !matches!(*w, "&" | "." | "sudo"))
        .map(|w| w.trim_matches(['"', '\'', ';']))
        .and_then(|w| w.rsplit(['/', '\\']).next())
        .unwrap_or_default()
        .chars()
        .take(40)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::term::Config;
    use alacritty_terminal::term::test::TermSize;

    struct Shell {
        term: Term<VoidListener>,
        parser: Processor,
        scanner: Scanner,
        commands: Commands,
        ended: Vec<Ended>,
    }

    impl Shell {
        fn new(cols: usize, rows: usize, scrollback: usize) -> Self {
            let config = Config {
                scrolling_history: scrollback,
                ..Config::default()
            };
            let mut term = Term::new(config, &TermSize::new(cols, rows), VoidListener);
            let commands = Commands::new(&mut term, scrollback);
            Self {
                term,
                parser: Processor::new(),
                scanner: Scanner::default(),
                commands,
                ended: Vec::new(),
            }
        }

        fn print(&mut self, text: &str) {
            self.commands.feed(
                &mut self.term,
                &mut self.parser,
                &mut self.scanner,
                text.as_bytes(),
                &mut self.ended,
            );
        }

        /// The prompt, a command and what it prints.
        fn run(&mut self, typed: &str, output: &str, code: i32) {
            self.print("\x1b]133;A\x07$ \x1b]133;B\x07");
            self.print(&format!("{typed}\r\n\x1b]133;C\x07{output}"));
            self.print(&format!("\x1b]133;D;{code}\x07"));
        }

        fn told(&self) -> Vec<(String, String, Option<i32>)> {
            self.commands
                .iter()
                .map(|c| {
                    (
                        self.commands.typed(&self.term, c),
                        self.commands.output(&self.term, c).0,
                        c.code,
                    )
                })
                .collect()
        }
    }

    fn told(typed: &str, output: &str, code: i32) -> (String, String, Option<i32>) {
        (typed.into(), output.into(), Some(code))
    }

    #[test]
    fn marks_are_found_wherever_the_stream_is_cut() {
        let stream = b"a\x1b]133;A\x07b\x1b]133;D;1;aid=3\x1b\\c\x1b\x1b]133;C\x07\x1b]0;t\x07\x1b]133;D\x07";
        let want = [
            Mark::Prompt,
            Mark::End(Some(1)),
            Mark::Output,
            Mark::End(None),
        ];
        for size in 1..stream.len() {
            let mut scanner = Scanner::default();
            let mut found = Vec::new();
            for mut piece in stream.chunks(size) {
                while let Some((end, mark)) = scanner.next(piece) {
                    found.push(mark);
                    piece = &piece[end..];
                }
            }
            assert_eq!(found, want, "in pieces of {size}");
        }
    }

    #[test]
    fn a_mark_that_never_ends_is_let_go() {
        let mut scanner = Scanner::default();
        let long = [b"\x1b]133;D;".as_slice(), &[b'x'; 5000]].concat();
        assert_eq!(scanner.next(&long), None);
        assert!(scanner.held.len() <= LONGEST_MARK);
        assert_eq!(scanner.next(b"\x1b]133;A\x07"), Some((8, Mark::Prompt)));
    }

    #[test]
    fn each_command_has_its_own_output_and_code() {
        let mut s = Shell::new(40, 10, 100);
        s.run("ls", "one\r\ntwo\r\n", 0);
        s.run("/usr/bin/false --token=abc", "", 1);
        s.run("printf x", "x", 0);
        assert_eq!(
            s.told(),
            [
                told("ls", "one\ntwo", 0),
                told("/usr/bin/false --token=abc", "", 1),
                told("printf x", "x", 0),
            ]
        );
        assert_eq!(s.ended[1].program, "false");
        assert_eq!(s.ended[1].code, Some(1));
    }

    #[test]
    fn a_prompt_that_does_not_say_where_it_ends_still_counts() {
        let mut s = Shell::new(40, 10, 100);
        s.print("\x1b]133;A\x07top\r\n> cat x\r\n\x1b]133;C\x07out\r\n\x1b]133;D;0\x07");
        assert_eq!(s.told(), [told("> cat x", "out", 0)]);
        assert_eq!(s.ended[0].program, "");
    }

    #[test]
    fn a_shell_without_marks_has_no_commands() {
        let mut s = Shell::new(40, 5, 20);
        s.print("$ ls\r\none\r\n$ ");
        // Enter on an empty line: a prompt after a prompt, nothing run.
        s.print("\x1b]133;D;0\x07\x1b]133;A\x07$ \x1b]133;B\x07\r\n");
        s.print("\x1b]133;D;0\x07\x1b]133;A\x07$ \x1b]133;B\x07");
        assert!(s.commands.is_empty());
        assert!(s.ended.is_empty());
    }

    #[test]
    fn output_is_found_after_the_scrollback_is_full() {
        let mut s = Shell::new(40, 5, 50);
        let many: String = (0..5000).map(|i| format!("{i}\r\n")).collect();
        s.run("first", "gone\r\n", 0);
        s.run("many", &many, 0);
        s.run("last", "here\r\n", 0);
        assert_eq!(s.term.history_size(), 50);
        let c: Vec<_> = s.commands.iter().cloned().collect();
        assert_eq!(c.len(), 2, "the first has scrolled away");
        let (text, whole) = s.commands.output(&s.term, &c[0]);
        assert!(!whole);
        assert!(text.ends_with("4998\n4999"), "{text}");
        assert_eq!(
            s.commands.output(&s.term, &c[1]),
            ("here".to_string(), true)
        );
        // Its prompt is out of reach, so a jump passes over it.
        assert_eq!(s.commands.step(None, true), Some(c[1].id));
        assert_eq!(s.commands.step(Some(c[1].id), true), Some(c[1].id));
    }

    #[test]
    fn clearing_the_screen_forgets_what_was_on_it() {
        for clear in [
            "\x1b[H\x1b[2J\x1b[3J",
            "\x1b[H\x1b[J",
            "\x1b[H\x1b[J\x1b[3J",
        ] {
            let mut s = Shell::new(40, 6, 100);
            for i in 0..8 {
                s.run(&format!("c{i}"), "out\r\n", 0);
            }
            s.run("clear", clear, 0);
            s.run("after", "new\r\n", 0);
            let left = s.told();
            assert_eq!(left.last(), Some(&told("after", "new", 0)), "{clear:?}");
            let on_screen = s
                .commands
                .iter()
                .filter(|c| s.commands.span(c).is_some_and(|p| p.prompt >= 0))
                .count();
            assert_eq!(on_screen, 1, "{clear:?}");
        }
    }

    #[test]
    fn commands_stay_on_their_lines_when_the_window_changes() {
        let mut s = Shell::new(40, 8, 100);
        let long = "x".repeat(70);
        for i in 0..6 {
            s.run(&format!("c{i}"), &format!("{long}\r\nend {i}\r\n"), 0);
        }
        let before = s.told();
        for (cols, rows) in [(25, 8), (90, 8), (90, 20), (33, 4), (40, 8)] {
            s.commands.resize(&mut s.term, TermSize::new(cols, rows));
            assert_eq!(s.told(), before, "at {cols} x {rows}");
        }
        s.run("then", "ok\r\n", 0);
        assert_eq!(s.told().last(), Some(&told("then", "ok", 0)));
    }

    #[test]
    fn a_full_screen_program_leaves_the_commands_alone() {
        let mut s = Shell::new(40, 6, 100);
        for i in 0..5 {
            s.run(&format!("c{i}"), "out\r\n", 0);
        }
        let mut before = s.told();
        s.run("vim", "\x1b[?1049h\x1b[H~\r\n\x1b]133;A\x07~\x1b[?1049l", 0);
        before.push(told("vim", "", 0));
        assert_eq!(s.told(), before);
    }

    #[test]
    fn a_jump_puts_the_prompt_first() {
        let mut s = Shell::new(40, 5, 100);
        for i in 0..9 {
            s.run(&format!("c{i}"), "a\r\nb\r\n", 0);
        }
        let newest = s.commands.step(None, true);
        let id = s
            .commands
            .step(newest, true)
            .and_then(|i| s.commands.step(Some(i), true));
        let id = id.expect("three commands back");
        s.commands.reveal(&mut s.term, id);
        let c = s.commands.get(id).expect("kept");
        assert_eq!(s.commands.typed(&s.term, c), "c6");
        let first = -(s.term.grid().display_offset() as i32);
        assert_eq!(s.commands.span(c).map(|p| p.prompt), Some(first));
        assert_eq!(s.commands.step(newest, false), None);
    }

    #[test]
    fn a_notification_names_the_program_and_nothing_it_was_given() {
        for (typed, want) in [
            ("cargo test -p x", "cargo"),
            ("TOKEN=abc ./run.sh --now", "run.sh"),
            ("& 'C:/tools/build.exe' /p", "build.exe"),
            ("sudo apt install x", "apt"),
            ("", ""),
        ] {
            assert_eq!(program(typed), want);
        }
    }
}
