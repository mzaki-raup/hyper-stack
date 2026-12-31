//! A metadata kind's page (docs/tools/etl.md §4.5): its entries as a table,
//! and the clicked entry's detail below it. A connection's detail offers
//! Open in Database; its password was never read (§6).

use hs_core::Services;
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::table::{ColumnSpec, DataTable, TableState};
use hs_ui::theme::Theme;

use super::detail::FieldsView;
use super::{Project, Words};
use crate::metadata::{self, Entry};

/// The detail under the table: its default height, and its least.
const DETAIL_DEFAULT: f32 = 330.0;
const DETAIL_MIN: f32 = 200.0;
/// What the detail always leaves the table above it.
const TABLE_MIN: f32 = 150.0;

/// The page's table, built when the kind changes and not per frame.
#[derive(Default)]
pub(crate) struct MetaPage {
    built_for: Option<String>,
    rows: Vec<Vec<String>>,
    table: TableState,
    view: FieldsView,
}

impl MetaPage {
    /// The pick or the project changed: build again on the next frame.
    pub fn reset(&mut self) {
        self.built_for = None;
    }

    /// The entry whose row is selected.
    pub fn selected<'a>(&self, entries: &'a [Entry]) -> Option<&'a Entry> {
        self.table.selected.and_then(|row| entries.get(row))
    }
}

/// The hint of a kind with no entries: its own for Hop's five, a general
/// one for any other.
fn empty_hint(folder: &str) -> String {
    match folder {
        metadata::CONNECTIONS
        | metadata::PIPELINE_RUN
        | metadata::WORKFLOW_RUN
        | metadata::DATASETS
        | metadata::UNIT_TESTS => format!("etl-empty-{folder}"),
        _ => "etl-empty-kind".to_string(),
    }
}

/// Draw the page of the kind `folder`. True when Open in Database was
/// asked for the selected connection.
pub(crate) fn show(
    ui: &mut egui::Ui,
    s: &Services,
    theme: &Theme,
    page: &mut MetaPage,
    project: &Project,
    folder: &str,
    material: bool,
) -> bool {
    let words: Words = &|key, args| s.i18n.t_args(key, args);
    let entries = project.metadata.entries(folder);
    form::page_title_marked(
        ui,
        theme,
        super::metadata_art(folder, material, theme).mark(),
        &super::kind_label(s, folder),
        Some(&s.t("etl-kind-sub")),
    );
    let facts = [
        (
            s.t("etl-fact-folder"),
            project
                .walk
                .config
                .metadata_folder
                .join(folder)
                .display()
                .to_string(),
        ),
        (
            s.t("etl-fact-entries"),
            s.i18n
                .t_args("etl-count-entries", &[("n", &entries.len().to_string())]),
        ),
    ];
    form::detail_table(
        ui,
        theme,
        "etl-kind-facts",
        facts.iter().map(|(k, v)| (k.as_str(), v.as_str())),
    );
    ui.add_space(form::PANE_GAP);
    ui.separator();
    ui.add_space(form::PANE_GAP);
    if page.built_for.as_deref() != Some(folder) {
        page.rows = entries
            .iter()
            .map(|e| {
                let mut row = Vec::with_capacity(e.cells.len() + 1);
                row.push(e.name.clone());
                row.extend(e.cells.iter().cloned());
                row
            })
            .collect();
        page.table = TableState::default();
        page.built_for = Some(folder.to_string());
    }
    let mut open_db = false;
    if let Some(entry) = page.selected(entries) {
        let most = (ui.available_height() - TABLE_MIN).max(DETAIL_MIN);
        egui::Panel::bottom(ui.id().with("etl-meta-detail"))
            .resizable(true)
            .default_size(DETAIL_DEFAULT.min(most))
            .size_range(DETAIL_MIN..=most)
            .frame(egui::Frame::NONE)
            .show_separator_line(false)
            .show(ui, |ui| {
                ui.add_space(form::PANE_GAP);
                ui.separator();
                ui.add_space(form::PANE_GAP);
                form::subsection(ui, theme, &s.t("etl-detail"));
                ui.add_space(form::PANE_GAP);
                ui.separator();
                ui.add_space(form::PANE_GAP);
                let art = super::metadata_art(folder, material, theme);
                form::centred_row_wrapped(ui, |ui| {
                    ui.label(egui::RichText::new(art.glyph).color(art.colour).size(16.0));
                    ui.label(egui::RichText::new(&entry.name).strong());
                    if entry.connection.is_some() {
                        ui.add_space(form::BUTTON_GAP);
                        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                        if form::button(ui, theme, ph::DATABASE, &s.t("etl-open-database"))
                            .on_hover_text(s.t("etl-open-database-tip"))
                            .clicked()
                        {
                            open_db = true;
                        }
                    }
                });
                ui.add_space(form::PANE_GAP);
                ui.separator();
                ui.add_space(form::PANE_GAP);
                egui::ScrollArea::both()
                    .id_salt("etl-meta-detail-scroll")
                    .auto_shrink([false; 2])
                    .show(ui, |ui| {
                        if let Some(problem) = &entry.problem {
                            form::note(ui, theme, ph::WARNING, &hs_core::fmt::sentence(problem));
                            ui.add_space(form::ROW_GAP);
                        }
                        let head = [
                            (s.t("etl-col-name"), entry.name.clone()),
                            (s.t("etl-col-file"), entry.file.clone()),
                        ];
                        let editor = (theme.dark, s.settings.read().editor.font_size);
                        page.view.show(
                            ui,
                            words,
                            theme,
                            editor,
                            &format!("{folder}/{}", entry.file),
                            &head,
                            &entry.fields,
                            &project.walk.config.variables,
                        );
                    });
            });
    }
    let mut columns = Vec::with_capacity(metadata::columns(folder).len() + 1);
    columns.push(ColumnSpec::new(s.t("etl-col-name"), 220.0));
    columns.extend(
        metadata::columns(folder)
            .iter()
            .map(|key| ColumnSpec::new(s.t(key), 160.0)),
    );
    let table = DataTable {
        theme,
        columns: &columns,
        rows: &page.rows,
        row_height: hs_ui::table::row_height(),
        show_filter: false,
        copy_row_label: &s.t("table-copy-row"),
        built_in_menu: true,
        row_icons: None,
        empty_hint: Some(&s.t(&empty_hint(folder))),
    };
    table.show(ui, &mut page.table);
    open_db
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_known_kind_has_its_own_empty_hint() {
        assert_eq!(empty_hint("dataset"), "etl-empty-dataset");
        assert_eq!(empty_hint("rdbms"), "etl-empty-rdbms");
        assert_eq!(empty_hint("neo4j-connection"), "etl-empty-kind");
    }
}
