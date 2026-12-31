//! The records a tab holds: a list that grows at the end and is cut at the
//! front. A `Vec` cut by one record moves all the others, two hundred
//! thousand of them for every line of a followed source once the window is
//! full (BUG-0213); here the cut ones are emptied where they are, and their
//! places given back a block at a time.

use crate::parse::Record;

/// How many empty places may wait at the front.
const SLACK: usize = crate::engine::WINDOW / 8;

#[derive(Debug, Clone, Default)]
pub struct Window {
    all: Vec<Record>,
    /// How many of `all`, from the front, are cut.
    gone: usize,
}

impl Window {
    pub fn push(&mut self, r: Record) {
        self.all.push(r);
    }

    pub fn clear(&mut self) {
        self.all.clear();
        self.gone = 0;
    }

    /// Cut the first `n` records.
    pub fn cut(&mut self, n: usize) {
        for r in self.iter_mut().take(n) {
            *r = Record::default();
        }
        self.gone = (self.gone + n).min(self.all.len());
        if self.gone > SLACK {
            self.all.drain(..self.gone);
            self.gone = 0;
        }
    }

    /// Take the first record out.
    pub fn take_first(&mut self) -> Option<Record> {
        let r = self.first_mut().map(std::mem::take);
        self.cut(1);
        r
    }
}

impl std::ops::Deref for Window {
    type Target = [Record];
    fn deref(&self) -> &[Record] {
        &self.all[self.gone..]
    }
}

impl std::ops::DerefMut for Window {
    fn deref_mut(&mut self) -> &mut [Record] {
        &mut self.all[self.gone..]
    }
}

impl Extend<Record> for Window {
    fn extend<T: IntoIterator<Item = Record>>(&mut self, more: T) {
        self.all.extend(more);
    }
}

impl From<Vec<Record>> for Window {
    fn from(all: Vec<Record>) -> Self {
        Self { all, gone: 0 }
    }
}

impl From<Window> for Vec<Record> {
    fn from(mut w: Window) -> Self {
        w.all.drain(..w.gone);
        w.all
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::WINDOW;

    fn rec(line: u64) -> Record {
        Record {
            line,
            ..Default::default()
        }
    }

    #[test]
    fn what_is_cut_is_not_seen_again() {
        let mut w = Window::from((0..10).map(rec).collect::<Vec<_>>());
        w.cut(3);
        assert_eq!((w.len(), w[0].line), (7, 3));
        assert_eq!(w.take_first().map(|r| r.line), Some(3));
        w.push(rec(10));
        let lines: Vec<u64> = Vec::from(w).iter().map(|r: &Record| r.line).collect();
        assert_eq!(lines, [4, 5, 6, 7, 8, 9, 10]);
        let mut w = Window::default();
        assert!(w.take_first().is_none() && w.is_empty());
    }

    /// BUG-0213: a line past a full window costs what a line before it does.
    #[test]
    fn a_full_window_takes_lines_as_fast_as_an_empty_one() {
        let mut w = Window::from((0..WINDOW as u64).map(rec).collect::<Vec<_>>());
        let started = std::time::Instant::now();
        for i in 0..WINDOW as u64 {
            w.push(rec(i));
            w.cut(1);
        }
        assert_eq!(w.len(), WINDOW);
        // Moving the whole window for each line takes minutes here.
        assert!(started.elapsed().as_secs() < 10, "{:?}", started.elapsed());
    }
}
