//! The Export dialog (docs/tools/nosql.md §10): what is written, and as what.

use hs_core::Services;
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::theme::Theme;

use crate::export::Format;
use crate::index_ui::Answer;
use crate::store::{ContainerRef, Query, StoreKind};

pub(crate) struct ExportForm {
    kind: StoreKind,
    pub container: ContainerRef,
    /// The query on screen, when it has a filter.
    query: Option<Query>,
    filtered: bool,
    pub format: Format,
}

impl ExportForm {
    pub fn new(kind: StoreKind, container: ContainerRef, on_screen: Query) -> Self {
        let filter = on_screen.filter.trim();
        let query = (!filter.is_empty() && filter != "{}").then_some(on_screen);
        Self {
            kind,
            container,
            filtered: query.is_some(),
            query,
            format: Format::Json,
        }
    }

    /// What the choice reads: the query on screen, or everything.
    pub fn query(&self) -> Query {
        match &self.query {
            Some(q) if self.filtered => q.clone(),
            _ => Query::default(),
        }
    }

    /// The whole container, whose count the tree knows.
    pub fn is_whole(&self) -> bool {
        self.query.is_none() || !self.filtered
    }

    pub fn show(&mut self, ctx: &egui::Context, s: &Services, theme: &Theme) -> Answer {
        let mut answer = Answer::Open;
        let id = egui::Id::new(("nosql-export", self.kind.label()));
        egui::Modal::new(id).show(ctx, |ui| {
            ui.set_width(520.0);
            ui.heading(s.t("nosql-export-title"));
            form::hint(
                ui,
                theme,
                &s.i18n.t_args(
                    "nosql-export-hint",
                    &[("container", &self.container.display())],
                ),
            );
            ui.add_space(form::ROW_GAP);
            ui.radio_value(&mut self.filtered, false, s.t("nosql-export-all"));
            ui.add_space(form::ROW_GAP);
            let filter = self.query.as_ref().map(|q| q.filter.trim().to_string());
            ui.add_enabled_ui(filter.is_some(), |ui| {
                ui.radio_value(&mut self.filtered, true, s.t("nosql-export-filtered"));
            });
            ui.horizontal(|ui| {
                ui.add_space(form::SUB_INDENT);
                form::hint(
                    ui,
                    theme,
                    &filter.unwrap_or_else(|| s.t("nosql-export-no-filter")),
                );
            });
            ui.add_space(form::ROW_GAP);
            form::field_grid(ui, "nosql-export-format", |ui| {
                form::label(ui, &s.t("nosql-export-format"));
                self.formats(ui, s);
                ui.end_row();
                form::row_hint(ui, theme, &s.t(about(self.format)));
                if self.kind == StoreKind::Dynamo {
                    form::row_hint(ui, theme, &s.t("nosql-dynamo-export-hint"));
                }
            });
            ui.add_space(form::ROW_GAP);
            hs_ui::dialog::button_row(ui, |ui| {
                let label = format!("{} {}", ph::EXPORT, s.t("nosql-export-choose"));
                if form::primary_button(ui, theme, &label).clicked() {
                    answer = Answer::Create;
                }
                if form::button(ui, theme, ph::X, &s.t("cancel")).clicked() {
                    answer = Answer::Cancel;
                }
            });
        });
        answer
    }

    fn formats(&mut self, ui: &mut egui::Ui, s: &Services) {
        let combo = egui::ComboBox::from_id_salt("nosql-export-format").width(300.0);
        form::mark_combo(ui, combo, mark(self.format), s.t(name(self.format)), |ui| {
            for f in [
                Format::Json,
                Format::JsonLines,
                Format::Extended,
                Format::Csv,
            ] {
                // Only MongoDB has types that JSON lacks.
                if f == Format::Extended && self.kind != StoreKind::Mongo {
                    continue;
                }
                form::mark_selectable_value(ui, &mut self.format, f, mark(f), s.t(name(f)));
            }
        });
    }
}

fn mark(f: Format) -> form::Mark {
    let (glyph, place) = match f {
        Format::Json => (ph::BRACKETS_SQUARE, 0),
        Format::JsonLines => (ph::LIST_DASHES, 1),
        Format::Extended => (ph::BRACKETS_CURLY, 2),
        Format::Csv => (ph::TABLE, 3),
    };
    form::Mark::glyph(glyph, Some(hs_ui::palette8::by_index(place)))
}

fn name(f: Format) -> &'static str {
    match f {
        Format::Json => "nosql-format-json",
        Format::JsonLines => "nosql-format-lines",
        Format::Extended => "nosql-format-extended",
        Format::Csv => "nosql-format-csv",
    }
}

fn about(f: Format) -> &'static str {
    match f {
        Format::Json => "nosql-format-json-hint",
        Format::JsonLines => "nosql-format-lines-hint",
        Format::Extended => "nosql-format-extended-hint",
        Format::Csv => "nosql-format-csv-hint",
    }
}
