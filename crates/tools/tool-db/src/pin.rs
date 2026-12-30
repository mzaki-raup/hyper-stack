//! A result pinned beside the runs after it, and what changed since
//! (docs/tools/database.md, FEAT-0243). The rows are matched by
//! `compare::walk`, as the data compare's are.

use std::sync::Arc;

use hs_core::Services;
use hs_core::runtime::Offload;
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::table::{ColumnSpec, DataTable, TableState};
use hs_ui::theme::Theme;

use crate::compare::{self, Side, Step};
use crate::driver::{Column, Row};
use crate::runner::ResultSet;

/// The most rows of a result that can be pinned or compared: both are held
/// in memory.
pub const MOST: usize = 20_000;
/// The most characters of one value a line shows.
const VALUE: usize = 120;

/// One row that is not the same in both.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub side: Side,
    pub key: String,
    pub what: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outcome {
    pub lines: Vec<Line>,
    pub same: usize,
    /// Columns only the pinned result has, and only the new one.
    pub gone: Vec<String>,
    pub came: Vec<String>,
    /// Some rows of one result have the same key.
    pub shared_keys: bool,
}

impl Outcome {
    fn count(&self, side: Side) -> usize {
        self.lines.iter().filter(|l| l.side == side).count()
    }
}

/// The columns' names, a repeated one told apart by its turn.
pub fn labels(cols: &[Column]) -> Vec<String> {
    let mut seen = std::collections::HashMap::new();
    cols.iter()
        .map(|c| {
            let n = seen.entry(c.name.as_str()).or_insert(0usize);
            *n += 1;
            match *n {
                1 => c.name.clone(),
                n => format!("{} ({n})", c.name),
            }
        })
        .collect()
}

fn shown(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars();
    for c in chars.by_ref().take(VALUE) {
        match c {
            '\u{0}' => out.push_str("NULL"),
            '\u{1f}' => out.push_str(" · "),
            c if c.is_whitespace() => out.push(' '),
            c => out.push(c),
        }
    }
    if chars.next().is_some() {
        out.push('…');
    }
    out
}

/// What changed from the pinned rows to the new ones, their rows matched by
/// the `key` columns.
pub fn compare(old: (&[Column], &[Row]), new: (&[Column], &[Row]), key: &[String]) -> Outcome {
    let (old_names, new_names) = (labels(old.0), labels(new.0));
    let place = |names: &[String], n: &String| names.iter().position(|x| x == n);
    // The columns both have, in the new result's order.
    let both: Vec<(&String, usize, usize)> = new_names
        .iter()
        .enumerate()
        .filter_map(|(i, n)| Some((n, place(&old_names, n)?, i)))
        .collect();
    let sample = |rows: &[Row], at: &dyn Fn(&(&String, usize, usize)) -> usize| {
        rows.iter()
            .map(|r| {
                let text = |c| r.get(c).map(compare::text).unwrap_or_default();
                let values: Vec<String> = both.iter().map(|b| text(at(b))).collect();
                let keys: Vec<String> = both
                    .iter()
                    .zip(&values)
                    .filter(|(b, _)| key.contains(b.0))
                    .map(|(_, v)| v.clone())
                    .collect();
                (compare::row_key(&keys), values)
            })
            .collect::<Vec<_>>()
    };
    let olds = sample(old.1, &|b| b.1);
    let news = sample(new.1, &|b| b.2);
    let repeats = |rows: &[(String, Vec<String>)]| {
        let mut seen = std::collections::HashSet::with_capacity(rows.len());
        !rows.iter().all(|(k, _)| seen.insert(k.as_str()))
    };
    let mut out = Outcome {
        shared_keys: repeats(&olds) || repeats(&news),
        gone: old_names
            .iter()
            .filter(|n| !new_names.contains(n))
            .cloned()
            .collect(),
        came: new_names
            .iter()
            .filter(|n| !old_names.contains(n))
            .cloned()
            .collect(),
        ..Default::default()
    };
    let whole = |values: &[String]| {
        both.iter()
            .zip(values)
            .filter(|(b, _)| !key.contains(b.0))
            .map(|(b, v)| format!("{}: {}", b.0, shown(v)))
            .collect::<Vec<_>>()
            .join(" · ")
    };
    for step in compare::walk(&news, &olds) {
        let (side, row, what) = match step {
            Step::Source(i) => (Side::New, &news[i], whole(&news[i].1)),
            Step::Target(j) => (Side::Missing, &olds[j], whole(&olds[j].1)),
            Step::Both(i, j) if news[i].1 == olds[j].1 => {
                out.same += 1;
                continue;
            }
            Step::Both(i, j) => {
                let changes: Vec<String> = both
                    .iter()
                    .zip(olds[j].1.iter().zip(&news[i].1))
                    .filter(|(_, (a, b))| a != b)
                    .map(|(c, (a, b))| format!("{}: {} → {}", c.0, shown(a), shown(b)))
                    .collect();
                (Side::Differs, &news[i], changes.join(" · "))
            }
        };
        out.lines.push(Line {
            side,
            key: shown(&row.0),
            what,
        });
    }
    out
}

/// What the compare was made of: the run, the result's place, the key.
type Key = (u64, usize, Vec<String>);

/// What the compare's own buttons asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    Unpin,
    PinThis,
}

pub struct Pinned {
    /// When it was pinned, local time.
    at: String,
    cols: Arc<Vec<Column>>,
    rows: Arc<Vec<Row>>,
    limited: bool,
    /// Its own place among the results, until the next run.
    pub here: Option<usize>,
    /// The compare is in the grid's place.
    pub comparing: bool,
    key: Vec<String>,
    /// The user chose the key; until then it is the table's own.
    picked: bool,
    making: Option<(Key, Offload<Outcome>)>,
    made: Option<(Key, Outcome, Vec<Vec<String>>)>,
    table: TableState,
}

impl Pinned {
    /// `r`, the result at `here`; `None` when it is too large to keep.
    pub fn new(r: &ResultSet, here: usize) -> Option<Pinned> {
        (r.rows.len() <= MOST).then(|| Pinned {
            at: chrono::Local::now().format("%H:%M:%S").to_string(),
            cols: Arc::new(r.columns.clone()),
            rows: Arc::new(r.rows.clone()),
            limited: r.summary.as_ref().is_some_and(|x| x.limited),
            here: Some(here),
            comparing: false,
            key: Vec::new(),
            picked: false,
            making: None,
            made: None,
            table: TableState::default(),
        })
    }

    /// The compare with `r`, the result at `i` of `run`. `known` are the
    /// table's key columns in `r`, where they are known.
    #[allow(clippy::too_many_arguments)] // The chart's own list, with the key.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        s: &Services,
        theme: &Theme,
        run: u64,
        i: usize,
        r: &ResultSet,
        known: Option<&[usize]>,
    ) -> Option<Ask> {
        let new_names = labels(&r.columns);
        let old_names = labels(&self.cols);
        let both: Vec<String> = new_names
            .iter()
            .filter(|n| old_names.contains(n))
            .cloned()
            .collect();
        if self.picked {
            self.key.retain(|k| both.contains(k));
        } else {
            let own: Option<Vec<String>> = known.map(|k| {
                k.iter()
                    .filter_map(|&c| new_names.get(c))
                    .filter(|n| both.contains(n))
                    .cloned()
                    .collect()
            });
            // A key is whole or it is none.
            self.key = own
                .filter(|o| known.is_some_and(|k| k.len() == o.len()))
                .unwrap_or_default();
        }
        let ask = self.controls(ui, s, theme, &both);
        ui.add_space(form::PANE_GAP);
        if r.rows.len() > MOST {
            let text = s
                .i18n
                .t_args("db-pin-too-large", &[("most", &MOST.to_string())]);
            form::note(ui, theme, ph::WARNING, &text);
            return ask;
        }
        if self.key.is_empty() {
            let id = if both.is_empty() {
                "db-pin-no-columns"
            } else {
                "db-pin-pick-key"
            };
            form::note(ui, theme, ph::LIGHTBULB, &s.t(id));
            return ask;
        }
        if r.running {
            ui.spinner();
            return ask;
        }
        self.bring_up_to_date(s, (run, i, self.key.clone()), r);
        let Some((_, out, rows)) = &self.made else {
            ui.spinner();
            return ask;
        };
        let n = |x: usize| x.to_string();
        form::hint(
            ui,
            theme,
            &s.i18n.t_args(
                "db-pin-counts",
                &[
                    ("added", &n(out.count(Side::New))),
                    ("removed", &n(out.count(Side::Missing))),
                    ("changed", &n(out.count(Side::Differs))),
                    ("same", &n(out.same)),
                ],
            ),
        );
        for (names, id) in [(&out.gone, "db-pin-gone"), (&out.came, "db-pin-came")] {
            if !names.is_empty() {
                let text = s.i18n.t_args(id, &[("columns", &names.join(", "))]);
                form::hint(ui, theme, &text);
            }
        }
        if out.shared_keys {
            form::hint(ui, theme, &s.t("db-pin-shared-keys"));
        }
        if self.limited || r.summary.as_ref().is_some_and(|x| x.limited) {
            form::hint(ui, theme, &s.t("db-pin-limited"));
        }
        ui.add_space(form::PANE_GAP);
        let columns = [
            ColumnSpec::new(s.t("db-pin-h-change"), 110.0),
            ColumnSpec::new(s.t("db-cmp-h-key"), 200.0),
            ColumnSpec::new(s.t("db-pin-h-what"), 560.0),
        ];
        let empty = s.t("db-pin-same");
        let colour = |row: usize, col: usize| {
            let side = out.lines.get(row).filter(|_| col == 0)?.side;
            Some(match side {
                Side::New => theme.success,
                Side::Missing => theme.error,
                Side::Differs => theme.warning,
            })
        };
        DataTable {
            theme,
            columns: &columns,
            rows,
            row_height: hs_ui::table::ROW_HEIGHT,
            show_filter: false,
            copy_row_label: &s.t("db-copy-row"),
            built_in_menu: true,
            row_icons: None,
            empty_hint: Some(&empty),
        }
        .show_coloured(ui, &mut self.table, &colour);
        ask
    }

    /// Work the compare out again when what it was made of is another run,
    /// result or key.
    fn bring_up_to_date(&mut self, s: &Services, want: Key, r: &ResultSet) {
        if self.made.as_ref().is_some_and(|m| m.0 == want) {
            return;
        }
        if let Some((key, work)) = &self.making
            && *key == want
        {
            if let Some(out) = work.take() {
                let rows = out
                    .lines
                    .iter()
                    .map(|l| {
                        let word = match l.side {
                            Side::New => "db-pin-added",
                            Side::Missing => "db-pin-removed",
                            Side::Differs => "db-pin-changed",
                        };
                        vec![s.t(word), l.key.clone(), l.what.clone()]
                    })
                    .collect();
                self.made = Some((want, out, rows));
                self.making = None;
                self.table.selected = None;
            }
            return;
        }
        self.made = None;
        let (cols, rows) = (self.cols.clone(), self.rows.clone());
        let (new_cols, new_rows) = (r.columns.clone(), r.rows.clone());
        let key = want.2.clone();
        let work = s
            .runtime
            .offload(move || compare((&cols, &rows), (&new_cols, &new_rows), &key));
        self.making = Some((want, work));
    }

    fn controls(
        &mut self,
        ui: &mut egui::Ui,
        s: &Services,
        theme: &Theme,
        both: &[String],
    ) -> Option<Ask> {
        let mut ask = None;
        ui.add_space(form::PANE_GAP);
        form::centred_row_wrapped(ui, |ui| {
            ui.add_space(form::PANE_GAP);
            hs_ui::toolbar::label(
                ui,
                s.i18n.t_args(
                    "db-pin-since",
                    &[("time", &self.at), ("rows", &self.rows.len().to_string())],
                ),
            );
            ui.add_space(form::OPTION_GAP);
            hs_ui::toolbar::label(ui, s.t("db-pin-key"));
            let text = match self.key.as_slice() {
                [] => s.t("db-chart-pick"),
                [one] => one.clone(),
                more => s
                    .i18n
                    .t_args("db-chart-columns", &[("n", &more.len().to_string())]),
            };
            egui::containers::menu::MenuButton::new(format!("{} {text}", ph::KEY))
                .config(
                    egui::containers::menu::MenuConfig::new()
                        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside),
                )
                .ui(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(320.0)
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = form::MENU_ROW_GAP;
                            for name in both {
                                let mut on = self.key.contains(name);
                                if ui.checkbox(&mut on, name).changed() {
                                    self.picked = true;
                                    self.key.retain(|k| k != name);
                                    if on {
                                        self.key.push(name.clone());
                                    }
                                }
                            }
                        });
                });
            ui.add_space(form::OPTION_GAP);
            if form::button(ui, theme, ph::PUSH_PIN, &s.t("db-pin-this")).clicked() {
                ask = Some(Ask::PinThis);
            }
            if form::button(ui, theme, ph::PUSH_PIN_SLASH, &s.t("db-unpin")).clicked() {
                ask = Some(Ask::Unpin);
            }
        });
        ask
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver::Value::{self, Int, Null, Text};

    fn cols(names: &[&str]) -> Vec<Column> {
        names
            .iter()
            .map(|n| Column {
                name: n.to_string(),
                type_name: String::new(),
            })
            .collect()
    }

    fn t(s: &str) -> Value {
        Text(s.into())
    }

    fn told(o: &Outcome) -> Vec<(Side, &str, &str)> {
        o.lines
            .iter()
            .map(|l| (l.side, l.key.as_str(), l.what.as_str()))
            .collect()
    }

    #[test]
    fn rows_are_matched_by_the_key_and_each_change_says_before_and_after() {
        let c = cols(&["id", "status"]);
        // As a server sends them: 9 before 10.
        let old: Vec<Row> = vec![
            vec![Int(8), t("new")],
            vec![Int(9), t("new")],
            vec![Int(10), Null],
        ];
        let new: Vec<Row> = vec![
            vec![Int(9), t("paid")],
            vec![Int(10), t("")],
            vec![Int(11), t("new")],
        ];
        let o = compare((&c, &old), (&c, &new), &["id".into()]);
        assert_eq!(
            told(&o),
            [
                (Side::Differs, "9", "status: new → paid"),
                (Side::Differs, "10", "status: NULL → "),
                (Side::New, "11", "status: new"),
                (Side::Missing, "8", "status: new"),
            ]
        );
        assert_eq!(o.same, 0);
        assert!(!o.shared_keys);
    }

    #[test]
    fn a_changed_column_list_compares_what_both_have() {
        let old: Vec<Row> = vec![vec![Int(1), t("a"), t("x")]];
        let new: Vec<Row> = vec![vec![t("x"), Int(7), Int(1)]];
        let o = compare(
            (&cols(&["id", "name", "note"]), &old),
            (&cols(&["note", "total", "id"]), &new),
            &["id".into()],
        );
        assert!(o.lines.is_empty(), "{:?}", o.lines);
        assert_eq!(o.same, 1);
        assert_eq!(o.gone, ["name"]);
        assert_eq!(o.came, ["total"]);
    }

    #[test]
    fn rows_that_share_a_key_are_paired_in_order_and_said_so() {
        let c = cols(&["day", "n"]);
        let old: Vec<Row> = vec![vec![t("mon"), Int(1)], vec![t("mon"), Int(2)]];
        let new: Vec<Row> = vec![
            vec![t("mon"), Int(1)],
            vec![t("mon"), Int(3)],
            vec![t("mon"), Int(4)],
        ];
        let o = compare((&c, &old), (&c, &new), &["day".into()]);
        assert_eq!(
            told(&o),
            [
                (Side::Differs, "mon", "n: 2 → 3"),
                (Side::New, "mon", "n: 4")
            ]
        );
        assert!(o.shared_keys);
    }

    #[test]
    fn a_key_of_two_columns_and_two_columns_of_one_name() {
        let c = cols(&["a", "b", "b"]);
        assert_eq!(labels(&c), ["a", "b", "b (2)"]);
        let old: Vec<Row> = vec![vec![Int(1), Int(2), t("x")]];
        let new: Vec<Row> = vec![vec![Int(1), Int(2), t("y")]];
        let o = compare((&c, &old), (&c, &new), &["a".into(), "b".into()]);
        assert_eq!(told(&o), [(Side::Differs, "1 · 2", "b (2): x → y")]);
    }

    #[test]
    fn a_result_too_large_is_not_pinned() {
        let big = ResultSet {
            rows: vec![vec![Null]; MOST + 1],
            ..Default::default()
        };
        assert!(Pinned::new(&big, 0).is_none());
    }
}
