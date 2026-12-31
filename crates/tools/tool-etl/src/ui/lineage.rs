//! The Tables page (docs/tools/etl.md §4.6a, FEAT-0247): every table the
//! project's transforms and actions name, and below it the ones that use
//! the clicked table, or those whose tables could not be read.

use hs_core::Services;
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::table::{ColumnSpec, DataTable, TableState};
use hs_ui::theme::Theme;

use super::Project;
use crate::lineage::{How, Lineage, Why};

const DETAIL_DEFAULT: f32 = 260.0;
const DETAIL_MIN: f32 = 180.0;
const TABLE_MIN: f32 = 180.0;

#[derive(Default)]
pub(crate) struct TablesPage {
    built: bool,
    rows: Vec<Vec<String>>,
    table: TableState,
    /// Show what could not be read, in place of the clicked table's uses.
    unread: bool,
    /// The rows below, and what they were built for: a table's row, or
    /// `None` for what could not be read.
    below: Option<(Option<usize>, Vec<Vec<String>>)>,
    below_table: TableState,
}

impl TablesPage {
    pub fn reset(&mut self) {
        self.built = false;
    }
}

fn how_text(s: &Services, how: How) -> String {
    s.t(match (how.reads, how.writes) {
        (true, true) => "etl-tables-both",
        (_, true) => "etl-tables-writes",
        _ => "etl-tables-reads",
    })
}

fn why_text(s: &Services, why: Why) -> String {
    s.t(match why {
        Why::FromField => "etl-tables-why-field",
        Why::FromFile => "etl-tables-why-file",
        Why::FromResult => "etl-tables-why-result",
        Why::Empty => "etl-tables-why-empty",
        Why::NoTable => "etl-tables-why-none",
        Why::Type => "etl-tables-why-type",
        Why::File => "etl-tables-why-unread",
    })
}

/// The rows below for `at`: node, file, and how or why.
fn below(s: &Services, l: &Lineage, at: Option<usize>) -> Vec<Vec<String>> {
    match at.and_then(|i| l.tables.get(i)) {
        Some(t) => t
            .places
            .iter()
            .map(|p| vec![p.node.clone(), p.file.clone(), how_text(s, p.how)])
            .collect(),
        None => l
            .unread
            .iter()
            .map(|(file, node, why)| vec![node.clone(), file.clone(), why_text(s, *why)])
            .collect(),
    }
}

/// Draw the page. The answer is the file to open, with its transform or
/// action.
pub(crate) fn show(
    ui: &mut egui::Ui,
    s: &Services,
    theme: &Theme,
    page: &mut TablesPage,
    project: &Project,
    material: bool,
) -> Option<(String, Option<String>)> {
    let l = project.index.lineage();
    let art = super::tables_art(material, theme);
    form::page_title_marked(
        ui,
        theme,
        art.mark(),
        &s.t("etl-section-tables"),
        Some(&s.t("etl-tables-sub")),
    );
    if !page.built {
        page.rows = l
            .tables
            .iter()
            .map(|t| {
                let count = |f: fn(&How) -> bool| t.places.iter().filter(|p| f(&p.how)).count();
                vec![
                    t.name.clone(),
                    t.connection.clone(),
                    count(|h| h.reads).to_string(),
                    count(|h| h.writes).to_string(),
                ]
            })
            .collect();
        page.table = TableState::default();
        page.below = None;
        page.unread = false;
        page.built = true;
    }
    if !l.unread.is_empty() {
        form::centred_row_wrapped(ui, |ui| {
            let text = s
                .i18n
                .t_args("etl-tables-unread", &[("n", &l.unread.len().to_string())]);
            form::toggle_button(ui, &mut page.unread, &format!("{} {text}", ph::WARNING))
                .on_hover_text(s.t("etl-tables-unread-tip"));
        });
        ui.add_space(form::PANE_GAP);
    }
    let mut open = None;
    let at = match page.unread {
        true => Some(None),
        false => page.table.selected.map(Some),
    };
    if let Some(at) = at {
        if page.below.as_ref().is_none_or(|(was, _)| *was != at) {
            page.below = Some((at, below(s, l, at)));
            page.below_table = TableState::default();
        }
        let most = (ui.available_height() - TABLE_MIN).max(DETAIL_MIN);
        egui::Panel::bottom(ui.id().with("etl-tables-uses"))
            .resizable(true)
            .default_size(DETAIL_DEFAULT.min(most))
            .size_range(DETAIL_MIN..=most)
            .frame(egui::Frame::NONE)
            .show_separator_line(false)
            .show(ui, |ui| {
                ui.add_space(form::PANE_GAP);
                ui.separator();
                ui.add_space(form::PANE_GAP);
                let title = match at.and_then(|i| l.tables.get(i)) {
                    Some(t) => s.i18n.t_args("etl-tables-uses", &[("table", &t.name)]),
                    None => s.t("etl-tables-unread-title"),
                };
                form::subsection(ui, theme, &title);
                form::hint(ui, theme, &s.t("etl-tables-open-hint"));
                ui.add_space(form::ROW_GAP);
                let last = match at {
                    Some(_) => ColumnSpec::new(s.t("etl-col-use"), 160.0),
                    None => ColumnSpec::new(s.t("etl-col-why"), 420.0),
                };
                let columns = [
                    ColumnSpec::new(s.t("etl-col-node"), 220.0),
                    ColumnSpec::new(s.t("etl-col-file"), 320.0),
                    last,
                ];
                let rows = page.below.as_ref().map_or(&[][..], |(_, rows)| rows);
                let table = DataTable {
                    theme,
                    columns: &columns,
                    rows,
                    row_height: hs_ui::table::row_height(),
                    show_filter: false,
                    copy_row_label: &s.t("table-copy-row"),
                    built_in_menu: true,
                    row_icons: None,
                    empty_hint: None,
                };
                let r = ui
                    .push_id(("etl-tables-below", at.is_some()), |ui| {
                        table.show(ui, &mut page.below_table)
                    })
                    .inner;
                if let Some(row) = r.double_clicked.and_then(|i| rows.get(i)) {
                    let node = (!row[0].is_empty()).then(|| row[0].clone());
                    open = Some((row[1].clone(), node));
                }
            });
    }
    let columns = [
        ColumnSpec::new(s.t("etl-col-table"), 300.0),
        ColumnSpec::new(s.t("etl-col-connection"), 200.0),
        ColumnSpec::new(s.t("etl-col-read-by"), 110.0).numeric(),
        ColumnSpec::new(s.t("etl-col-written-by"), 110.0).numeric(),
    ];
    let table = DataTable {
        theme,
        columns: &columns,
        rows: &page.rows,
        row_height: hs_ui::table::row_height(),
        show_filter: true,
        copy_row_label: &s.t("table-copy-row"),
        built_in_menu: true,
        row_icons: None,
        empty_hint: Some(&s.t("etl-tables-empty")),
    };
    if table.show(ui, &mut page.table).clicked.is_some() {
        page.unread = false;
    }
    open
}
