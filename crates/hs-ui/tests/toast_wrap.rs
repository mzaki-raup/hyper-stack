//! A long toast wraps inside its box instead of running off the window's
//! edges (FEAT-0173 fix round: a server's refusal was one line wider than
//! the window). Measured headlessly with egui_kittest.

use std::cell::RefCell;

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use hs_core::tool::ToastLevel;
use hs_ui::toast::{TOAST_WIDTH, Toasts};

#[test]
fn a_long_toast_wraps_inside_its_box() {
    let text = "Cannot execute this query as it might involve data filtering and thus may have unpredictable performance. If you want to execute this query despite the performance unpredictability, use ALLOW FILTERING";
    let toasts = RefCell::new(Toasts::default());
    toasts.borrow_mut().push(ToastLevel::Error, text);
    let theme = hs_ui::theme::Theme::dark();
    let mut harness = Harness::builder()
        .with_size(hs_ui::egui::vec2(1000.0, 700.0))
        .build_ui(|ui| {
            toasts.borrow_mut().show(ui.ctx(), &theme);
        });
    harness.run_steps(2);
    let label = harness.get_by_label(text);
    let rect = label.rect();
    assert!(
        rect.width() <= TOAST_WIDTH,
        "the text is {} wide, wider than a toast ({TOAST_WIDTH})",
        rect.width()
    );
    assert!(rect.height() > 20.0, "it wrapped onto several lines");
    assert!(rect.left() >= 0.0 && rect.right() <= 1000.0, "{rect:?}");
}
