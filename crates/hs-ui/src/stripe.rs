//! A tool-window stripe: the narrow column of icon buttons beside a work
//! pane's side column, each showing or hiding one view of it (the
//! Editor's Project, Commit, Structure; its Terminal, Problems, Debug)
//! (FEAT-0180).
//!
//! A stripe button is an icon with a tooltip, like a rail entry: the
//! tooltip carries the view's name and its keys.

use egui::{Color32, CornerRadius, Vec2};

use crate::theme::Theme;
use crate::tip::TipExt;

/// The stripe's width: a button and its margin on both sides.
pub const WIDTH: f32 = 40.0;
/// A button's side.
pub const BUTTON: f32 = 30.0;
/// The picture or glyph inside a button.
const ICON: f32 = 18.0;

/// One button of a stripe.
pub struct Item<'a> {
    pub glyph: &'a str,
    /// The view's Material picture, drawn instead of the glyph.
    pub image: Option<egui::ImageSource<'static>>,
    /// The glyph's colour: the view's own, so no two neighbours match.
    pub colour: Color32,
    /// The view's name and keys, for the tooltip.
    pub tip: String,
    /// The view is showing.
    pub selected: bool,
}

/// Draw one button, centred in the stripe. A showing view is filled with
/// the accent; hover washes the button and never moves or grows it.
pub fn button(ui: &mut egui::Ui, theme: &Theme, item: Item<'_>) -> egui::Response {
    let (cell, resp) = ui.allocate_exact_size(
        Vec2::new(ui.available_width().max(BUTTON), BUTTON),
        egui::Sense::click(),
    );
    let rect = egui::Rect::from_center_size(cell.center(), Vec2::splat(BUTTON));
    if item.selected {
        ui.painter().rect_filled(
            rect,
            CornerRadius::same(6),
            theme.accent.linear_multiply(0.28),
        );
    } else if resp.hovered() {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(6), theme.surface_hover);
    }
    match item.image {
        Some(src) => {
            let r = egui::Rect::from_center_size(rect.center(), Vec2::splat(ICON));
            egui::Image::new(src).paint_at(ui, r);
        }
        None => {
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                item.glyph,
                egui::FontId::proportional(ICON),
                item.colour,
            );
        }
    }
    let label = item.tip.clone();
    resp.widget_info(move || egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &label));
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        .tip(item.tip)
}

/// The rule between a stripe's groups, with air above and below it.
pub fn rule(ui: &mut egui::Ui, theme: &Theme) {
    ui.add_space(4.0);
    let (rect, _) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), egui::Sense::hover());
    ui.painter().hline(
        rect.shrink2(Vec2::new(8.0, 0.0)).x_range(),
        rect.center().y,
        egui::Stroke::new(1.0, theme.border),
    );
    ui.add_space(4.0);
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    #[test]
    fn a_stripe_button_is_found_by_its_name_and_clicks() {
        let theme = Theme::dark();
        let mut harness = Harness::new_ui_state(
            |ui, clicked: &mut bool| {
                ui.set_width(WIDTH);
                let r = button(
                    ui,
                    &theme,
                    Item {
                        glyph: "P",
                        image: None,
                        colour: theme.accent,
                        tip: "Project (Alt+1)".into(),
                        selected: *clicked,
                    },
                );
                // The button is as wide as the stripe and one size, shown
                // or not.
                assert_eq!(r.rect.height(), BUTTON);
                if r.clicked() {
                    *clicked = true;
                }
            },
            false,
        );
        harness.run();
        harness.get_by_label("Project (Alt+1)").click();
        harness.run();
        assert!(*harness.state());
    }
}
