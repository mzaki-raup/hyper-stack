//! Toasts with a history (docs/02 §1 "Notifications").

use std::time::{Duration, Instant};

use egui::{Align2, Color32, CornerRadius, Vec2};
use hs_core::tool::ToastLevel;

use crate::theme::Theme;

/// How wide a toast may grow; longer text wraps inside it.
pub const TOAST_WIDTH: f32 = 360.0;

#[derive(Debug, Clone)]
pub struct Toast {
    pub level: ToastLevel,
    pub text: String,
    pub at: Instant,
    /// What a click on it in the notifications opens.
    pub opens: Option<Opens>,
    /// The one thing it offers to do while it is on screen (FEAT-0262).
    pub action: Option<ToastAction>,
}

/// A toast's button: its label, and the command a click hands back from
/// [`Toasts::show`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToastAction {
    pub icon: &'static str,
    pub label: String,
    pub command: String,
}

/// How long a toast with a button stays: long enough to read it and
/// reach the button.
pub const ACTION_TTL: Duration = Duration::from_secs(8);

/// The activity a notification came from, and its tab where one is known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Opens {
    pub tool: String,
    pub tab: Option<u64>,
}

#[derive(Default)]
pub struct Toasts {
    live: Vec<Toast>,
    /// Said while another window was in front: shown on the way back.
    held: Vec<Toast>,
    pub history: Vec<Toast>,
}

impl Toasts {
    pub fn push(&mut self, level: ToastLevel, text: impl Into<String>) {
        let t = Toast {
            level,
            text: text.into(),
            at: Instant::now(),
            opens: None,
            action: None,
        };
        self.remember(t.clone());
        self.live.push(t);
    }

    /// One with a button. The history keeps what was said, not the
    /// button: what it offered is over once the toast is gone.
    pub fn push_action(&mut self, level: ToastLevel, text: impl Into<String>, action: ToastAction) {
        let t = Toast {
            level,
            text: text.into(),
            at: Instant::now(),
            opens: None,
            action: None,
        };
        self.remember(t.clone());
        self.live.push(Toast {
            action: Some(action),
            ..t
        });
    }

    /// The newest toast's command, taken as its button would take it:
    /// the keyboard's way to the same action.
    pub fn take_action(&mut self) -> Option<String> {
        let at = self.live.iter().rposition(|t| t.action.is_some())?;
        self.live.remove(at).action.map(|a| a.command)
    }

    /// One for a user who is not looking: in the history now, on screen
    /// once [`Toasts::back`] says they are here again.
    pub fn push_away(&mut self, level: ToastLevel, text: impl Into<String>, opens: Opens) {
        let t = Toast {
            level,
            text: text.into(),
            at: Instant::now(),
            opens: Some(opens),
            action: None,
        };
        self.remember(t.clone());
        self.held.push(t);
    }

    /// The user is back at the window.
    pub fn back(&mut self) {
        let now = Instant::now();
        self.live
            .extend(self.held.drain(..).map(|t| Toast { at: now, ..t }));
    }

    fn remember(&mut self, t: Toast) {
        self.history.push(t);
        if self.history.len() > 200 {
            self.history.remove(0);
        }
    }

    /// Clear the retained notification history and its visible toasts.
    pub fn clear(&mut self) {
        self.history.clear();
        self.live.clear();
        self.held.clear();
    }

    /// Draws the toasts. Returns the command of a toast whose button
    /// was clicked; that toast is gone.
    pub fn show(&mut self, ctx: &egui::Context, theme: &Theme) -> Option<String> {
        let ttl = |t: &Toast| match t.level {
            _ if t.action.is_some() => ACTION_TTL,
            ToastLevel::Error => Duration::from_secs(8),
            ToastLevel::Warning => Duration::from_secs(6),
            _ => Duration::from_secs(4),
        };
        self.live.retain(|t| t.at.elapsed() < ttl(t));
        if self.live.is_empty() {
            return None;
        }
        // Only a toast with a button takes the pointer; the others let a
        // click through to what is under them, as before.
        let interactable = self.live.iter().any(|t| t.action.is_some());
        let mut clicked = None;
        ctx.request_repaint_after(Duration::from_millis(250));
        egui::Area::new(egui::Id::new("hs-toasts"))
            .order(egui::Order::Tooltip)
            .anchor(Align2::RIGHT_BOTTOM, Vec2::new(-16.0, -40.0))
            .interactable(interactable)
            .show(ctx, |ui| {
                for (at, t) in self.live.iter().enumerate().rev() {
                    let (icon, colour) = match t.level {
                        ToastLevel::Info => (crate::icons::INFO, theme.secondary),
                        ToastLevel::Success => (crate::icons::CHECK, theme.success),
                        ToastLevel::Warning => (crate::icons::WARNING, theme.warning),
                        ToastLevel::Error => (crate::icons::ERROR, theme.error),
                    };
                    egui::Frame::new()
                        .fill(theme.surface)
                        .stroke(egui::Stroke::new(1.0, colour))
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(egui::Margin::symmetric(12, 8))
                        .shadow(egui::epaint::Shadow {
                            offset: [0, 2],
                            blur: 8,
                            spread: 0,
                            color: Color32::from_black_alpha(70),
                        })
                        .show(ui, |ui| {
                            ui.set_max_width(TOAST_WIDTH);
                            // The text in a column of its own: a label in a
                            // horizontal row is never wrapped, and a long
                            // message ran off both edges of the window.
                            ui.horizontal_top(|ui| {
                                ui.colored_label(colour, icon);
                                ui.vertical(|ui| {
                                    ui.set_max_width(TOAST_WIDTH - 24.0);
                                    ui.add(
                                        egui::Label::new(hs_core::presentation::shown(&t.text))
                                            .wrap(),
                                    );
                                    if let Some(a) = &t.action {
                                        ui.add_space(crate::form::PANE_GAP);
                                        if crate::form::button(ui, theme, a.icon, &a.label)
                                            .clicked()
                                        {
                                            clicked = Some(at);
                                        }
                                    }
                                });
                            });
                        });
                    ui.add_space(6.0);
                }
            });
        clicked
            .map(|at| self.live.remove(at))
            .and_then(|t| t.action)
            .map(|a| a.command)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn undo(command: &str) -> ToastAction {
        ToastAction {
            icon: crate::icons::CHECK,
            label: "Undo".into(),
            command: command.into(),
        }
    }

    /// FEAT-0262: a toast's action is taken once, newest first, and the
    /// history keeps the words without the button.
    #[test]
    fn a_toasts_action_is_taken_once_newest_first() {
        let mut t = Toasts::default();
        t.push_action(ToastLevel::Info, "A was deleted.", undo("undo:a"));
        t.push(ToastLevel::Success, "Saved.");
        t.push_action(ToastLevel::Info, "B was deleted.", undo("undo:b"));
        assert_eq!(t.history.len(), 3);
        assert!(t.history.iter().all(|h| h.action.is_none()));
        assert_eq!(t.take_action().as_deref(), Some("undo:b"));
        assert_eq!(t.take_action().as_deref(), Some("undo:a"));
        assert_eq!(t.take_action(), None);
        assert_eq!(t.live.len(), 1, "the plain toast is still showing");
    }

    /// A click on the button hands its command back and takes the toast
    /// away; a frame with no click hands back nothing.
    #[test]
    fn a_click_on_the_button_hands_back_its_command() {
        let theme = Theme::dark();
        let mut t = Toasts::default();
        t.push_action(ToastLevel::Info, "A was deleted.", undo("undo:a"));
        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
        let frame = |ctx: &egui::Context, t: &mut Toasts, events: Vec<egui::Event>| {
            let mut got = None;
            let input = egui::RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            };
            let _ = ctx.run_ui(input, |ui| {
                got = t.show(ui.ctx(), &theme);
            });
            got
        };
        assert_eq!(frame(&ctx, &mut t, Vec::new()), None);
        assert_eq!(frame(&ctx, &mut t, Vec::new()), None);
        // The button is the toast's last row, at the area's bottom right.
        let at = egui::pos2(800.0 - 16.0 - 12.0 - 30.0, 600.0 - 40.0 - 6.0 - 8.0 - 12.0);
        let press = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        assert_eq!(
            frame(
                &ctx,
                &mut t,
                vec![egui::Event::PointerMoved(at), press(true)]
            ),
            None
        );
        assert_eq!(
            frame(&ctx, &mut t, vec![press(false)]).as_deref(),
            Some("undo:a")
        );
        assert_eq!(frame(&ctx, &mut t, Vec::new()), None);
        assert!(t.live.is_empty());
    }
}
