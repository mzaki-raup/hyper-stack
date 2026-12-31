//! Drag to scroll with the mouse, and the wheel over a slider or a number
//! field (docs/04, FEAT-0263).
//!
//! egui scrolls by dragging on touch screens alone, and asks each scroll
//! area for it. Here one plugin does it for all of them, dropdowns and
//! tables too: a drag that no widget took is handed on as scrolling, with
//! the pointer held where it began, so the area under it is the one that
//! scrolls wherever the hand goes. What takes drags itself - text being
//! selected, a slider, an edge, a row that can be moved, a canvas, a
//! terminal - keeps them.

use egui::accesskit::{Action, ActionRequest, TreeId};
use egui::{
    Context, CursorIcon, DragAndDrop, Event, Id, Modifiers, MouseWheelUnit, PointerButton, Pos2,
    RawInput, Response, TouchPhase, Ui, Vec2, Widget,
};

/// A wheel that rested this long, in seconds, starts anew.
const PAUSE: f64 = 0.3;
/// How far the pointer must go, after the wheel scrolled something under
/// it, before the wheel may change a value.
const MOVED: f32 = 4.0;
/// Points of a touchpad's scrolling that make a notch.
const NOTCH: f32 = 40.0;
/// Notches kept waiting, one being taken a frame at best.
const MOST: f32 = 20.0;
/// The most steps asked for at once to move a value by one notch.
const TRIES: u32 = 16;

/// Turn both on. Once per context.
pub fn install(ctx: &Context) {
    ctx.add_plugin(Scroll::default());
}

#[derive(Default)]
struct Scroll {
    /// Where the pointer is during a drag that scrolls. egui is not told.
    held: Option<Pos2>,
    /// The value under the pointer, as of the last frame.
    under: Option<Id>,
    /// The value the wheel is changing.
    turning: Option<Id>,
    /// Notches still to go, a touchpad's being parts of one.
    notches: f32,
    /// Steps asked for this notch, 0 before the first try, and whether the
    /// value moved.
    asked: u32,
    moved: bool,
    /// When the wheel last turned, and where it scrolled something.
    last: Option<f64>,
    scrolled: Option<Pos2>,
}

impl egui::Plugin for Scroll {
    fn debug_name(&self) -> &'static str {
        "hs-scroll"
    }

    fn input_hook(&mut self, ctx: &Context, input: &mut RawInput) {
        self.wheel(ctx, input);
        self.step(ctx, input);
        self.drag(ctx, input);
    }

    fn on_end_pass(&mut self, ui: &mut Ui) {
        if self.held.is_some() {
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        }
    }
}

fn wheel_event(phase: TouchPhase, delta: Vec2) -> Event {
    Event::MouseWheel {
        unit: MouseWheelUnit::Point,
        delta,
        phase,
        modifiers: Modifiers::NONE,
    }
}

impl Scroll {
    /// Hand a drag nobody took on as scrolling.
    fn drag(&mut self, ctx: &Context, input: &mut RawInput) {
        let mut out = Vec::new();
        if self.held.is_none() {
            let at = ctx.input(|i| {
                let p = &i.pointer;
                let only = p.primary_down() && !p.secondary_down() && !p.middle_down();
                p.interact_pos()
                    .filter(|_| only && p.is_decidedly_dragging() && !i.any_touches())
            });
            let Some(at) = at else {
                return;
            };
            if ctx.dragged_id().is_some() || DragAndDrop::has_any_payload(ctx) {
                return;
            }
            self.held = Some(at);
            // A gesture with a start and an end is not smoothed: the content
            // stays under the hand.
            // The pointer may have left the window in the meantime.
            out.push(Event::PointerMoved(at));
            out.push(wheel_event(TouchPhase::Start, Vec2::ZERO));
        }
        for event in std::mem::take(&mut input.events) {
            let Some(at) = &mut self.held else {
                out.push(event);
                continue;
            };
            match event {
                Event::PointerMoved(to) => {
                    out.push(wheel_event(TouchPhase::Move, to - *at));
                    *at = to;
                }
                // Windows goes on telling where a held pointer is outside
                // the window.
                Event::PointerGone => {}
                Event::PointerButton {
                    button: PointerButton::Primary,
                    pressed: false,
                    ..
                }
                | Event::WindowFocused(false) => {
                    out.push(wheel_event(TouchPhase::End, Vec2::ZERO));
                    out.push(Event::PointerMoved(*at));
                    out.push(event);
                    self.held = None;
                }
                other => out.push(other),
            }
        }
        input.events = out;
    }

    /// Turn the wheel over a value into steps of it.
    fn wheel(&mut self, ctx: &Context, input: &mut RawInput) {
        let under = self.under.take();
        let turned = |e: &Event| matches!(e, Event::MouseWheel { modifiers, .. } if !modifiers.command && !modifiers.ctrl);
        if !input.events.iter().any(turned) {
            return;
        }
        let now = input.time.unwrap_or_else(|| ctx.input(|i| i.time));
        let at = ctx.input(|i| i.pointer.latest_pos());
        let rested = self.last.is_none_or(|t| now - t > PAUSE);
        self.last = Some(now);
        // A page being scrolled brings values under the pointer: those are
        // passed over until the pointer goes to one.
        let went = match (at, self.scrolled) {
            (Some(at), Some(from)) => at.distance(from) > MOVED,
            _ => true,
        };
        let value = under.filter(|id| self.turning == Some(*id) || (rested && went));
        if self.turning != value {
            self.notches = 0.0;
            self.asked = 0;
        }
        self.turning = value;
        if value.is_none() {
            self.scrolled = at;
            return;
        }
        self.scrolled = None;
        input.events.retain(|e| {
            if !turned(e) {
                return true;
            }
            if let Event::MouseWheel { unit, delta, .. } = e {
                self.notches += match unit {
                    MouseWheelUnit::Point => delta.y / NOTCH,
                    MouseWheelUnit::Line | MouseWheelUnit::Page => delta.y,
                };
            }
            false
        });
        self.notches = self.notches.clamp(-MOST, MOST);
    }

    /// Ask the value for its next step, as a screen reader would, so it
    /// keeps its own range. A whole number that moves by 0.25 a pixel, or a
    /// slider showing two decimals, may round a step away; more are asked
    /// for until it moves.
    fn step(&mut self, ctx: &Context, input: &mut RawInput) {
        if self.asked > 0 && self.moved {
            self.notches -= self.notches.signum();
            self.asked = 0;
        }
        let Some(id) = self.turning.filter(|_| self.notches.abs() >= 1.0) else {
            return;
        };
        self.asked = (self.asked * 2).max(1);
        self.moved = false;
        if self.asked > TRIES {
            // At the end of its range, or gone.
            self.notches = 0.0;
            self.asked = 0;
            return;
        }
        let action = if self.notches > 0.0 {
            Action::Increment
        } else {
            Action::Decrement
        };
        for _ in 0..self.asked {
            input
                .events
                .push(Event::AccessKitActionRequest(ActionRequest {
                    action,
                    target_tree: TreeId::ROOT,
                    target_node: id.accesskit_id(),
                    data: None,
                }));
        }
        ctx.request_repaint();
    }
}

/// A slider or a number field the wheel changes while the pointer is on it:
/// up for more. [`crate::form::slider`] has it built in.
pub struct Wheel<W>(pub W);

impl<W: Widget> Widget for Wheel<W> {
    fn ui(self, ui: &mut Ui) -> Response {
        let r = ui.add(self.0);
        if r.enabled() && (r.contains_pointer() || r.changed()) {
            r.ctx.with_plugin(|p: &mut Scroll| {
                if r.contains_pointer() {
                    p.under = Some(r.id);
                }
                p.moved |= r.changed() && p.turning == Some(r.id);
            });
        }
        r
    }
}
