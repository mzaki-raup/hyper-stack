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
    /// The modified clicks are set on the click frame only too.
    ctrl_clicked: bool,
    ctrl_alt_clicked: bool,
    /// Every frame's `link_word`: the modifiers of a hover are held for
    /// its own frame only.
    links: Vec<Option<(usize, usize)>>,
    /// Gutter clicks, kept until read: on an implementations arrow, and
    /// anywhere else in the gutter.
    mark_clicked: Option<usize>,
    gutter_clicked: Option<usize>,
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
        ctrl_clicked: false,
        ctrl_alt_clicked: false,
        links: Vec::new(),
        mark_clicked: None,
        gutter_clicked: None,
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
            state.ctrl_clicked |= state.last.ctrl_clicked;
            state.ctrl_alt_clicked |= state.last.ctrl_alt_clicked;
            state.links.push(state.last.link_word);
            if state.last.impl_mark_clicked.is_some() {
                state.mark_clicked = state.last.impl_mark_clicked;
            }
            if state.last.gutter_clicked.is_some() {
                state.gutter_clicked = state.last.gutter_clicked;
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

/// A click at `pos` with `modifiers` held, as the mouse sends it.
/// Tab, Shift+Tab and Escape as they are pressed.
#[test]
fn tab_goes_through_a_snippet_and_indents_after_it() {
    let mut harness = harness();
    harness.run();
    let body = "f(${1:a}, ${2:b})$0";
    let put_in = |st: &mut State| {
        st.buf = Buffer::from_text("");
        let State {
            view, buf, cursors, ..
        } = st;
        view.insert_snippet(buf, cursors, Vec::new(), (0, 0), body);
    };
    let centre = harness.ctx.content_rect().center();
    click_with(&mut harness, centre, egui::Modifiers::NONE);
    put_in(harness.state_mut());
    harness.run();
    let at = |h: &Harness<'_, State>| h.state().cursors.snapshot();
    assert_eq!(at(&harness), [(3, 2)]);
    harness.key_press(egui::Key::Tab);
    harness.run();
    assert_eq!(at(&harness), [(6, 5)]);
    harness.key_press_modifiers(egui::Modifiers::SHIFT, egui::Key::Tab);
    harness.run();
    assert_eq!(at(&harness), [(3, 2)]);
    for _ in 0..2 {
        harness.key_press(egui::Key::Tab);
        harness.run();
    }
    assert_eq!(at(&harness), [(7, 7)]);
    assert_eq!(harness.state().buf.text(), "f(a, b)");
    harness.key_press(egui::Key::Tab);
    harness.run();
    assert_eq!(
        harness.state().buf.text(),
        "f(a, b) ",
        "to the next stop of 4"
    );

    // Escape leaves the snippet and not the editor.
    put_in(harness.state_mut());
    harness.run();
    harness.key_press(egui::Key::Escape);
    harness.run();
    harness.key_press(egui::Key::Tab);
    harness.run();
    assert!(harness.state().last.focused);
    assert_eq!(harness.state().buf.text(), "f(a , b)");
}

fn click_with(harness: &mut Harness<'_, State>, pos: egui::Pos2, modifiers: egui::Modifiers) {
    harness.event(egui::Event::PointerMoved(pos));
    for pressed in [true, false] {
        harness.event_modifiers(
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers,
            },
            modifiers,
        );
    }
    harness.run();
}

/// FEAT-0185: Ctrl+Alt+click asks for the implementation and leaves one
/// cursor where it landed; Alt+click still adds a cursor and Ctrl+click
/// still asks for the declaration.
#[test]
fn a_ctrl_alt_click_asks_for_the_implementation_and_adds_no_cursor() {
    let mut harness = harness();
    harness.run();
    harness.state_mut().buf = Buffer::from_text("alpha beta gamma\n");
    harness.run();
    let rect = harness.get_by_label("editor").rect();
    let far = egui::pos2(rect.left() + 150.0, rect.top() + 8.0);
    let near = egui::pos2(rect.left() + 90.0, rect.top() + 8.0);

    click_with(&mut harness, near, egui::Modifiers::NONE);
    assert_eq!(harness.state().cursors.list.len(), 1);
    assert!(!harness.state().ctrl_clicked && !harness.state().ctrl_alt_clicked);
    let first = harness.state().cursors.primary().head;

    click_with(
        &mut harness,
        far,
        egui::Modifiers::COMMAND | egui::Modifiers::ALT,
    );
    let state = harness.state();
    assert!(
        state.ctrl_alt_clicked,
        "the click asks for the implementation"
    );
    assert!(!state.ctrl_clicked, "and not for the declaration as well");
    assert_eq!(state.cursors.list.len(), 1, "no second cursor");
    assert_ne!(state.cursors.primary().head, first, "the cursor went there");
    assert!(!state.cursors.has_selection());

    harness.state_mut().ctrl_alt_clicked = false;
    click_with(&mut harness, near, egui::Modifiers::ALT);
    assert_eq!(harness.state().cursors.list.len(), 2, "Alt+click adds one");
    assert!(!harness.state().ctrl_alt_clicked);

    click_with(&mut harness, far, egui::Modifiers::COMMAND);
    assert!(harness.state().ctrl_clicked);
    assert!(!harness.state().ctrl_alt_clicked);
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

fn filled(shape: &egui::Shape, fill: egui::Color32, out: &mut usize) {
    match shape {
        egui::Shape::Rect(r) if r.fill == fill => *out += 1,
        egui::Shape::Vec(v) => v.iter().for_each(|s| filled(s, fill, out)),
        _ => {}
    }
}

/// How many rectangles of one colour the last frame painted.
fn count_filled(harness: &Harness<'_, State>, fill: egui::Color32) -> usize {
    let mut out = 0;
    for clipped in &harness.output().shapes {
        filled(&clipped.shape, fill, &mut out);
    }
    out
}

/// BUG-0132: every selection and caret of a long line was handed to the
/// painter, in sight or not - 587,820 of them made each frame take 40 to
/// 100 ms. Only those in the columns in view are drawn.
#[test]
fn selections_and_carets_out_of_sight_are_not_handed_to_the_painter() {
    let theme = EditorTheme::dark();
    let mut harness = harness();
    harness.run();
    harness.get_by_label("editor").click();
    harness.run();
    assert!(harness.state().last.focused);

    // "sku" selected 20,000 times along one line of 240,000 characters.
    let line = "sku 0123456 ".repeat(20_000);
    {
        let st = harness.state_mut();
        st.buf = Buffer::from_text(&line);
        st.cursors.list = (0..20_000)
            .map(|i| hs_editor::Cursor {
                head: i * 12 + 3,
                anchor: i * 12,
                goal_col: None,
            })
            .collect();
    }
    // The caret blinks: it is on for the first half second of each one.
    let on = |harness: &mut Harness<'_, State>| {
        for _ in 0..40 {
            harness.step();
            if count_filled(harness, theme.cursor) > 0 {
                return;
            }
        }
        panic!("the carets never showed");
    };
    on(&mut harness);
    let (selections, carets) = (
        count_filled(&harness, theme.selection),
        count_filled(&harness, theme.cursor),
    );
    assert!(
        (3..100).contains(&selections),
        "{selections} selections were handed to the painter"
    );
    assert!(
        (3..100).contains(&carets),
        "{carets} carets were handed to the painter"
    );

    // Scrolled to the line's end, the last ones are drawn. The view
    // scrolls to the first cursor of the list, so the last goes first.
    harness.state_mut().cursors.list.rotate_right(1);
    harness.state_mut().view.scroll_to_cursor();
    harness.run();
    on(&mut harness);
    let (selections, carets) = (
        count_filled(&harness, theme.selection),
        count_filled(&harness, theme.cursor),
    );
    assert!(
        (3..100).contains(&selections),
        "{selections} selections were handed to the painter at the line's end"
    );
    assert!(
        (3..100).contains(&carets),
        "{carets} carets were handed to the painter at the line's end"
    );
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

/// CR-0117: with Ctrl held, the word under the mouse is a link - the
/// response names it and the view underlines it. Not without Ctrl, not
/// over a gap, and not where nothing follows the click.
#[test]
fn ctrl_over_a_word_underlines_it() {
    let mut harness = harness();
    harness.run();
    harness.state_mut().buf = Buffer::from_text("alpha beta gamma\n");
    harness.state_mut().view.link_hover = true;
    harness.run();
    let rect = harness.get_by_label("editor").rect();
    // "alpha" starts where a plain click at the far left puts the cursor.
    click_with(
        &mut harness,
        egui::pos2(rect.left() + 1.0, rect.top() + 8.0),
        egui::Modifiers::NONE,
    );
    let left = rect.left() + 1.0;
    let over = |harness: &mut Harness<'_, State>, x: f32, modifiers| {
        let at = egui::pos2(x, rect.top() + 8.0);
        // The pointer arrives first; the frame after knows what it is over.
        harness.event(egui::Event::PointerMoved(at));
        harness.run();
        harness.state_mut().links.clear();
        harness.event_modifiers(egui::Event::PointerMoved(at), modifiers);
        harness.run();
        harness.state().links.iter().flatten().next().copied()
    };
    // Find the text's left edge and a cell's width from the words found.
    let mut found = Vec::new();
    let mut x = left;
    while x < rect.left() + 400.0 {
        let w = over(&mut harness, x, egui::Modifiers::COMMAND);
        if found.last() != Some(&w) {
            found.push(w);
        }
        x += 2.0;
    }
    let words: Vec<(usize, usize)> = found.iter().flatten().copied().collect();
    assert_eq!(words, [(0, 5), (6, 10), (11, 16)], "{found:?}");
    assert!(
        found.windows(2).any(|w| w[0].is_some() && w[1].is_none()),
        "a gap between two words is no link: {found:?}"
    );
    // Where "beta" was found, Ctrl decides.
    let mut beta = left;
    while over(&mut harness, beta, egui::Modifiers::COMMAND) != Some((6, 10)) {
        beta += 2.0;
    }
    assert_eq!(over(&mut harness, beta, egui::Modifiers::NONE), None);
    harness.state_mut().view.link_hover = false;
    assert_eq!(over(&mut harness, beta, egui::Modifiers::COMMAND), None);
}

/// FEAT-0191: a line whose declaration has implementations wears an arrow
/// right of its number. A click on the arrow is its own answer and sets no
/// breakpoint; the same place on a line without one is still the gutter.
#[test]
fn a_click_on_an_implementations_arrow_is_not_a_breakpoint_click() {
    let mut harness = harness();
    harness.run();
    harness.state_mut().buf = Buffer::from_text("one\ntwo\nthree\nfour\nfive\n");
    harness.state_mut().view.impl_slot = true;
    harness.state_mut().view.impl_marks = vec![0];
    harness.run();
    let rect = harness.get_by_label("editor").rect();
    let click = |harness: &mut Harness<'_, State>, x: f32, dy: f32| {
        harness.state_mut().mark_clicked = None;
        harness.state_mut().gutter_clicked = None;
        click_with(
            harness,
            egui::pos2(x, rect.top() + 8.0 + dy),
            egui::Modifiers::NONE,
        );
        (harness.state().mark_clicked, harness.state().gutter_clicked)
    };
    // Walk the first line from the left edge: breakpoint clicks, then the
    // arrow, then the text.
    let mut on_arrow = Vec::new();
    let mut x = rect.left() + 1.0;
    while x < rect.left() + 120.0 {
        match click(&mut harness, x, 0.0) {
            (Some(0), None) => on_arrow.push(x),
            (None, _) => {}
            other => panic!("a click answered twice or for another line: {other:?}"),
        }
        x += 2.0;
    }
    assert!(!on_arrow.is_empty(), "the arrow can be clicked");
    assert_eq!(
        click(&mut harness, rect.left() + 3.0, 0.0),
        (None, Some(0)),
        "left of the number is still the breakpoint's place"
    );
    // The same places on a line without an arrow belong to the gutter.
    for &x in &on_arrow {
        let (mark, gutter) = click(&mut harness, x, 40.0);
        assert_eq!(mark, None);
        assert!(gutter.is_some_and(|l| l > 0), "{gutter:?}");
    }
    // Without the slot there is no arrow to click.
    harness.state_mut().view.impl_slot = false;
    for &x in &on_arrow {
        assert_eq!(click(&mut harness, x, 0.0).0, None);
    }
}

/// FEAT-0217: the arrow beside the text folds and opens, the box after a
/// folded line's text opens, and neither is a breakpoint click. What is
/// folded is not drawn, and a search hit inside opens it.
#[test]
fn a_click_folds_and_a_search_hit_opens() {
    let mut harness = harness();
    harness.run();
    let st = harness.state_mut();
    st.buf = Buffer::from_text("fn one() {\n    inside();\n}\nfn two() {}\n");
    st.view.folding = true;
    harness.run();
    let rect = harness.get_by_label("editor").rect();
    let row = |n: f32| rect.top() + 8.0 + n * 20.0;
    let click = |harness: &mut Harness<'_, State>, x: f32, y: f32| {
        harness.state_mut().gutter_clicked = None;
        click_with(harness, egui::pos2(x, y), egui::Modifiers::NONE);
        (
            harness.state().buf.folded(),
            harness.state().gutter_clicked.is_some(),
        )
    };
    let texts = |harness: &Harness<'_, State>| -> String {
        all_painted(harness)
            .iter()
            .map(|t| t.text.as_str())
            .collect::<Vec<_>>()
            .join("|")
    };
    let folded = vec![(0, 1)];
    // From the left edge: breakpoint clicks, then the arrow.
    let mut arrow = rect.left() + 1.0;
    loop {
        let (folds, breakpoint) = click(&mut harness, arrow, row(0.0));
        assert!(folds.is_empty() || !breakpoint, "one click, two answers");
        if !folds.is_empty() {
            break;
        }
        arrow += 2.0;
        assert!(arrow < rect.left() + 200.0, "no arrow to click");
    }
    harness.run();
    let shown = texts(&harness);
    assert!(
        !shown.contains("inside") && shown.contains("two"),
        "{shown}"
    );
    // The same place on a line that cannot fold is the gutter's.
    let last = harness.state().buf.row_of(3) as f32;
    assert_eq!(
        click(&mut harness, arrow, row(last)),
        (folded.clone(), true)
    );
    // The arrow again, and the box: somewhere right of the text.
    assert_eq!(click(&mut harness, arrow, row(0.0)), (vec![], false));
    assert_eq!(
        click(&mut harness, arrow, row(0.0)),
        (folded.clone(), false)
    );
    let mut x = arrow + 60.0;
    while !click(&mut harness, x, row(0.0)).0.is_empty() {
        x += 4.0;
        assert!(x < rect.right(), "no box to click");
    }
    harness.state_mut().buf.fold(&folded);
    let at = harness.state().buf.text().find("inside").unwrap();
    harness.state_mut().cursors = Cursors::single(at);
    harness.run();
    assert!(harness.state().buf.folded().is_empty());
    assert!(texts(&harness).contains("inside"));
}

/// Below a fold a row is not a line: a Ctrl+click asks about the line that
/// is drawn there.
#[test]
fn a_ctrl_click_below_a_fold_is_on_the_line_it_shows() {
    let mut harness = harness();
    harness.run();
    let st = harness.state_mut();
    st.buf = Buffer::from_text("fn one() {\n    inside();\n}\nalpha beta gamma\n");
    st.view.folding = true;
    st.buf.fold(&[(0, 1)]);
    harness.run();
    let rect = harness.get_by_label("editor").rect();
    let row = harness.state().buf.row_of(3) as f32;
    let at = egui::pos2(rect.left() + 100.0, rect.top() + 8.0 + row * 20.0);
    click_with(&mut harness, at, egui::Modifiers::COMMAND);
    let state = harness.state();
    assert!(state.ctrl_clicked);
    let head = state.cursors.primary().head;
    assert_eq!(state.buf.char_to_line_col(head).0, 3);
    assert_eq!(state.buf.folded(), [(0, 1)]);
}
