//! A card's chart (docs/tools/analytics.md §4.4). The planner and the
//! drawing are `hs_ui::chart`, shared with Database (FEAT-0240); this hands
//! them the card's settings.

use serde_json::Value;

pub use hs_ui::chart::*;

use crate::provider::{Card, Table};

fn look(card: &Card) -> Look<'_> {
    Look {
        display: &card.display,
        viz: &card.viz,
    }
}

/// A result cell as the card formats it.
pub fn value_text(card: &Card, column: &Column, v: &Value) -> String {
    hs_ui::chart::value_text(&look(card), column, v)
}

/// What a card's display and a result make: the drawing, or the table with
/// the reason there is none.
pub fn plan(card: &Card, table: &Table) -> Plan {
    hs_ui::chart::plan(
        &look(card),
        &Data {
            columns: &table.columns,
            rows: &table.rows,
        },
    )
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::provider::Kind;

    fn col(name: &str, kind: ColumnKind) -> Column {
        Column {
            name: name.into(),
            title: name.to_uppercase(),
            kind,
        }
    }

    fn card(display: &str, viz: Value) -> Card {
        Card {
            id: "1".into(),
            kind: Kind::Question,
            name: "q".into(),
            description: String::new(),
            display: display.into(),
            native_sql: None,
            database: String::new(),
            params: Vec::new(),
            viz,
        }
    }

    /// month, count, revenue
    fn by_month() -> Table {
        Table {
            columns: vec![
                col("month", ColumnKind::Time),
                col("count", ColumnKind::Integer),
                col("revenue", ColumnKind::Decimal),
            ],
            rows: vec![
                vec![json!("2026-01-01T00:00:00Z"), json!(12), json!(100.5)],
                vec![json!("2026-02-01T00:00:00Z"), json!(15), json!(120.25)],
                vec![json!("2026-03-01T00:00:00Z"), json!(9), json!(80)],
            ],
            ..Table::default()
        }
    }

    #[test]
    fn a_cell_is_formatted_by_its_columns_type() {
        assert_eq!(cell_text(ColumnKind::Integer, &json!(1200)), "1200");
        assert_eq!(cell_text(ColumnKind::Decimal, &json!(3.5)), "3.5");
        assert_eq!(cell_text(ColumnKind::Decimal, &json!(2.0)), "2");
        assert_eq!(cell_text(ColumnKind::Decimal, &json!(1234.5678)), "1234.57");
        assert_eq!(
            cell_text(ColumnKind::Time, &json!("2026-01-01T00:00:00Z")),
            "2026-01-01"
        );
        assert_eq!(
            cell_text(ColumnKind::Time, &json!("2026-01-01T08:30:15.000+02:00")),
            "2026-01-01 08:30:15"
        );
        assert_eq!(cell_text(ColumnKind::Bool, &json!(true)), "true");
        assert_eq!(cell_text(ColumnKind::Text, &Value::Null), "");
        assert_eq!(cell_text(ColumnKind::Text, &json!("hi")), "hi");
    }

    #[test]
    fn a_currency_column_is_grouped_and_a_percent_is_a_percent() {
        // The key is a JSON array written as a string, as Metabase stores it.
        let viz = json!({ "column_settings": {
            "[\"name\",\"TOTAL\"]": { "number_style": "currency", "currency": "USD" },
            "[\"name\",\"SHARE\"]": { "number_style": "percent", "decimals": 1 }
        }});
        let card = card("table", viz);
        let total = col("TOTAL", ColumnKind::Decimal);
        assert_eq!(value_text(&card, &total, &json!(1234.567)), "$1,234.57");
        assert_eq!(value_text(&card, &total, &json!(-50)), "-$50.00");
        assert_eq!(value_text(&card, &total, &json!(0)), "$0.00");
        let share = col("SHARE", ColumnKind::Decimal);
        assert_eq!(value_text(&card, &share, &json!(0.125)), "12.5%");
        // A column without settings reads as it did.
        let plain = col("PLAIN", ColumnKind::Decimal);
        assert_eq!(value_text(&card, &plain, &json!(1234.5)), "1234.5");
    }

    #[test]
    fn the_cards_own_series_colour_wins() {
        let viz = json!({ "series_settings": {
            "count": { "color": "#509EE3" },
            "revenue": { "color": "#88AF26" }
        }});
        let Plan::Series(p) = plan(&card("line", viz), &by_month()) else {
            panic!("a series plan");
        };
        assert_eq!(p.series[0].colour, Some([0x50, 0x9E, 0xE3]));
        assert_eq!(p.series[1].colour, Some([0x88, 0xAF, 0x26]));
        assert_eq!(hex_colour("#509EE3"), Some([0x50, 0x9E, 0xE3]));
        assert_eq!(hex_colour("nope"), None);
    }

    #[test]
    fn a_series_far_below_the_others_gets_a_right_axis() {
        let t = Table {
            columns: vec![
                col("day", ColumnKind::Text),
                col("big", ColumnKind::Decimal),
                col("small", ColumnKind::Decimal),
            ],
            rows: vec![
                vec![json!("a"), json!(1000), json!(10)],
                vec![json!("b"), json!(2000), json!(12)],
            ],
            ..Table::default()
        };
        let Plan::Series(p) = plan(&card("line", Value::Null), &t) else {
            panic!("a series plan");
        };
        assert!(!p.series[0].right, "the big one keeps the left axis");
        assert_eq!(p.series[0].scale, 1.0);
        assert!(p.series[1].right, "the small one moves right");
        assert_eq!(p.series[1].scale, 2000.0 / 12.0);
    }

    #[test]
    fn a_line_has_a_point_per_row_and_the_months_as_labels() {
        let Plan::Series(p) = plan(&card("line", Value::Null), &by_month()) else {
            panic!("a series plan");
        };
        assert_eq!(p.series.len(), 2, "count and revenue");
        assert_eq!(p.series[0].name, "COUNT");
        assert_eq!(p.series[0].kind, SeriesKind::Line);
        assert_eq!(p.series[0].points, [[0.0, 12.0], [1.0, 15.0], [2.0, 9.0]]);
        assert_eq!(
            p.x_labels.as_deref(),
            Some(
                &[
                    "2026-01-01".to_string(),
                    "2026-02-01".into(),
                    "2026-03-01".into()
                ][..]
            )
        );
        assert!(!p.stacked && !p.horizontal);
    }

    #[test]
    fn the_cards_own_dimensions_and_metrics_choose_the_columns() {
        let viz = json!({ "graph.dimensions": ["month"], "graph.metrics": ["revenue"] });
        let Plan::Series(p) = plan(&card("bar", viz), &by_month()) else {
            panic!("a series plan");
        };
        assert_eq!(p.series.len(), 1);
        assert_eq!(p.series[0].name, "REVENUE");
        assert_eq!(p.series[0].kind, SeriesKind::Bar);
        assert_eq!(p.series[0].points[1], [1.0, 120.25]);
    }

    #[test]
    fn a_second_dimension_splits_one_metric_into_series_and_stacks_on_request() {
        let t = Table {
            columns: vec![
                col("cat", ColumnKind::Text),
                col("region", ColumnKind::Text),
                col("n", ColumnKind::Integer),
            ],
            rows: vec![
                vec![json!("a"), json!("east"), json!(1)],
                vec![json!("a"), json!("west"), json!(2)],
                vec![json!("b"), json!("east"), json!(3)],
            ],
            ..Table::default()
        };
        let viz = json!({ "graph.dimensions": ["cat", "region"], "graph.metrics": ["n"],
                          "stackable.stack_type": "stacked" });
        let Plan::Series(p) = plan(&card("bar", viz), &t) else {
            panic!("a series plan");
        };
        let names: Vec<&str> = p.series.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["east", "west"]);
        assert_eq!(p.series[0].points, [[0.0, 1.0], [1.0, 3.0]]);
        assert_eq!(p.series[1].points, [[0.0, 2.0]]);
        assert!(p.stacked);
        // A row chart lies down, the first category at the top.
        let Plan::Series(r) = plan(&card("row", Value::Null), &t) else {
            panic!("a series plan");
        };
        assert!(r.horizontal);
        assert_eq!(
            r.x_labels.as_deref(),
            Some(&["b".to_string(), "a".into()][..])
        );
        let east = r.series.iter().find(|s| s.name == "N").expect("a series");
        assert_eq!(
            east.points[0],
            [1.0, 1.0],
            "a is last in the list, so lowest"
        );
    }

    #[test]
    fn a_scatter_with_numeric_x_has_no_labels() {
        let t = Table {
            columns: vec![col("x", ColumnKind::Decimal), col("y", ColumnKind::Decimal)],
            rows: vec![vec![json!(1.5), json!(2.5)], vec![json!(3), json!(1)]],
            ..Table::default()
        };
        let Plan::Series(p) = plan(&card("scatter", Value::Null), &t) else {
            panic!("a series plan");
        };
        assert!(p.x_labels.is_none());
        assert_eq!(p.series[0].kind, SeriesKind::Scatter);
        assert_eq!(p.series[0].points, [[1.5, 2.5], [3.0, 1.0]]);
    }

    #[test]
    fn a_combos_series_follow_their_settings_else_bars_then_lines() {
        let viz = json!({ "series_settings": { "revenue": { "display": "line" } } });
        let Plan::Series(p) = plan(&card("combo", viz), &by_month()) else {
            panic!("a series plan");
        };
        assert_eq!(
            p.series[0].kind,
            SeriesKind::Bar,
            "no choice, first is bars"
        );
        assert_eq!(p.series[1].kind, SeriesKind::Line);
    }

    #[test]
    fn a_pie_has_slices_that_add_to_a_hundred_percent() {
        let t = Table {
            columns: vec![col("cat", ColumnKind::Text), col("n", ColumnKind::Integer)],
            rows: vec![
                vec![json!("a"), json!(30)],
                vec![json!("b"), json!(10)],
                vec![json!("c"), json!(0)],
                vec![json!("d"), Value::Null],
            ],
            ..Table::default()
        };
        let Plan::Pie(s) = plan(&card("pie", Value::Null), &t) else {
            panic!("a pie");
        };
        assert_eq!(s.len(), 2, "zero and empty are not slices");
        assert_eq!(s[0].percent, 75.0);
        assert!((s.iter().map(|x| x.percent).sum::<f64>() - 100.0).abs() < 1e-9);
    }

    #[test]
    fn a_scalar_shows_the_last_value_and_a_smart_scalar_its_change() {
        let t = Table {
            columns: vec![col("total", ColumnKind::Integer)],
            rows: vec![vec![json!(80)], vec![json!(100)]],
            ..Table::default()
        };
        let Plan::Scalar(s) = plan(&card("scalar", Value::Null), &t) else {
            panic!("a scalar");
        };
        assert_eq!((s.title.as_str(), s.value.as_str()), ("TOTAL", "100"));
        assert!(s.change.is_none());
        let Plan::Scalar(m) = plan(&card("smartscalar", Value::Null), &t) else {
            panic!("a scalar");
        };
        assert_eq!(
            m.change,
            Some(Change {
                text: "+25%".into(),
                up: true
            })
        );
    }

    #[test]
    fn a_progress_bar_needs_its_goal_else_it_is_a_scalar() {
        let t = Table {
            columns: vec![col("n", ColumnKind::Integer)],
            rows: vec![vec![json!(40)]],
            ..Table::default()
        };
        let with = card("progress", json!({ "progress.goal": 100 }));
        assert!(matches!(
            plan(&with, &t),
            Plan::Progress { value, goal, .. } if value == 40.0 && goal == 100.0
        ));
        assert!(matches!(
            plan(&card("progress", Value::Null), &t),
            Plan::Scalar(_)
        ));
    }

    #[test]
    fn what_is_not_drawn_is_the_table_with_its_reason() {
        let t = by_month();
        assert_eq!(
            plan(&card("table", Value::Null), &t),
            Plan::Table(Reason::IsTable)
        );
        assert_eq!(
            plan(&card("map", Value::Null), &t),
            Plan::Table(Reason::NotDrawn)
        );
        assert_eq!(
            plan(&card("pivot", Value::Null), &t),
            Plan::Table(Reason::NotDrawn)
        );
        assert_eq!(
            plan(&card("line", Value::Null), &Table::default()),
            Plan::Table(Reason::NoRows)
        );
        let words = Table {
            columns: vec![col("a", ColumnKind::Text), col("b", ColumnKind::Text)],
            rows: vec![vec![json!("x"), json!("y")]],
            ..Table::default()
        };
        assert_eq!(
            plan(&card("bar", Value::Null), &words),
            Plan::Table(Reason::NoNumbers)
        );
        assert!(!plan(&card("map", Value::Null), &t).is_chart());
    }
}
