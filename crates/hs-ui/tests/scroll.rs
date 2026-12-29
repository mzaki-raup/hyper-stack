//! Drag to scroll and the wheel over a value, through the plugin the shell
//! installs (FEAT-0263).

use egui::accesskit::Role;
use egui::{Event, Modifiers, MouseWheelUnit, PointerButton, Pos2, TouchPhase, Vec2, pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use hs_ui::scroll::Wheel;

#[derive(Default)]
struct St {
    ready: bool,
    left: Vec2,
    right: Vec2,
    clicks: usize,
    number: i32,
    whole: i32,
    part: f32,
    size: f32,
    text: String,
    moved: Vec2,
    pick: usize,
}

fn at(harness: &mut Harness<'_, St>, to: Pos2) {
    harness.event(Event::PointerMoved(to));
    harness.step();
}

fn button(harness: &mut Harness<'_, St>, pos: Pos2, pressed: bool) {
    harness.event(Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    });
    harness.step();
}

/// Press at `from`, go to each of `to`, and let go there.
fn drag(harness: &mut Harness<'_, St>, from: Pos2, to: &[Pos2]) {
    at(harness, from);
    button(harness, from, true);
    for p in to {
        at(harness, *p);
    }
    harness.step();
    button(harness, *to.last().unwrap(), false);
    harness.step();
}

fn turn(harness: &mut Harness<'_, St>, lines: f32) {
    harness.event(Event::MouseWheel {
        unit: MouseWheelUnit::Line,
        delta: vec2(0.0, lines),
        phase: TouchPhase::Move,
        modifiers: Modifiers::NONE,
    });
    // A frame or more for each notch.
    harness.run_steps(40);
}

fn rest(harness: &mut Harness<'_, St>) {
    harness.run_steps(40);
}

/// Two areas side by side, each wider and taller than its room, with
/// buttons in them; the left one starts with a box that takes drags.
fn lists<'a>() -> Harness<'a, St> {
    Harness::builder()
        .with_size(vec2(620.0, 300.0))
        .build_ui_state(
            |ui, st: &mut St| {
                if !st.ready {
                    st.ready = true;
                    hs_ui::scroll::install(ui.ctx());
                }
                ui.columns(2, |cols| {
                    for (i, ui) in cols.iter_mut().enumerate() {
                        let out =
                            egui::ScrollArea::both()
                                .id_salt(i)
                                .auto_shrink(false)
                                .show(ui, |ui| {
                                    if i == 0 {
                                        let size = vec2(280.0, 30.0);
                                        let (_, r) =
                                            ui.allocate_exact_size(size, egui::Sense::drag());
                                        st.moved += r.drag_delta();
                                    }
                                    for n in 0..60 {
                                        let b = egui::Button::new(format!("{i} row {n}"))
                                            .min_size(vec2(900.0, 24.0));
                                        st.clicks += usize::from(ui.add(b).clicked());
                                    }
                                });
                        let offset = out.state.offset;
                        *(if i == 0 { &mut st.left } else { &mut st.right }) = offset;
                    }
                });
            },
            St::default(),
        )
}

#[test]
fn a_drag_scrolls_both_ways_and_presses_nothing() {
    let mut h = lists();
    h.run_steps(3);
    // Up and to the left, starting on a button.
    drag(
        &mut h,
        pos2(200.0, 200.0),
        &[pos2(190.0, 190.0), pos2(170.0, 150.0), pos2(150.0, 100.0)],
    );
    let st = h.state();
    assert_eq!(st.left, vec2(40.0, 90.0), "but for the first step");
    assert_eq!((st.right, st.clicks), (Vec2::ZERO, 0));
    // And back.
    drag(
        &mut h,
        pos2(200.0, 100.0),
        &[pos2(205.0, 110.0), pos2(215.0, 150.0)],
    );
    assert_eq!(h.state().left, vec2(30.0, 50.0));
    // A click is still one.
    drag(&mut h, pos2(200.0, 200.0), &[pos2(200.0, 200.0)]);
    assert_eq!(h.state().clicks, 1);
}

#[test]
fn a_drag_that_leaves_its_list_scrolls_that_list_alone() {
    let mut h = lists();
    h.run_steps(3);
    drag(
        &mut h,
        pos2(250.0, 250.0),
        &[pos2(240.0, 240.0), pos2(450.0, 200.0), pos2(450.0, 140.0)],
    );
    assert_eq!(h.state().left.y, 100.0);
    assert_eq!(h.state().right, Vec2::ZERO);
}

#[test]
fn what_takes_drags_itself_keeps_them() {
    let mut h = lists();
    h.run_steps(3);
    drag(
        &mut h,
        pos2(100.0, 20.0),
        &[pos2(110.0, 40.0), pos2(120.0, 90.0)],
    );
    assert_eq!(h.state().left, Vec2::ZERO);
    assert_eq!(h.state().moved, vec2(20.0, 70.0));
}

#[test]
fn a_dropdowns_list_is_dragged_too_and_stays_open() {
    let mut h = Harness::builder()
        .with_size(vec2(400.0, 400.0))
        .build_ui_state(
            |ui, st: &mut St| {
                if !st.ready {
                    st.ready = true;
                    hs_ui::scroll::install(ui.ctx());
                }
                egui::ComboBox::from_id_salt("pick")
                    .selected_text("Pick")
                    .show_ui(ui, |ui| {
                        for i in 0..60 {
                            ui.selectable_value(&mut st.pick, i, format!("Item {i}."));
                        }
                    });
            },
            St::default(),
        );
    h.run_steps(2);
    h.get_by_role(Role::ComboBox).click();
    h.run_steps(4);
    let first = h.get_by_label("Item 6.").rect();
    let from = first.center();
    let up = |y: f32| from - vec2(0.0, y);
    drag(&mut h, from, &[up(10.0), up(40.0), up(70.0)]);
    let now = h.get_by_label("Item 6.").rect();
    assert_eq!(first.top() - now.top(), 60.0);
    assert_eq!(h.state().pick, 0, "nothing was chosen");
}

fn values<'a>() -> Harness<'a, St> {
    Harness::builder()
        .with_size(vec2(500.0, 240.0))
        .build_ui_state(
            |ui, st: &mut St| {
                if !st.ready {
                    st.ready = true;
                    hs_ui::scroll::install(ui.ctx());
                }
                let out = egui::ScrollArea::vertical()
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        ui.spacing_mut().slider_width = 260.0;
                        ui.add_space(60.0);
                        ui.add(Wheel(egui::DragValue::new(&mut st.number).range(0..=5)));
                        ui.add_space(40.0);
                        ui.add(Wheel(egui::Slider::new(&mut st.whole, 0..=300)));
                        ui.add(Wheel(
                            egui::Slider::new(&mut st.part, 0.0..=1.0).fixed_decimals(2),
                        ));
                        ui.add(Wheel(egui::Slider::new(&mut st.size, 9.0..=24.0)));
                        ui.text_edit_singleline(&mut st.text);
                        ui.add_space(900.0);
                    });
                st.left = out.state.offset;
            },
            St {
                size: 14.0,
                ..St::default()
            },
        )
}

#[test]
fn the_wheel_changes_the_value_under_the_pointer_and_not_the_page() {
    let mut h = values();
    h.run_steps(3);
    let spot = |h: &Harness<'_, St>, role: Role, n: usize| {
        let all: Vec<_> = h.query_all_by_role(role).map(|w| w.rect()).collect();
        all[n].center()
    };
    // Up for more, a step at a notch, and no further than the range.
    let to = spot(&h, Role::SpinButton, 0);
    at(&mut h, to);
    turn(&mut h, 1.0);
    turn(&mut h, 1.0);
    assert_eq!(h.state().number, 2);
    turn(&mut h, -1.0);
    assert_eq!(h.state().number, 1);
    turn(&mut h, 9.0);
    assert_eq!(h.state().number, 5);

    let to = spot(&h, Role::Slider, 0);
    rest(&mut h);
    at(&mut h, to);
    turn(&mut h, 3.0);
    assert_eq!(h.state().whole, 3);

    let to = spot(&h, Role::Slider, 1);
    rest(&mut h);
    at(&mut h, to);
    for _ in 0..4 {
        turn(&mut h, 1.0);
    }
    let part = h.state().part;
    assert!((0.03..=0.3).contains(&part), "{part}");

    let to = spot(&h, Role::Slider, 2);
    rest(&mut h);
    at(&mut h, to);
    turn(&mut h, 1.0);
    assert!(
        (14.05..15.1).contains(&h.state().size),
        "{}",
        h.state().size
    );
    assert_eq!(h.state().left, Vec2::ZERO, "the page stayed");
}

#[test]
fn a_page_scrolled_past_a_value_leaves_it_alone() {
    let mut h = values();
    h.run_steps(3);
    at(&mut h, pos2(20.0, 30.0));
    for _ in 0..3 {
        turn(&mut h, -1.0);
        rest(&mut h);
    }
    let st = h.state();
    assert!(st.left.y > 60.0, "{:?}", st.left);
    assert_eq!((st.number, st.whole, st.size), (0, 0, 14.0));
}
