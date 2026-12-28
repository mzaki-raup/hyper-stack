//! Files dropped on the window from the system's file manager: the outline
//! while they hover, and the question an upload asks first (docs/04,
//! FEAT-0222).

use std::path::{Path, PathBuf};

use hs_core::i18n::I18n;

use crate::dialog::DialogResult;
use crate::icons::ph;
use crate::theme::Theme;

/// How many names the question spells out before it counts the rest.
const NAMES_SHOWN: usize = 3;

/// The outline over `rect` while files hover, with what letting go does.
pub fn outline(ctx: &egui::Context, theme: &Theme, rect: egui::Rect, text: &str) {
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Foreground,
        egui::Id::new("hs-drop-outline"),
    ));
    let rect = rect.shrink(2.0);
    painter.rect(
        rect,
        6.0,
        theme.accent.gamma_multiply(0.14),
        egui::Stroke::new(2.0, theme.accent),
        egui::StrokeKind::Inside,
    );
    let room = (rect.width() - 64.0).clamp(80.0, 520.0);
    let galley = painter.layout(
        format!("{}  {text}", ph::DOWNLOAD_SIMPLE),
        egui::FontId::proportional(16.0),
        theme.text,
        room,
    );
    let card = egui::Rect::from_center_size(rect.center(), galley.size() + egui::vec2(32.0, 24.0));
    painter.rect(
        card,
        6.0,
        theme.surface,
        egui::Stroke::new(1.0, theme.accent),
        egui::StrokeKind::Inside,
    );
    painter.galley(card.center() - galley.size() / 2.0, galley, theme.text);
}

/// The items' own names: the first few, then how many more there are.
pub fn names(paths: &[PathBuf]) -> String {
    let name = |p: &Path| {
        p.file_name().map_or_else(
            || p.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        )
    };
    let shown: Vec<String> = paths.iter().take(NAMES_SHOWN).map(|p| name(p)).collect();
    let more = paths.len() - shown.len();
    if more > 0 {
        format!("{} (+{more})", shown.join(", "))
    } else {
        shown.join(", ")
    }
}

/// A drop that waits for its answer: an upload sends files out of this
/// machine and replaces what has the same name, and letting go of the
/// mouse in the wrong place is easily done.
pub struct DropAsk<T> {
    held: Option<(T, String, Vec<PathBuf>)>,
}

impl<T> Default for DropAsk<T> {
    fn default() -> Self {
        Self { held: None }
    }
}

impl<T> DropAsk<T> {
    /// Ask about uploading `paths` to `target`, which the question calls
    /// `place`.
    pub fn ask(&mut self, target: T, place: String, paths: Vec<PathBuf>) {
        self.held = Some((target, place, paths));
    }

    pub fn is_asking(&self) -> bool {
        self.held.is_some()
    }

    /// Draw the question; the target and the files once it is answered
    /// with Upload.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        theme: &Theme,
        i18n: &I18n,
        id: &str,
    ) -> Option<(T, Vec<PathBuf>)> {
        let (_, place, paths) = self.held.as_ref()?;
        match crate::dialog::confirm(
            ctx,
            theme,
            id,
            &i18n.t("drop-upload-title"),
            &i18n.t_args(
                "drop-upload-body",
                &[("names", &names(paths)), ("place", place)],
            ),
            &format!("{} {}", ph::UPLOAD_SIMPLE, i18n.t("drop-upload")),
            &i18n.t("cancel"),
            false,
        ) {
            DialogResult::Ok => self.held.take().map(|(target, _, paths)| (target, paths)),
            DialogResult::Cancel => {
                self.held = None;
                None
            }
            DialogResult::Open => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_question_names_three_and_counts_the_rest() {
        let paths = |n: usize| -> Vec<PathBuf> {
            (1..=n)
                .map(|i| PathBuf::from(format!("in/{i}.txt")))
                .collect()
        };
        assert_eq!(names(&paths(1)), "1.txt");
        assert_eq!(names(&paths(3)), "1.txt, 2.txt, 3.txt");
        assert_eq!(names(&paths(5)), "1.txt, 2.txt, 3.txt (+2)");
    }
}
