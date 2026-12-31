//! Row density (FEAT-0260). In a binary of its own: the density is one
//! value for the whole process, and a test that sets it must not run
//! beside tests that measure rows.

use hs_ui::density::{self, Density};
use hs_ui::table::{ColumnSpec, DataTable, TableState};
use hs_ui::theme::Theme;

/// Where each row's text sits, and where the rows start, in one density.
fn rows_in(d: Density) -> (Vec<egui::Rect>, f32) {
    density::set(d);
    let theme = Theme::dark();
    let cols = [ColumnSpec::new("Name", 160.0)];
    let rows: Vec<Vec<String>> = (0..4).map(|i| vec![format!("cell-{i}")]).collect();
    let t = DataTable {
        theme: &theme,
        columns: &cols,
        rows: &rows,
        row_height: hs_ui::table::row_height(),
        show_filter: false,
        copy_row_label: "Copy Row",
        built_in_menu: false,
        row_icons: None,
        empty_hint: None,
    };
    let ctx = egui::Context::default();
    let mut state = TableState::default();
    let mut top = 0.0;
    let mut out = None;
    for _ in 0..3 {
        out = Some(ctx.run_ui(egui::RawInput::default(), |ui| {
            top = ui.cursor().top();
            t.show(ui, &mut state);
        }));
    }
    let mut found = Vec::new();
    for clipped in out.expect("three frames ran").shapes {
        if let egui::Shape::Text(text) = &clipped.shape
            && text.galley.text().starts_with("cell-")
        {
            found.push(text.visual_bounding_rect());
        }
    }
    found.sort_by(|a, b| a.top().total_cmp(&b.top()));
    (found, top)
}

#[test]
fn both_densities_draw_the_shared_table_with_centred_cells() {
    for (d, row, header) in [
        (Density::Comfortable, 26.0, 34.0),
        (Density::Compact, 22.0, 30.0),
    ] {
        let (cells, top) = rows_in(d);
        assert_eq!(hs_ui::table::row_height(), row);
        assert_eq!(hs_ui::table::header_height(), header);
        assert_eq!(cells.len(), 4, "{d:?}: every row is drawn");
        // Rows are one row height apart (and the table's own gap).
        let step = cells[1].center().y - cells[0].center().y;
        assert!(
            (row..row + 6.0).contains(&step),
            "{d:?}: rows are {step} apart, a row is {row}"
        );
        // Each cell's text sits on its row's middle line.
        let first_row_mid = cells[0].center().y;
        let body_top = first_row_mid - step / 2.0;
        assert!(
            body_top >= top + header - 1.0,
            "{d:?}: rows start under the header"
        );
        for (i, c) in cells.iter().enumerate() {
            let mid = first_row_mid + step * i as f32;
            assert!(
                (c.center().y - mid).abs() <= 1.5,
                "{d:?}: row {i} text at {}, its middle line is {mid}",
                c.center().y
            );
        }
    }
    density::set(Density::Comfortable);
}

#[test]
fn an_unknown_word_is_comfortable() {
    assert_eq!(Density::from_id(""), Density::Comfortable);
    assert_eq!(Density::from_id("cosy"), Density::Comfortable);
    assert_eq!(Density::from_id(Density::Compact.id()), Density::Compact);
    assert_eq!(Density::Compact.other(), Density::Comfortable);
}
