//! The layout standard (.claude/rules/ui.md, CR-0061): every text field is a
//! field's height, a dropdown in a raised row matches it, and an editable
//! table's rows are tall enough for those inputs with a header above them.
//! Measured headlessly with egui_kittest.

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use std::cell::Cell;

#[test]
fn a_line_edit_is_a_fields_height_and_a_bare_one_is_not() {
    let field = Cell::new(0.0f32);
    let line = Cell::new(0.0f32);
    let bare = Cell::new(0.0f32);
    let combo = Cell::new(0.0f32);
    let mut a = String::from("value");
    let mut b = String::from("value");
    let mut harness = Harness::new_ui(|ui| {
        field.set(hs_ui::form::field_height(ui));
        line.set(ui.add(hs_ui::form::line_edit(&mut a)).rect.height());
        bare.set(
            ui.add(hs_ui::egui::TextEdit::singleline(&mut b))
                .rect
                .height(),
        );
        hs_ui::form::centred_row(ui, |ui| {
            combo.set(
                hs_ui::egui::ComboBox::from_id_salt("cr-0061")
                    .selected_text("Auto")
                    .show_ui(ui, |_| {})
                    .response
                    .rect
                    .height(),
            );
        });
    });
    harness.run();
    let h = field.get();
    assert!(
        (line.get() - h).abs() < 0.5,
        "line_edit {} vs field {h}",
        line.get()
    );
    assert!(
        bare.get() < h - 4.0,
        "a bare field is visibly shorter ({})",
        bare.get()
    );
    assert!(
        (combo.get() - h).abs() < 0.5,
        "a raised dropdown {} vs field {h}",
        combo.get()
    );
}

/// The owner's report (2026-11-06): "main." beside the table name and
/// "Script" beside Apply sat high. A label in a centred row shares the
/// field's middle line, wrapped or not.
#[test]
fn a_label_in_a_centred_row_sits_on_the_fields_middle_line() {
    for wrapped in [false, true] {
        let label = Cell::new(0.0f32);
        let field = Cell::new(0.0f32);
        let mut v = String::from("bank");
        let mut harness = Harness::new_ui(|ui| {
            let row = |ui: &mut hs_ui::egui::Ui| {
                label.set(ui.label("main.").rect.center().y);
                field.set(ui.add(hs_ui::form::line_edit(&mut v)).rect.center().y);
            };
            if wrapped {
                hs_ui::form::centred_row_wrapped(ui, row);
            } else {
                hs_ui::form::centred_row(ui, row);
            }
        });
        harness.run();
        assert!(
            (label.get() - field.get()).abs() < 1.0,
            "wrapped {wrapped}: label centre {} vs field centre {}",
            label.get(),
            field.get()
        );
    }
}

#[test]
fn an_edit_table_row_holds_a_field_with_air_and_has_a_header() {
    let row_h = Cell::new(0.0f32);
    let field = Cell::new(0.0f32);
    let first_cell_top = Cell::new(0.0f32);
    let table_top = Cell::new(0.0f32);
    let theme = hs_ui::theme::Theme::dark();
    let mut values = [String::from("id"), String::from("name")];
    let mut harness = Harness::new_ui(|ui| {
        row_h.set(hs_ui::table::edit_row_height(ui));
        field.set(hs_ui::form::field_height(ui));
        table_top.set(ui.cursor().top());
        let cols = [
            hs_ui::table::EditColumn::new("Name", 200.0),
            hs_ui::table::EditColumn::new("", 0.0),
        ];
        hs_ui::table::edit_table(
            ui,
            &theme,
            "cr-0061-table",
            &cols,
            values.len(),
            None,
            |ui, r, c| {
                if c == 0 {
                    let rect = ui.add(hs_ui::form::line_edit(&mut values[r])).rect;
                    if r == 0 {
                        first_cell_top.set(rect.top());
                    }
                }
            },
        );
    });
    harness.run();
    assert!(row_h.get() > field.get(), "a row is taller than its field");
    assert!(
        first_cell_top.get() - table_top.get() >= hs_ui::table::header_height(),
        "the first row starts below a header's height ({} from the top)",
        first_cell_top.get() - table_top.get()
    );
}

/// A field beside a button leaves it the room `button_width` says, so the
/// row stays inside its card (Settings → Git → Repos' Path and Browse ran
/// to the window edge, 2026-11-18).
#[test]
fn button_width_is_the_width_the_button_draws() {
    let theme = hs_ui::theme::Theme::dark();
    let said = Cell::new(0.0f32);
    let drawn = Cell::new(0.0f32);
    let mut harness = Harness::new_ui(|ui| {
        said.set(hs_ui::form::button_width(
            ui,
            hs_ui::icons::ph::FOLDER_OPEN,
            "Browse…",
        ));
        drawn.set(
            hs_ui::form::button(ui, &theme, hs_ui::icons::ph::FOLDER_OPEN, "Browse…")
                .rect
                .width(),
        );
    });
    harness.run();
    assert!(
        (said.get() - drawn.get()).abs() < 1.0,
        "button_width {} vs drawn {}",
        said.get(),
        drawn.get()
    );
}

/// BUG-0126 (ui.md, *A row of buttons wraps*): a wrapping row moves a widget
/// to its next row only when the widget is added to the row itself. The
/// call named here opens a `Ui` of its own, so the one control inside it
/// runs past the row's edge instead. No source in the workspace makes that
/// call straight inside a wrapping row or a tool's toolbar: there it is
/// `ui.add_enabled(on, |ui: &mut egui::Ui| ..)`. The needle is split so
/// this file does not match itself.
#[test]
fn every_kind_dropdown_wears_its_kinds_marks() {
    // CR-0114: these listed kinds as text alone. Each is opened with
    // `form::mark_combo`, whose closed box and rows carry a mark.
    let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    for (file, id) in [
        ("tools/tool-logs/src/ui.rs", "logs-add-kind"),
        ("tools/tool-logs/src/ui.rs", "logs-chip-kind"),
        ("tools/tool-redis/src/ui.rs", "redis-new-kind"),
        ("tools/tool-tracker/src/ui.rs", "tracker-new-kind"),
        ("tools/tool-etl/src/ui/server.rs", "etl-server-run-kind"),
    ] {
        let text = std::fs::read_to_string(crates.join(file)).expect("a source file reads");
        // A dropdown whose list can grow is built with `growing_combo` on
        // the lines before its `mark_combo` and handed to it (BUG-0171).
        let plain = text.find(&format!("ComboBox::from_id_salt(\"{id}\")"));
        let grown = text.find(&format!("growing_combo(ui, egui::Id::new(\"{id}\"))"));
        let at = plain
            .or(grown)
            .unwrap_or_else(|| panic!("{id} not found in {file}"));
        let near = |code: &str| {
            code.lines()
                .filter(|l| !l.trim_start().starts_with("//"))
                .count()
                <= 3
        };
        let marked = match plain {
            Some(at) => text[..at]
                .rfind("mark_combo(")
                .is_some_and(|opened| near(&text[opened..at])),
            None => text[at..]
                .find("mark_combo(")
                .is_some_and(|opened| near(&text[at..at + opened])),
        };
        assert!(marked, "{id} in {file} is not a mark_combo");
        // Its rows: up to the next dropdown.
        let after = &text[at + 1..];
        let next = ["ComboBox::", "growing_combo("]
            .iter()
            .filter_map(|n| after.find(n))
            .min();
        let rows = &after[..next.unwrap_or(after.len())];
        assert!(
            rows.contains("mark_selectable_value(") && !rows.contains("form::selectable_value("),
            "{id}'s rows in {file} carry no mark"
        );
    }
}

#[test]
fn no_control_is_shut_in_a_ui_of_its_own_inside_a_wrapping_row() {
    let needle = concat!("add_enabled", "_ui(");
    let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    rust_sources(&crates, &mut files);
    assert!(files.len() > 100, "the workspace's sources were not found");
    let mut found = Vec::new();
    for file in files {
        let text = std::fs::read_to_string(&file).expect("a source file reads");
        let lines: Vec<&str> = text.lines().collect();
        for (i, line) in lines.iter().enumerate() {
            if !line.contains(needle) || line.trim_start().starts_with("//") {
                continue;
            }
            let trapped = match row_of(&lines, i) {
                Row::Wraps => true,
                Row::Holds => false,
                // A helper that draws one button: its caller may wrap.
                Row::Callers => draws_one_button(&lines, i),
            };
            if trapped {
                found.push(format!("{}:{}", file.display(), i + 1));
            }
        }
    }
    assert!(
        found.is_empty(),
        "a control in a Ui of its own cannot move to the next row: {found:#?}"
    );
}

/// BUG-0140: a modal's buttons in a bare right-to-left `with_layout` were
/// centred in all the height the modal had left, so the box was drawn
/// taller than its form - the more so the taller the form. Every row in a
/// `Modal::new(..).show(..)` closure goes through `dialog::button_row`.
#[test]
fn no_modal_centres_its_buttons_in_the_room_left() {
    let needle = concat!("with_layout(egui::Layout::", "right_to_left(");
    let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    rust_sources(&crates, &mut files);
    assert!(files.len() > 100, "the workspace's sources were not found");
    let mut found = Vec::new();
    for file in files {
        let text = std::fs::read_to_string(&file).expect("a source file reads");
        let mut from = 0;
        while let Some(at) = text[from..].find("Modal::new(").map(|i| i + from) {
            from = at + 1;
            let Some(show) = text[at..].find(".show(").map(|i| i + at) else {
                continue;
            };
            let Some(open) = text[show..].find('{').map(|i| i + show) else {
                continue;
            };
            let body = &text[open..braced_end(&text, open)];
            let squeezed: String = body.split_whitespace().collect();
            if squeezed.contains(needle) {
                let line = text[..open].lines().count();
                found.push(format!("{}: the modal from line {line}", file.display()));
            }
        }
    }
    assert!(
        found.is_empty(),
        "a modal's buttons belong in dialog::button_row: {found:#?}"
    );
}

/// Where the block opened by the `{` at `open` ends, by its braces.
fn braced_end(text: &str, open: usize) -> usize {
    let mut depth = 0usize;
    for (i, c) in text[open..].char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return open + i;
                }
            }
            _ => {}
        }
    }
    text.len()
}

/// BUG-0157: a modal's answer buttons in a bare `ui.horizontal` sat at the
/// dialog's left, shorter than a field, where every other dialog has them
/// at the right a field high (S3's Delete and Presigned URL). A row in a
/// `Modal::new(..).show(..)` closure that holds the dialog's Cancel or
/// Close goes through `dialog::button_row`.
#[test]
fn no_modal_answers_in_a_bare_row() {
    let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    rust_sources(&crates, &mut files);
    assert!(files.len() > 100, "the workspace's sources were not found");
    let mut found = Vec::new();
    for file in files {
        let text = std::fs::read_to_string(&file).expect("a source file reads");
        let mut from = 0;
        while let Some(at) = text[from..].find("Modal::new(").map(|i| i + from) {
            from = at + 1;
            let Some(show) = text[at..].find(".show(").map(|i| i + at) else {
                continue;
            };
            let Some(open) = text[show..].find('{').map(|i| i + show) else {
                continue;
            };
            let end = braced_end(&text, open);
            for row in ["ui.horizontal(|ui|", "ui.horizontal_wrapped(|ui|"] {
                let mut next = open;
                while let Some(r) = text[next..end].find(row).map(|i| i + next) {
                    next = r + 1;
                    let Some(brace) = text[r..end].find('{').map(|i| i + r) else {
                        continue;
                    };
                    let squeezed: String = text[brace..braced_end(&text, brace)]
                        .split_whitespace()
                        .collect();
                    if squeezed.contains(".t(\"cancel\")") || squeezed.contains(".t(\"close\")") {
                        let line = text[..r].lines().count();
                        found.push(format!("{}:{line}", file.display()));
                    }
                }
            }
        }
    }
    assert!(
        found.is_empty(),
        "a modal's Cancel or Close belongs in dialog::button_row: {found:#?}"
    );
}

/// BUG-0140: a modal lays out in last frame's size, and a bare
/// right-to-left row filled it: once a dialog had been tall (a long
/// message, a hint, a sizing frame) it stayed that tall with its buttons
/// floating in the middle of the empty room. A dialog that grows and
/// shrinks back is as tall as what it shows.
#[test]
fn a_dialog_that_shrinks_is_as_tall_as_what_it_shows() {
    let theme = hs_ui::theme::Theme::dark();
    let long = vec!["A line of what goes."; 30].join("\n");
    let tall = Cell::new(true);
    let mut harness = Harness::builder()
        .with_size(hs_ui::egui::vec2(900.0, 1000.0))
        .build_ui(|ui| {
            let body = if tall.get() {
                long.as_str()
            } else {
                "One line."
            };
            hs_ui::dialog::confirm(
                ui.ctx(),
                &theme,
                "bug-0140",
                "Delete Everything",
                body,
                "Delete",
                "Cancel",
                true,
            );
        });
    harness.run();
    tall.set(false);
    harness.run();
    let top = harness.get_by_label("Delete Everything").rect().min.y;
    let bottom = harness.get_by_label("Cancel").rect().max.y;
    let id = hs_ui::egui::Id::new(("hs-confirm", "bug-0140"));
    let area = harness
        .ctx
        .memory(|m| m.area_rect(id))
        .expect("the dialog was drawn");
    // The box's margin over its title and under its buttons is the same
    // when the box fits what it shows.
    let over = top - area.min.y;
    let under = area.max.y - bottom;
    assert!(
        (under - over).abs() < 4.0,
        "{under:.0} px under the buttons against {over:.0} over the title"
    );
}

/// Every `.rs` file under `dir`, build output left out.
fn rust_sources(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    for entry in std::fs::read_dir(dir)
        .expect("a source folder reads")
        .flatten()
    {
        let path = entry.path();
        if path.is_dir() {
            if path.file_name().is_some_and(|n| n != "target") {
                rust_sources(&path, out);
            }
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// Where a call draws.
#[derive(Debug, PartialEq, Eq)]
enum Row {
    /// Inside a row that wraps.
    Wraps,
    /// Inside a layout that does not wrap (a plain row, a grid, a menu).
    Holds,
    /// Straight into the `Ui` its function was given: its caller's row.
    Callers,
}

/// Where the closure that holds line `at` draws: the nearest line above
/// with less indentation that opens a layout decides (rustfmt keeps the
/// indentation true). A function called `toolbar` draws into the shell's
/// wrapping strip; any other function draws into its caller's row.
fn row_of(lines: &[&str], at: usize) -> Row {
    const WRAPS: [&str; 4] = [
        "horizontal_wrapped(",
        "centred_row_wrapped(",
        "sub_strip(",
        "whole_row(",
    ];
    const HOLDS: [&str; 20] = [
        "ui.horizontal(",
        "button_row(",
        "centred_row(",
        "ui.vertical(",
        "Grid::new",
        "field_grid(",
        "horizontal_top(",
        "with_layout(",
        ".show(ui",
        "section(",
        "allocate_ui",
        "ui.scope(",
        "columns(",
        "hard_right(",
        "horizontal_centered(",
        "menu_button(",
        ".show_ui(",
        "context_menu(",
        "collapsing(",
        "well(",
    ];
    let indent = |l: &str| l.len() - l.trim_start().len();
    let mut level = indent(lines[at]);
    let mut i = at;
    while i > 0 {
        i -= 1;
        let line = lines[i];
        if line.trim().is_empty() || indent(line) >= level {
            continue;
        }
        level = indent(line);
        if WRAPS.iter().any(|w| line.contains(w)) {
            return Row::Wraps;
        }
        if HOLDS.iter().any(|h| line.contains(h)) {
            return Row::Holds;
        }
        // The end of a signature rustfmt broke over lines: its `fn` line
        // sits above it at the same indentation.
        let header = if line.trim_start().starts_with(')') {
            lines[..i]
                .iter()
                .rev()
                .take_while(|l| l.trim().is_empty() || indent(l) >= level)
                .find(|l| indent(l) == level && l.contains("fn "))
                .copied()
                .unwrap_or(line)
        } else {
            line
        };
        if let Some(rest) = header.split("fn ").nth(1) {
            return if rest.starts_with("toolbar(") || rest.starts_with("toolbar<") {
                Row::Wraps
            } else {
                Row::Callers
            };
        }
    }
    Row::Callers
}

/// Whether the closure the call at line `at` is given draws one button
/// and nothing else: a one-line closure, or a block of one statement,
/// that calls something named `…button(` or `…selectable(`.
fn draws_one_button(lines: &[&str], at: usize) -> bool {
    let is_button = |l: &str| l.contains("button(") || l.contains("selectable(");
    let indent = |l: &str| l.len() - l.trim_start().len();
    // The line the closure starts on (`|ui| …`), the call's or one of the
    // few after it when rustfmt broke the arguments.
    let Some(open) = (at..lines.len().min(at + 6)).find(|&j| lines[j].contains("|ui")) else {
        return false;
    };
    if !lines[open].trim_end().ends_with('{') {
        return is_button(lines[open]) || lines.get(open + 1).is_some_and(|l| is_button(l));
    }
    let base = indent(lines[open]);
    let body: Vec<&str> = lines[open + 1..]
        .iter()
        .take_while(|l| l.trim().is_empty() || indent(l) > base)
        .filter(|l| !l.trim().is_empty())
        .copied()
        .collect();
    let Some(first) = body.iter().map(|l| indent(l)).min() else {
        return false;
    };
    let mut statements = body.iter().filter(|l| {
        let t = l.trim_start();
        indent(l) == first && !t.starts_with([')', '}', ']', '.']) && !t.starts_with("//")
    });
    match (statements.next(), statements.next()) {
        (Some(only), None) => is_button(only),
        _ => false,
    }
}

/// FEAT-0263: the wheel changes a number while the pointer is on it. egui
/// has no hook for that, so every number field is drawn through `Wheel`;
/// `form::slider` has it built in, and a bare slider goes through it too.
#[test]
fn every_number_field_turns_with_the_wheel() {
    let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    rust_sources(&crates, &mut files);
    let needles = [
        concat!("egui::Drag", "Value::new("),
        concat!(".add(egui::Slid", "er::new("),
    ];
    let mut found = Vec::new();
    for file in files {
        let text = std::fs::read_to_string(&file).expect("a source file reads");
        for (at, _) in needles.iter().flat_map(|n| text.match_indices(n)) {
            if !text[..at].trim_end().ends_with("Wheel(") {
                let line = text[..at].lines().count();
                found.push(format!("{}:{line}", file.display()));
            }
        }
    }
    assert!(found.is_empty(), "not in a scroll::Wheel: {found:#?}");
}
