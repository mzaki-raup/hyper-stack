//! Two documents beside each other (docs/tools/nosql.md, FEAT-0236): the
//! open one, as it stands in its editor, and another of the results or one
//! that is pasted. Compared by path, so the order of keys is no difference.

use std::sync::Arc;

use hs_core::Services;
use hs_core::fielddiff::Side;
use hs_ui::diffview::DiffView;
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::theme::Theme;

use crate::store::Document;

const WIDTH: f32 = 1040.0;
const HEIGHT: f32 = 400.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum With {
    Pasted,
    /// One of the results, by its place in them.
    Result(usize),
}

pub(crate) struct CompareDialog {
    /// The open document's name and text.
    this: (String, String),
    /// The results as they were when it was opened.
    docs: Arc<Vec<Document>>,
    with: Option<With>,
    pasted: String,
    /// What the view was last asked to compare with.
    of: Option<(With, String)>,
    view: DiffView,
}

fn name(doc: &Document, i: usize) -> String {
    if doc.id.is_empty() {
        format!("#{}", i + 1)
    } else {
        doc.id.clone()
    }
}

impl CompareDialog {
    pub(crate) fn new(name: String, text: String, docs: Arc<Vec<Document>>) -> Self {
        Self {
            this: (name, text),
            docs,
            with: None,
            pasted: String::new(),
            of: None,
            view: DiffView::default(),
        }
    }

    /// Whether it stays open.
    pub(crate) fn show(&mut self, ctx: &egui::Context, s: &Services, theme: &Theme) -> bool {
        let mut open = true;
        self.view.take(s);
        // A modal of its own for each height it has (BUG-0236).
        let tall = self.view.has_table();
        let pasting = self.with == Some(With::Pasted);
        let id = egui::Id::new(("nosql-compare", tall, pasting));
        let modal = egui::Modal::new(id).show(ctx, |ui| {
            ui.set_width(WIDTH.min(ctx.content_rect().width() - 80.0));
            ui.heading(s.t("nosql-compare-title"));
            ui.add_space(form::ROW_GAP);
            let docs = self.docs.clone();
            let title = |w: With| match w {
                With::Pasted => s.t("nosql-compare-pasted"),
                With::Result(i) => name(&docs[i], i),
            };
            let mark = |w: With| match w {
                With::Pasted => form::Mark::glyph(ph::CLIPBOARD_TEXT, Some(theme.accent)),
                With::Result(i) => {
                    form::Mark::glyph(ph::BRACKETS_CURLY, Some(hs_ui::palette8::by_index(i)))
                }
            };
            form::centred_row_wrapped(ui, |ui| {
                ui.label(
                    s.i18n
                        .t_args("nosql-compare-with", &[("name", &self.this.0)]),
                );
                let (icon, text) = match self.with {
                    Some(w) => (mark(w), title(w)),
                    None => (
                        form::Mark::glyph(ph::FILES, Some(theme.text_muted)),
                        s.t("nosql-compare-pick"),
                    ),
                };
                let combo =
                    form::growing_combo(ui, egui::Id::new("nosql-compare-with")).width(360.0);
                form::mark_combo(ui, combo, icon, text, |ui| {
                    ui.spacing_mut().item_spacing.y = form::MENU_ROW_GAP;
                    let results = (0..self.docs.len()).map(With::Result);
                    for w in std::iter::once(With::Pasted).chain(results) {
                        form::mark_selectable_value(ui, &mut self.with, Some(w), mark(w), title(w));
                    }
                });
            });
            ui.add_space(form::PANE_GAP);
            if self.with == Some(With::Pasted) {
                egui::ScrollArea::vertical()
                    .id_salt("nosql-compare-pasted")
                    .max_height(130.0)
                    .show(ui, |ui| {
                        let width = ui.available_width();
                        form::code_field_width(ui, &mut self.pasted, 6, width);
                    });
                ui.add_space(form::PANE_GAP);
            }
            self.follow(s, title);
            if self.view.is_empty() {
                let key = if self.with == Some(With::Pasted) && !self.pasted.trim().is_empty() {
                    "nosql-compare-bad"
                } else {
                    "nosql-compare-hint"
                };
                form::hint(ui, theme, &s.t(key));
            }
            if tall {
                let left = if self.with == Some(With::Pasted) {
                    HEIGHT - 150.0
                } else {
                    HEIGHT
                };
                ui.allocate_ui(egui::vec2(ui.available_width(), left), |ui| {
                    ui.set_min_height(left);
                    self.view.show(ui, s, theme);
                });
            } else {
                self.view.show(ui, s, theme);
            }
            ui.add_space(form::ROW_GAP);
            hs_ui::dialog::button_row(ui, |ui| {
                if form::button(ui, theme, ph::X, &s.t("close")).clicked() {
                    open = false;
                }
            });
        });
        open && !modal.should_close()
    }

    /// Compare again when what it is beside has changed.
    fn follow(&mut self, s: &Services, title: impl Fn(With) -> String) {
        let Some(w) = self.with else {
            return;
        };
        if self
            .of
            .as_ref()
            .is_some_and(|(of, text)| *of == w && (w != With::Pasted || *text == self.pasted))
        {
            return;
        }
        self.of = Some((w, self.pasted.clone()));
        self.view.clear();
        let other = match w {
            With::Result(i) => crate::flatten::pretty(&self.docs[i].json),
            // Half a document is not compared as lines.
            With::Pasted if serde_json::from_str::<serde_json::Value>(&self.pasted).is_err() => {
                return;
            }
            With::Pasted => self.pasted.clone(),
        };
        let side = |text: String| {
            Arc::new(Side {
                facts: Vec::new(),
                text: Some(text),
            })
        };
        let names = (self.this.0.clone(), title(w));
        self.view
            .start(s, names, side(self.this.1.clone()), side(other));
    }
}
