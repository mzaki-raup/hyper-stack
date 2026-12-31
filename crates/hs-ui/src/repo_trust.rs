//! The question a repository's own filter commands wait for (BUG-0221):
//! a bar over the repository's changes, and the dialog that shows the
//! commands before they are trusted. One drawing for the Git activity and
//! the Editor's Commit column.

use crate::form;
use crate::icons::ph;
use crate::theme::Theme;

/// The texts, from Fluent.
pub struct Labels {
    notice: String,
    review: String,
    title: String,
    body: String,
    trust: String,
    cancel: String,
}

impl Labels {
    pub fn fluent(t: impl Fn(&str) -> String) -> Self {
        Self {
            notice: t("git-trust-notice"),
            review: t("git-trust-review"),
            title: t("git-trust-title"),
            body: t("git-trust-body"),
            trust: t("git-trust-ok"),
            cancel: t("cancel"),
        }
    }
}

/// Draw the bar, and the dialog while `open`. `commands` are the config
/// keys with the command each names. True on the frame the user trusts
/// them.
pub fn bar(
    ui: &mut egui::Ui,
    theme: &Theme,
    labels: &Labels,
    commands: &[(String, String)],
    open: &mut bool,
) -> bool {
    egui::Frame::new()
        .fill(theme.warning.linear_multiply(0.12))
        .inner_margin(egui::Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            form::centred_row_wrapped(ui, |ui| {
                ui.label(
                    egui::RichText::new(format!("{} {}", ph::WARNING, labels.notice)).strong(),
                );
                if form::button(ui, theme, ph::SHIELD_CHECK, &labels.review).clicked() {
                    *open = true;
                }
            });
        });
    if !*open {
        return false;
    }
    let mut trusted = false;
    let modal =
        egui::Modal::new(egui::Id::new(("hs-repo-trust", commands.len()))).show(ui.ctx(), |ui| {
            ui.set_width(520.0);
            ui.heading(&labels.title);
            ui.add_space(6.0);
            ui.label(&labels.body);
            ui.add_space(form::ROW_GAP);
            let rows = commands.len().clamp(1, 8) as f32;
            let line =
                ui.text_style_height(&egui::TextStyle::Monospace) + ui.spacing().item_spacing.y;
            let height = rows * 2.0 * line + 8.0;
            form::scroll_well(ui, theme, "hs-repo-trust-commands", Some(height), |ui| {
                for (key, command) in commands {
                    ui.label(egui::RichText::new(key).monospace().color(theme.text_muted));
                    ui.label(egui::RichText::new(command).monospace());
                }
            });
            ui.add_space(12.0);
            crate::dialog::button_row(ui, |ui| {
                let ok = egui::Button::new(
                    egui::RichText::new(format!("{} {}", ph::SHIELD_CHECK, labels.trust))
                        .color(egui::Color32::WHITE),
                )
                .fill(theme.error)
                .corner_radius(egui::CornerRadius::same(4));
                if form::sized_button(ui, ok, &labels.trust).clicked() {
                    trusted = true;
                }
                ui.add_space(form::BUTTON_GAP - ui.spacing().item_spacing.x);
                if form::button(ui, theme, ph::X, &labels.cancel).clicked() {
                    *open = false;
                }
            });
        });
    if modal.should_close() || trusted {
        *open = false;
    }
    trusted
}
