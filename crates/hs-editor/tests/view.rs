//! Headless interaction test of the editor view with egui_kittest: typing,
//! select all, undo, and the right-click copy convention.

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use hs_editor::view::{EditorResponse, EditorTheme, EditorView};
use hs_editor::{Buffer, Cursors, languages};

struct State {
    view: EditorView,
    buf: Buffer,
    cursors: Cursors,
    last: EditorResponse,
    /// `EditorResponse::copied` is set on the click frame only; keep it until read.
    copied: Option<String>,
    /// The harness runs a frame while it is built, before fonts can be installed.
    fonts_ready: bool,
}

fn harness<'a>() -> Harness<'a, State> {
    let theme = EditorTheme::dark();
    let state = State {
        view: EditorView::new(
            egui::Id::new("test-editor"),
            languages::detect("a.rs"),
            true,
            13.0,
        ),
        buf: Buffer::from_text(""),
        cursors: Cursors::default(),
        last: EditorResponse::default(),
        copied: None,
        fonts_ready: false,
    };
    Harness::new_ui_state(
        move |ui, state: &mut State| {
            if !state.fonts_ready {
                // The view draws with the named "hs-editor" family the app installs
                // at startup; install the same definitions for the next frame.
                hs_ui::icons::install_fonts(ui.ctx());
                state.fonts_ready = true;
                return;
            }
            ui.set_width(600.0);
            ui.set_height(300.0);
            state.last = state
                .view
                .show(ui, &mut state.buf, &mut state.cursors, &theme);
            if let Some(c) = state.last.copied.clone() {
                state.copied = Some(c);
            }
        },
        state,
    )
}

#[test]
fn typing_select_all_right_click_copy_and_undo() {
    let mut harness = harness();
    harness.run();

    let editor = harness.get_by_label("editor");
    editor.click();
    harness.run();
    assert!(
        harness.state().last.focused,
        "clicking the editor focuses it"
    );

    // One Text event per keystroke, as a keyboard produces them: "(" auto-closes,
    // ")" overtypes the closer, "{" auto-closes and leaves the cursor between.
    for piece in ["fn main", "(", ")", " ", "{"] {
        harness.get_by_label("editor").type_text(piece);
        harness.run();
    }
    assert_eq!(harness.state().buf.text(), "fn main() {}");
    assert_eq!(harness.state().cursors.primary().head, 11);

    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    harness.run();
    assert_eq!(harness.state().cursors.primary().range(), (0, 12));

    // Right-click with a selection copies it and collapses the selection.
    harness.get_by_label("editor").click_secondary();
    harness.run();
    assert_eq!(harness.state().copied.as_deref(), Some("fn main() {}"));
    assert!(!harness.state().cursors.has_selection());
    harness.state_mut().copied = None;

    // Right-click with nothing selected asks for a paste instead of copying.
    harness.get_by_label("editor").click_secondary();
    harness.run();
    assert_eq!(harness.state().copied, None);

    // Undo removes the typed text.
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
    harness.run();
    assert_eq!(harness.state().buf.text(), "");
}

/// A text the frame painted: what it says, where it starts and where the
/// area it is clipped to starts.
struct Painted {
    text: String,
    left: f32,
    clip_left: f32,
}

fn painted(shape: &egui::Shape, clip_left: f32, out: &mut Vec<Painted>) {
    match shape {
        egui::Shape::Text(t) => out.push(Painted {
            text: t.galley.text().to_owned(),
            left: t.pos.x,
            clip_left,
        }),
        egui::Shape::Vec(v) => v.iter().for_each(|s| painted(s, clip_left, out)),
        _ => {}
    }
}

/// Every text of the last frame, the editor's among them.
fn all_painted(harness: &Harness<'_, State>) -> Vec<Painted> {
    let mut out = Vec::new();
    for clipped in &harness.output().shapes {
        painted(&clipped.shape, clipped.clip_rect.min.x, &mut out);
    }
    out
}

/// BUG-0129: a line of 350,000 characters is drawn by the columns in
/// view. egui lays a text out whole, so the whole line handed to the
/// painter held the window - 13 s for a response of 16 MB on one line.
#[test]
fn a_very_long_line_is_drawn_by_its_visible_columns() {
    let mut harness = harness();
    harness.run();
    // Every seven columns say where they are.
    let line: String = (0..50_000).map(|i| format!("{i:06}|")).collect();
    harness.state_mut().buf = Buffer::from_text(&format!("short\n{line}"));
    harness.run();
    let texts = all_painted(&harness);
    assert!(
        texts.iter().any(|t| t.text == "short"),
        "an ordinary line is drawn whole"
    );
    let longest = |texts: &[Painted]| {
        texts
            .iter()
            .map(|t| t.text.chars().count())
            .max()
            .unwrap_or(0)
    };
    assert!(
        longest(&texts) < 1_000,
        "a text of {} characters was handed to the painter",
        longest(&texts)
    );
    // What is in view is drawn, from the line's first column.
    let slice = texts
        .iter()
        .find(|t| t.text.starts_with("000000|"))
        .expect("the long line's visible part is drawn");
    assert!(line.starts_with(slice.text.as_str()));
    assert!(slice.text.chars().count() >= 60, "600 px of it");

    // Scrolled to the line's end: its last columns, from the view's left
    // edge - no column in sight is left out.
    {
        let st = harness.state_mut();
        st.cursors = Cursors::single(st.buf.len_chars());
        st.view.scroll_to_cursor();
    }
    harness.run();
    let texts = all_painted(&harness);
    assert!(
        longest(&texts) < 1_000,
        "a text of {} characters was handed to the painter",
        longest(&texts)
    );
    let slice = texts
        .iter()
        .find(|t| t.text.ends_with("049999|") && t.text.len() > 7)
        .expect("the long line's end is drawn");
    assert!(line.ends_with(slice.text.as_str()));
    assert!(slice.text.chars().count() >= 60, "600 px of it");
    assert!(
        slice.left <= slice.clip_left + 1.0,
        "the text starts at {}, right of the view's left edge at {}",
        slice.left,
        slice.clip_left
    );
}
