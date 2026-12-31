//! A result as a chart (docs/tools/database.md §7, FEAT-0240): which column
//! is the axis, which are the values, and the picture made of them. The
//! planner and the drawing are `hs_ui::chart`, which Analytics uses too.

use hs_core::Services;
use hs_ui::chart::{self, ColumnKind, Data, Look, Plan};
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::theme::Theme;

use crate::driver::{Column, Row, Value};

/// The rows a chart is made of. More are no better to read, and the
/// picture is drawn every frame.
pub const MOST: usize = 2000;
/// The values ticked before the user picks: one per colour.
const FIRST: usize = 8;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Bar,
    Line,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Choice {
    kind: Kind,
    axis: usize,
    values: Vec<usize>,
}

/// What a picture was made of: the rows read, the filter, the sort and
/// the columns chosen.
type Key = (usize, String, Option<(usize, bool)>, Choice);

struct Made {
    key: Key,
    plan: Plan,
    /// An axis value is there more than once, so its bars lie on one
    /// another.
    repeats: bool,
}

/// One result's chart.
#[derive(Default)]
pub struct ResultChart {
    pub on: bool,
    choice: Choice,
    /// The user chose; until then the columns are picked from the rows.
    picked: bool,
    made: Option<Made>,
}

fn is_number(v: &Value) -> bool {
    matches!(v, Value::Int(_) | Value::Float(_) | Value::Number(_))
}

/// What each column holds, told by its values: a type's name differs from
/// engine to engine.
fn kinds(cols: &[Column], rows: &[Row], order: &[usize]) -> Vec<ColumnKind> {
    let order = &order[..order.len().min(MOST)];
    cols.iter()
        .enumerate()
        .map(|(c, col)| {
            let mut some = false;
            let numbers = order
                .iter()
                .filter_map(|&r| rows.get(r)?.get(c))
                .filter(|v| !v.is_null())
                .all(|v| {
                    some = true;
                    is_number(v)
                });
            let ty = col.type_name.to_lowercase();
            if some && numbers {
                ColumnKind::Decimal
            } else if ty.contains("date") || ty.contains("time") || dates(rows, order, c) {
                ColumnKind::Time
            } else {
                ColumnKind::Text
            }
        })
        .collect()
}

/// Whether every value begins with a day as `2026-12-29`: SQLite keeps its
/// dates as text.
fn dates(rows: &[Row], order: &[usize], c: usize) -> bool {
    let mut some = false;
    order
        .iter()
        .filter_map(|&r| rows.get(r)?.get(c))
        .filter(|v| !v.is_null())
        .all(|v| {
            some = true;
            matches!(v, Value::Text(t) if t.get(..10).is_some_and(|d| {
                chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").is_ok()
            }))
        })
        && some
}

fn is_id(name: &str) -> bool {
    let n = name.to_lowercase();
    n == "id" || n.ends_with("_id")
}

/// The columns to begin with: dates or names along the axis, the numbers
/// as values. A key is a number too, but not one to draw while there is
/// another.
fn first(cols: &[Column], kinds: &[ColumnKind]) -> Choice {
    let at = |k: ColumnKind| kinds.iter().position(|x| *x == k);
    let time = at(ColumnKind::Time);
    let axis = time.or_else(|| at(ColumnKind::Text)).unwrap_or(0);
    let numbers = |ids: bool| -> Vec<usize> {
        (0..cols.len())
            .filter(|&i| kinds[i].is_number() && (ids || !is_id(&cols[i].name)))
            .filter(|&i| i != axis || cols.len() == 1)
            .take(FIRST)
            .collect()
    };
    let mut values = numbers(false);
    if values.is_empty() {
        values = numbers(true);
    }
    Choice {
        kind: if time.is_some() {
            Kind::Line
        } else {
            Kind::Bar
        },
        axis,
        values,
    }
}

fn json(v: &Value) -> serde_json::Value {
    match v {
        Value::Null | Value::Bytes(_) => serde_json::Value::Null,
        Value::Int(i) => (*i).into(),
        Value::Float(f) => (*f).into(),
        Value::Text(t) | Value::Number(t) => t.chars().take(200).collect::<String>().into(),
    }
}

fn plan(
    cols: &[Column],
    kinds: &[ColumnKind],
    rows: &[Row],
    order: &[usize],
    choice: &Choice,
) -> (Plan, bool) {
    // Only the chosen columns, called by their place: two columns of a
    // result can have one name.
    let used: Vec<usize> = std::iter::once(choice.axis)
        .chain(choice.values.iter().copied())
        .collect();
    if choice.values.is_empty() || used.iter().any(|&c| c >= cols.len()) {
        return (Plan::Table(chart::Reason::NoNumbers), false);
    }
    let columns: Vec<chart::Column> = used
        .iter()
        .enumerate()
        .map(|(i, &c)| chart::Column {
            name: i.to_string(),
            title: if cols.iter().filter(|x| x.name == cols[c].name).count() > 1 {
                format!("{} ({})", cols[c].name, c + 1)
            } else {
                cols[c].name.clone()
            },
            kind: kinds[c],
        })
        .collect();
    let taken: Vec<Vec<serde_json::Value>> = order
        .iter()
        .take(MOST)
        .filter_map(|&r| rows.get(r))
        .map(|r| {
            used.iter()
                .map(|&c| r.get(c).map_or(serde_json::Value::Null, json))
                .collect()
        })
        .collect();
    let metrics: Vec<String> = (1..used.len()).map(|i| i.to_string()).collect();
    let viz = serde_json::json!({ "graph.dimensions": ["0"], "graph.metrics": metrics });
    let mut plan = chart::plan(
        &Look {
            display: match choice.kind {
                Kind::Bar => "bar",
                Kind::Line => "line",
            },
            viz: &viz,
        },
        &Data {
            columns: &columns,
            rows: &taken,
        },
    );
    if let Plan::Series(p) = &mut plan {
        p.share_right_axis();
    }
    let repeats = match &plan {
        Plan::Series(p) => p.series.iter().any(|s| {
            let mut seen = std::collections::HashSet::new();
            !s.points.iter().all(|[x, _]| seen.insert(*x as i64))
        }),
        _ => false,
    };
    (plan, repeats)
}

impl ResultChart {
    /// The controls and the picture of the rows shown, in their order.
    #[allow(clippy::too_many_arguments)] // The grid's own list, less its edits.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        s: &Services,
        theme: &Theme,
        cols: &[Column],
        rows: &[Row],
        order: &[usize],
        filter: &str,
        sort: Option<(usize, bool)>,
    ) {
        self.controls(ui, s, theme, cols);
        let fresh = self.made.as_ref().is_some_and(|m| {
            m.key.0 == rows.len() && m.key.1 == filter && m.key.2 == sort && m.key.3 == self.choice
        });
        if !fresh {
            let kinds = kinds(cols, rows, order);
            if !self.picked {
                self.choice = first(cols, &kinds);
            }
            let (plan, repeats) = plan(cols, &kinds, rows, order, &self.choice);
            self.made = Some(Made {
                key: (rows.len(), filter.to_string(), sort, self.choice.clone()),
                plan,
                repeats,
            });
        }
        let Some(made) = &self.made else {
            return;
        };
        if order.len() > MOST {
            let text = s.i18n.t_args(
                "db-chart-most",
                &[
                    ("shown", &MOST.to_string()),
                    ("rows", &order.len().to_string()),
                ],
            );
            form::hint(ui, theme, &text);
        }
        if made.repeats {
            form::hint(ui, theme, &s.t("db-chart-repeats"));
        }
        ui.add_space(form::PANE_GAP);
        match &made.plan {
            Plan::Table(_) => form::note(ui, theme, ph::LIGHTBULB, &s.t("db-chart-none")),
            plan => chart::show(ui, theme, plan),
        }
    }

    fn controls(&mut self, ui: &mut egui::Ui, s: &Services, theme: &Theme, cols: &[Column]) {
        let before = self.choice.clone();
        let name = |c: usize| cols.get(c).map_or(String::new(), |c| c.name.clone());
        ui.add_space(form::PANE_GAP);
        form::centred_row_wrapped(ui, |ui| {
            ui.add_space(form::PANE_GAP);
            let kind = |k: Kind| match k {
                Kind::Bar => (ph::CHART_BAR, s.t("db-chart-bar"), 0),
                Kind::Line => (ph::CHART_LINE, s.t("db-chart-line"), 1),
            };
            let mark =
                |k: Kind| form::Mark::glyph(kind(k).0, Some(hs_ui::palette8::by_index(kind(k).2)));
            hs_ui::toolbar::label(ui, s.t("db-chart-kind"));
            let combo = egui::ComboBox::from_id_salt("db-chart-kind").width(110.0);
            let now = self.choice.kind;
            form::mark_combo(ui, combo, mark(now), kind(now).1, |ui| {
                for k in [Kind::Bar, Kind::Line] {
                    form::mark_selectable_value(ui, &mut self.choice.kind, k, mark(k), kind(k).1);
                }
            });
            ui.add_space(form::OPTION_GAP);
            hs_ui::toolbar::label(ui, s.t("db-chart-axis"));
            form::growing_combo(ui, egui::Id::new("db-chart-axis"))
                .width(180.0)
                .selected_text(name(self.choice.axis))
                .show_ui(ui, |ui| {
                    for i in 0..cols.len() {
                        form::selectable_value(ui, &mut self.choice.axis, i, name(i));
                    }
                });
            ui.add_space(form::OPTION_GAP);
            hs_ui::toolbar::label(ui, s.t("db-chart-values"));
            let text = match self.choice.values.as_slice() {
                [] => s.t("db-chart-pick"),
                [one] => name(*one),
                more => s
                    .i18n
                    .t_args("db-chart-columns", &[("n", &more.len().to_string())]),
            };
            egui::containers::menu::MenuButton::new(format!("{} {text}", ph::LIST_CHECKS))
                .config(
                    egui::containers::menu::MenuConfig::new()
                        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside),
                )
                .ui(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(320.0)
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = form::MENU_ROW_GAP;
                            for i in 0..cols.len() {
                                let mut on = self.choice.values.contains(&i);
                                if ui.checkbox(&mut on, name(i)).changed() {
                                    self.choice.values.retain(|v| *v != i);
                                    if on {
                                        self.choice.values.push(i);
                                        self.choice.values.sort_unstable();
                                    }
                                }
                            }
                        });
                });
        });
        let _ = theme;
        self.picked |= before != self.choice;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn col(name: &str, ty: &str) -> Column {
        Column {
            name: name.into(),
            type_name: ty.into(),
        }
    }

    fn made(cols: &[Column], rows: &[Row]) -> (Choice, Plan, bool) {
        let order: Vec<usize> = (0..rows.len()).collect();
        let kinds = kinds(cols, rows, &order);
        let choice = first(cols, &kinds);
        let (plan, repeats) = plan(cols, &kinds, rows, &order, &choice);
        (choice, plan, repeats)
    }

    /// Names along the axis and the numbers as bars; the key is left out,
    /// and a NULL is a gap rather than a zero.
    #[test]
    fn a_grouped_result_is_bars_by_name() {
        let cols = [
            col("shop_id", "int4"),
            col("shop", "text"),
            col("orders", "int8"),
            col("total", "numeric"),
        ];
        let row = |id, shop: &str, n, total| {
            vec![
                Value::Int(id),
                Value::Text(shop.into()),
                Value::Int(n),
                total,
            ]
        };
        let rows = [
            row(1, "north", 5, Value::Number("10.50".into())),
            row(2, "south", 7, Value::Null),
        ];
        let (choice, plan, repeats) = made(&cols, &rows);
        assert_eq!((choice.kind, choice.axis), (Kind::Bar, 1));
        assert_eq!(choice.values, [2, 3]);
        assert!(!repeats);
        let Plan::Series(p) = plan else {
            panic!("no chart")
        };
        assert_eq!(p.x_labels.unwrap(), ["north", "south"]);
        assert_eq!(p.series[0].points, [[0.0, 5.0], [1.0, 7.0]]);
        assert_eq!(p.series[1].points, [[0.0, 10.5]]);
    }

    #[test]
    fn dates_are_a_line_and_no_numbers_are_no_chart() {
        let cols = [col("day", "DATE"), col("n", "INTEGER"), col("n", "INTEGER")];
        let day = |d: &str, n| vec![Value::Text(d.into()), Value::Int(n), Value::Int(n + 1)];
        let (choice, plan, _) = made(&cols, &[day("2026-01-01", 1), day("2026-01-02", 2)]);
        assert_eq!((choice.kind, choice.axis), (Kind::Line, 0));
        let Plan::Series(p) = plan else {
            panic!("no chart")
        };
        // Two columns of one name are two series.
        assert_eq!(p.series.len(), 2);
        assert_ne!(p.series[0].name, p.series[1].name);

        let words = [vec![Value::Text("a".into())], vec![Value::Null]];
        assert!(!made(&[col("w", "text")], &words).1.is_chart());
        assert!(!made(&cols, &[]).1.is_chart());
        // One count alone is still one bar.
        assert!(
            made(&[col("count", "int8")], &[vec![Value::Int(3)]])
                .1
                .is_chart()
        );
    }

    /// SQLite's dates are text; the small series share the axis drawn at
    /// the right.
    #[test]
    fn text_dates_are_a_line_and_small_series_share_an_axis() {
        let cols = [
            col("day", "TEXT"),
            col("total", ""),
            col("a", ""),
            col("b", ""),
        ];
        let day = |d: &str| {
            let n = [1000, 10, 5].map(Value::Int);
            std::iter::once(Value::Text(d.into())).chain(n).collect()
        };
        let (choice, plan, _) = made(&cols, &[day("2026-01-01"), day("2026-01-02 10:00")]);
        assert_eq!((choice.kind, choice.axis), (Kind::Line, 0));
        let Plan::Series(p) = plan else {
            panic!("no chart")
        };
        assert_eq!(p.right_axis, Some(100.0));
        assert_eq!(
            p.series.iter().map(|s| s.scale).collect::<Vec<_>>(),
            [1.0, 100.0, 100.0]
        );
        let (choice, ..) = made(&cols, &[day("north"), day("2026-01-02")]);
        assert_eq!(choice.kind, Kind::Bar);
    }

    #[test]
    fn a_great_many_rows_are_cut_and_a_repeated_axis_is_told() {
        let cols = [col("k", "text"), col("n", "int8")];
        let rows: Vec<Row> = (0..MOST as i64 + 50)
            .map(|i| vec![Value::Text(format!("k{i}")), Value::Int(i)])
            .collect();
        let (_, plan, repeats) = made(&cols, &rows);
        let Plan::Series(p) = plan else {
            panic!("no chart")
        };
        assert_eq!(p.series[0].points.len(), MOST);
        assert!(!repeats);
        let twice = [
            vec![Value::Text("a".into()), Value::Int(1)],
            vec![Value::Text("a".into()), Value::Int(2)],
        ];
        assert!(made(&cols, &twice).2);
    }
}
