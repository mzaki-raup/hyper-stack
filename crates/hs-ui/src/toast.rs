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
}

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
        };
        self.remember(t.clone());
        self.live.push(t);
    }

    /// One for a user who is not looking: in the history now, on screen
    /// once [`Toasts::back`] says they are here again.
    pub fn push_away(&mut self, level: ToastLevel, text: impl Into<String>, opens: Opens) {
        let t = Toast {
            level,
            text: text.into(),
            at: Instant::now(),
            opens: Some(opens),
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

    pub fn show(&mut self, ctx: &egui::Context, theme: &Theme) {
        let ttl = |l: ToastLevel| match l {
            ToastLevel::Error => Duration::from_secs(8),
            ToastLevel::Warning => Duration::from_secs(6),
            _ => Duration::from_secs(4),
        };
        self.live.retain(|t| t.at.elapsed() < ttl(t.level));
        if self.live.is_empty() {
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(250));
        egui::Area::new(egui::Id::new("hs-toasts"))
            .order(egui::Order::Tooltip)
            .anchor(Align2::RIGHT_BOTTOM, Vec2::new(-16.0, -40.0))
            .interactable(false)
            .show(ctx, |ui| {
                for t in self.live.iter().rev() {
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
                                });
                            });
                        });
                    ui.add_space(6.0);
                }
            });
    }
}
