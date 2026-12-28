//! Dropping: files from the system's file manager (docs/04, FEAT-0222)
//! and items dragged from one tool to another (FEAT-0223). The outline
//! while something hovers, the question an upload asks first, and the
//! payload a drag inside the window carries.

use std::path::{Path, PathBuf};

use std::sync::Arc;

use hs_core::i18n::I18n;
use hs_core::tool::DragItem;

use crate::dialog::DialogResult;
use crate::icons::ph;
use crate::theme::Theme;

/// How many names the question spells out before it counts the rest.
const NAMES_SHOWN: usize = 3;

/// How long a drag rests on a tab before the tab comes to the front.
const SPRING_SECONDS: f64 = 0.6;
/// The tab a drag rests on and since when, in egui's memory.
const SPRING_KEY: &str = "hs-drag-spring";

/// What a drag inside the window carries, and the name shown beside the
/// pointer.
#[derive(Debug, Clone, PartialEq)]
pub struct Dragged {
    pub label: String,
    pub item: DragItem,
}

/// Start dragging `item`: called on the frame its row or cell reports the
/// drag. egui drops the payload when the button is let go or Escape is
/// pressed.
pub fn start(ctx: &egui::Context, label: impl Into<String>, item: DragItem) {
    // The last drag may have ended while it rested on a tab.
    ctx.data_mut(|d| d.remove::<(egui::Id, f64)>(egui::Id::new(SPRING_KEY)));
    egui::DragAndDrop::set_payload(
        ctx,
        Dragged {
            label: label.into(),
            item,
        },
    );
}

/// What is being dragged from one tool to another now.
pub fn dragged(ctx: &egui::Context) -> Option<Arc<Dragged>> {
    egui::DragAndDrop::payload::<Dragged>(ctx)
}

/// The dragged item's name beside the pointer.
pub fn ghost(ctx: &egui::Context, theme: &Theme, label: &str) {
    let Some(at) = ctx.pointer_latest_pos() else {
        return;
    };
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Tooltip,
        egui::Id::new("hs-drag-ghost"),
    ));
    let mut job = egui::text::LayoutJob::simple_singleline(
        label.lines().next().unwrap_or_default().to_string(),
        egui::FontId::proportional(13.0),
        theme.text,
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width(260.0);
    let galley = painter.layout_job(job);
    let rect = egui::Rect::from_min_size(
        at + egui::vec2(14.0, 10.0),
        galley.size() + egui::vec2(16.0, 10.0),
    );
    painter.rect(
        rect,
        4.0,
        theme.surface,
        egui::Stroke::new(1.0, theme.border),
        egui::StrokeKind::Inside,
    );
    painter.galley(rect.min + egui::vec2(8.0, 5.0), galley, theme.text);
}

/// Whether a drag has rested on `rect` (a tab, an activity) long enough to
/// bring it to the front, so the drop can land in it. True once per rest.
pub fn spring(ctx: &egui::Context, id: egui::Id, rect: egui::Rect) -> bool {
    let key = egui::Id::new(SPRING_KEY);
    if dragged(ctx).is_none() {
        return false;
    }
    let over = ctx.pointer_latest_pos().is_some_and(|p| rect.contains(p));
    let now = ctx.input(|i| i.time);
    let resting: Option<(egui::Id, f64)> = ctx.data(|d| d.get_temp(key));
    match resting {
        Some((on, _)) if on == id && !over => {
            ctx.data_mut(|d| d.remove::<(egui::Id, f64)>(key));
            false
        }
        Some((on, since)) if on == id => {
            let due = now - since >= SPRING_SECONDS;
            if due {
                ctx.data_mut(|d| d.insert_temp(key, (id, f64::INFINITY)));
            } else if since.is_finite() {
                ctx.request_repaint_after(std::time::Duration::from_millis(50));
            }
            due
        }
        _ if over => {
            ctx.data_mut(|d| d.insert_temp(key, (id, now)));
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
            false
        }
        _ => false,
    }
}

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

#[cfg(test)]
mod spring_tests {
    use super::*;

    /// A pointer resting on a 100 x 30 tab, a frame every 0.1 s.
    fn frame(ctx: &egui::Context, time: f64, at: egui::Pos2, begin: bool) -> bool {
        let tab = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(100.0, 30.0));
        let input = egui::RawInput {
            time: Some(time),
            events: vec![egui::Event::PointerMoved(at)],
            ..Default::default()
        };
        let mut due = false;
        let _ = ctx.run_ui(input, |ui| {
            if begin {
                let item = DragItem::Files(Vec::new());
                start(ui.ctx(), "a", item);
            }
            due = spring(ui.ctx(), egui::Id::new("tab"), tab);
        });
        due
    }

    fn rest(ctx: &egui::Context, from: f64, at: egui::Pos2) -> Vec<bool> {
        (0..10)
            .map(|i| frame(ctx, from + f64::from(i) * 0.1, at, i == 0))
            .collect()
    }

    #[test]
    fn a_resting_drag_brings_a_tab_forward_once() {
        let on = egui::pos2(50.0, 15.0);
        let ctx = egui::Context::default();
        let due = rest(&ctx, 0.0, on);
        assert_eq!(due.iter().filter(|d| **d).count(), 1);
        assert!(!due[..6].contains(&true), "it waits first: {due:?}");
        // The next drag waits as long, though the last ended on the tab.
        let again = rest(&ctx, 50.0, on);
        assert!(!again[..6].contains(&true), "{again:?}");
        assert!(again.contains(&true));
        // Beside the tab, or with nothing dragged, it stays.
        assert!(!rest(&ctx, 90.0, egui::pos2(300.0, 15.0)).contains(&true));
        let idle = egui::Context::default();
        assert!(!(0..10).any(|i| frame(&idle, f64::from(i) * 0.1, on, false)));
    }
}
