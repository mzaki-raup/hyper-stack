//! Snippets (editor.md §4.3): the LSP grammar's tab stops, placeholders and
//! choices, and the places to visit while one is being filled in.

/// One change of the text: `removed` chars at `pos` gave way to `inserted`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Change {
    pub pos: usize,
    pub removed: usize,
    pub inserted: usize,
}

/// One place of a tab stop, in chars. `open` and `close` count the places
/// as they begin and end in the body, which says what is in what.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Place {
    start: usize,
    end: usize,
    open: usize,
    close: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Stop {
    number: u32,
    places: Vec<Place>,
}

/// A body taken apart: its text, and its stops in the order they are
/// visited, `$0` last.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snippet {
    pub text: String,
    stops: Vec<Stop>,
}

struct Parser<'a> {
    chars: Vec<char>,
    at: usize,
    text: String,
    len: usize,
    stops: Vec<Stop>,
    count: usize,
    /// The first default given for a number: what a bare `$1` repeats.
    defaults: &'a [(u32, String)],
}

impl<'a> Parser<'a> {
    fn run(body: &str, defaults: &'a [(u32, String)]) -> Self {
        let mut p = Self {
            chars: body.chars().collect(),
            at: 0,
            text: String::new(),
            len: 0,
            stops: Vec::new(),
            count: 0,
            defaults,
        };
        p.body(false);
        p
    }

    fn push(&mut self, s: &str) {
        self.text.push_str(s);
        self.len += s.chars().count();
    }

    fn open(&mut self) -> (usize, usize) {
        self.count += 1;
        (self.len, self.count)
    }

    fn close(&mut self, number: u32, (start, open): (usize, usize)) {
        self.count += 1;
        let place = Place {
            start,
            end: self.len,
            open,
            close: self.count,
        };
        match self.stops.iter_mut().find(|s| s.number == number) {
            Some(s) => s.places.push(place),
            None => self.stops.push(Stop {
                number,
                places: vec![place],
            }),
        }
    }

    /// Text up to the end, or to the `}` of the placeholder it is in.
    fn body(&mut self, inside: bool) {
        while let Some(&c) = self.chars.get(self.at) {
            match c {
                '\\' if self.at + 1 < self.chars.len() => {
                    let c = self.chars[self.at + 1];
                    if !matches!(c, '$' | '}' | '\\') {
                        self.push("\\");
                    }
                    self.push(c.encode_utf8(&mut [0; 4]));
                    self.at += 2;
                }
                '}' if inside => return,
                '$' if self.dollar() => {}
                c => {
                    self.push(c.encode_utf8(&mut [0; 4]));
                    self.at += 1;
                }
            }
        }
    }

    fn name(&mut self, from: usize) -> String {
        self.chars[from..]
            .iter()
            .take_while(|c| c.is_ascii_alphanumeric() || **c == '_')
            .collect()
    }

    fn default_of(&self, number: u32) -> String {
        self.defaults
            .iter()
            .find(|d| d.0 == number)
            .map(|d| d.1.clone())
            .unwrap_or_default()
    }

    /// A stop or a variable at `$`; whether there was one.
    fn dollar(&mut self) -> bool {
        let braces = self.chars.get(self.at + 1) == Some(&'{');
        let from = self.at + 1 + usize::from(braces);
        let name = self.name(from);
        let number: Option<u32> = name.parse().ok();
        if name.is_empty() || (number.is_none() && name.starts_with(|c: char| c.is_ascii_digit())) {
            return false;
        }
        let after = from + name.len();
        if !braces {
            self.at = after;
            self.bare(number);
            return true;
        }
        let Some(end) = self.closing(after) else {
            return false;
        };
        match self.chars[after] {
            ':' => {
                let open = self.open();
                self.at = after + 1;
                self.body(true);
                if let Some(n) = number {
                    self.close(n, open);
                }
            }
            '|' => {
                let open = self.open();
                let choices: String = self.chars[after + 1..end].iter().collect();
                let first = choices.split([',', '|']).next().unwrap_or_default();
                self.push(first);
                if let Some(n) = number {
                    self.close(n, open);
                }
            }
            // A transform is not carried out: the stop alone counts.
            _ => self.bare(number),
        }
        self.at = end + 1;
        true
    }

    fn bare(&mut self, number: Option<u32>) {
        // A variable has no value here and leaves nothing.
        if let Some(n) = number {
            let open = self.open();
            let text = self.default_of(n);
            self.push(&text);
            self.close(n, open);
        }
    }

    /// The `}` that ends a placeholder.
    fn closing(&self, mut at: usize) -> Option<usize> {
        let mut depth = 1;
        while let Some(c) = self.chars.get(at) {
            match c {
                '\\' => at += 1,
                '$' if self.chars.get(at + 1) == Some(&'{') => {
                    depth += 1;
                    at += 1;
                }
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(at);
                    }
                }
                _ => {}
            }
            at += 1;
        }
        None
    }
}

impl Snippet {
    /// Take a body apart. Lines after the first get `indent` before them,
    /// and a tab becomes `unit`.
    pub fn parse(body: &str, indent: &str, unit: &str) -> Self {
        let body = body
            .replace("\r\n", "\n")
            .replace('\t', unit)
            .replace('\n', &format!("\n{indent}"));
        // Once for the defaults, as `$1` may stand before `${1:name}`.
        let first = Parser::run(&body, &[]);
        let chars: Vec<char> = first.text.chars().collect();
        let defaults: Vec<(u32, String)> = first
            .stops
            .iter()
            .filter_map(|s| {
                let p = s.places.iter().find(|p| p.end > p.start)?;
                Some((s.number, chars[p.start..p.end].iter().collect()))
            })
            .collect();
        let mut p = Parser::run(&body, &defaults);
        if !p.stops.iter().any(|s| s.number == 0) {
            let open = p.open();
            p.close(0, open);
        }
        p.stops.sort_by_key(|s| (s.number == 0, s.number));
        Self {
            text: p.text,
            stops: p.stops,
        }
    }

    /// Where the cursor goes first.
    pub fn first(&self) -> (usize, usize) {
        let p = self.stops[0].places[0];
        (p.start, p.end)
    }

    /// The visit of a snippet that was put in at `start`; `None` when it
    /// has no more than its last place.
    pub(crate) fn visit(&self, start: usize) -> Option<Visit> {
        if self.stops.len() < 2 {
            return None;
        }
        let mut stops = self.stops.clone();
        for p in stops.iter_mut().flat_map(|s| &mut s.places) {
            p.start += start;
            p.end += start;
        }
        Some(Visit {
            stops,
            at: 0,
            whole: (start, start + self.text.chars().count()),
        })
    }
}

/// A snippet being filled in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Visit {
    stops: Vec<Stop>,
    at: usize,
    whole: (usize, usize),
}

impl Visit {
    /// The places of the stop being filled in.
    pub(crate) fn places(&self) -> Vec<(usize, usize)> {
        let places = &self.stops[self.at].places;
        places.iter().map(|p| (p.start, p.end)).collect()
    }

    /// Whether every one of these positions is in the snippet.
    pub(crate) fn holds(&self, mut at: impl Iterator<Item = usize>) -> bool {
        at.all(|p| self.whole.0 <= p && p <= self.whole.1)
    }

    /// Nothing is left of the snippet: it was undone.
    pub(crate) fn is_gone(&self) -> bool {
        self.whole.0 == self.whole.1
    }

    /// Go to the next stop or the one before; whether there is one.
    pub(crate) fn step(&mut self, forward: bool) -> bool {
        let to = if forward {
            (self.at + 1..self.stops.len()).find(|&i| !self.stops[i].places.is_empty())
        } else {
            (0..self.at)
                .rev()
                .find(|&i| !self.stops[i].places.is_empty())
        };
        self.at = to.unwrap_or(self.at);
        to.is_some()
    }

    /// At its last place there is nothing more to visit.
    pub(crate) fn is_over(&self) -> bool {
        self.at + 1 == self.stops.len()
    }

    /// Move every place with a change of the text; `false` when it was
    /// outside the snippet, which ends the visit.
    pub(crate) fn follow(&mut self, change: Change) -> bool {
        let Change {
            pos,
            removed,
            inserted,
        } = change;
        let gone = pos + removed;
        if pos < self.whole.0 || gone > self.whole.1 {
            return false;
        }
        self.whole.1 = self.whole.1 - removed + inserted;
        // The place being typed in, of those of the stop in turn.
        let typed = self.stops[self.at]
            .places
            .iter()
            .find(|p| p.start <= pos && gone <= p.end)
            .copied();
        for stop in &mut self.stops {
            stop.places.retain_mut(|p| {
                let holds = p.start <= pos && gone <= p.end;
                let around = typed.is_none_or(|t| p.open <= t.open && p.close >= t.close);
                // At its edge, a place grows only by what is typed in it or
                // in a place it is around.
                let at_edge = pos == p.start || pos == p.end;
                if holds && (around || (!at_edge && gone < p.end)) {
                    p.end = p.end - removed + inserted;
                } else if gone <= p.start && typed.is_none_or(|t| p.open > t.open || gone < p.start)
                {
                    p.start = p.start - removed + inserted;
                    p.end = p.end - removed + inserted;
                } else if pos < p.end && gone > p.start {
                    return false;
                }
                true
            });
        }
        !self.stops[self.at].places.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Places = Vec<(usize, usize)>;

    fn stops(body: &str) -> (String, Vec<(u32, Places)>) {
        let s = Snippet::parse(body, "", "  ");
        let stops = s
            .stops
            .iter()
            .map(|s| {
                let places = s.places.iter().map(|p| (p.start, p.end)).collect();
                (s.number, places)
            })
            .collect();
        (s.text, stops)
    }

    #[test]
    fn a_body_is_taken_apart() {
        type Case<'a> = (&'a str, &'a str, &'a [(u32, &'a [(usize, usize)])]);
        let cases: [Case; 11] = [
            ("f($1)$0", "f()", &[(1, &[(2, 2)]), (0, &[(3, 3)])]),
            ("f($1)", "f()", &[(1, &[(2, 2)]), (0, &[(3, 3)])]),
            (
                "${2:b} $0 ${1:a}",
                "b  a",
                &[(1, &[(3, 4)]), (2, &[(0, 1)]), (0, &[(2, 2)])],
            ),
            // Repeated, before and after the one that has the default.
            (
                "$1 ${1:ab} $1",
                "ab ab ab",
                &[(1, &[(0, 2), (3, 5), (6, 8)]), (0, &[(8, 8)])],
            ),
            // One in another.
            (
                "${1:a ${2:b} c}",
                "a b c",
                &[(1, &[(0, 5)]), (2, &[(2, 3)]), (0, &[(5, 5)])],
            ),
            ("${1|x,y|}", "x", &[(1, &[(0, 1)]), (0, &[(1, 1)])]),
            (r"\$1 \} \\ \n", r"$1 } \ \n", &[(0, &[(9, 9)])]),
            ("$TM_X${TM_Y:d}${TM_Z}|", "d|", &[(0, &[(2, 2)])]),
            ("5$ ${ ${1", "5$ ${ ${1", &[(0, &[(9, 9)])]),
            ("${1/a/b/}", "", &[(1, &[(0, 0)]), (0, &[(0, 0)])]),
            (
                "{ ${1:{é\\}} }",
                "{ {é} }",
                &[(1, &[(2, 5)]), (0, &[(7, 7)])],
            ),
        ];
        for (body, text, expected) in cases {
            let expected: Vec<(u32, Places)> =
                expected.iter().map(|(n, p)| (*n, p.to_vec())).collect();
            assert_eq!(stops(body), (text.to_string(), expected), "{body}");
        }
    }

    #[test]
    fn lines_take_the_indentation_of_the_place() {
        let s = Snippet::parse("if $1 {\n\t$0\n}", "    ", "  ");
        assert_eq!(s.text, "if  {\n      \n    }");
    }

    /// Type `text` over the places of the stop in turn, from the last one.
    fn fill(v: &mut Visit, text: &str) -> bool {
        let mut places = v.places();
        places.sort_unstable();
        places.iter().rev().all(|&(s, e)| {
            v.follow(Change {
                pos: s,
                removed: e - s,
                inserted: text.chars().count(),
            })
        })
    }

    #[test]
    fn places_move_with_what_is_typed() {
        // let a = f(a, b);
        let s = Snippet::parse("let ${1:a} = f($1$2, ${3:b});", "", "");
        assert_eq!(s.text, "let a = f(a, b);");
        let mut v = s.visit(100).unwrap();
        assert_eq!(v.places(), [(104, 105), (110, 111)]);
        assert!(fill(&mut v, "name"));
        assert_eq!(v.places(), [(104, 108), (113, 117)]);
        // Directly after the first: empty, and behind what was typed.
        assert!(v.step(true));
        assert_eq!(v.places(), [(117, 117)]);
        assert!(fill(&mut v, "?"));
        assert_eq!(v.places(), [(117, 118)]);
        assert!(v.step(true) && !v.is_over());
        assert_eq!(v.places(), [(120, 121)]);
        // Back, and the first did not grow by what was typed behind it.
        assert!(v.step(false) && v.step(false) && !v.step(false));
        assert_eq!(v.places(), [(104, 108), (113, 117)]);
        assert!(v.step(true) && v.step(true) && v.step(true) && v.is_over());
        assert_eq!(v.places(), [(123, 123)]);
    }

    #[test]
    fn a_place_grows_with_the_one_in_it_and_takes_it_along() {
        let s = Snippet::parse("${1:${2:a}, x}", "", "");
        let mut v = s.visit(0).unwrap();
        v.step(true);
        assert!(fill(&mut v, "long"));
        v.step(false);
        assert_eq!(v.places(), [(0, 7)]);
        // Typed over, the inner one is gone and the last place is next.
        assert!(fill(&mut v, "z"));
        assert!(v.step(true) && v.is_over());
        assert_eq!(v.places(), [(1, 1)]);
    }

    #[test]
    fn a_change_outside_ends_the_visit() {
        let s = Snippet::parse("f($1, $2)", "", "");
        let v = s.visit(10).unwrap();
        let change = |pos, removed, inserted| {
            v.clone().follow(Change {
                pos,
                removed,
                inserted,
            })
        };
        assert!(change(12, 0, 1), "in the stop");
        assert!(change(13, 1, 0), "elsewhere in the snippet");
        assert!(!change(9, 0, 1) && !change(9, 2, 0) && !change(17, 0, 1));
        assert!(Snippet::parse("plain", "", "").visit(0).is_none());
    }
}
