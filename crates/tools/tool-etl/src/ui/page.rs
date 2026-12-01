//! The item page (§3.3): what the column's pick shows beside it. A file
//! is its structured header and its transforms or actions; a metadata kind
//! and the variables are their facts. The canvas, the node detail and the
//! metadata tables arrive with their own items (FEAT-0140, FEAT-0141).

use hs_core::Services;
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::table::{ColumnSpec, DataTable, TableState};
use hs_ui::theme::Theme;

use super::Project;
use crate::hopfile::Kind;
use crate::search::{self, Indexed, Problem};
use crate::tree::Pick;

/// The file page's table, built when the pick changes and not per frame.
#[derive(Default)]
pub(crate) struct Page {
    /// The file `rows` were built from.
    built_for: Option<String>,
    rows: Vec<Vec<String>>,
    table: TableState,
}

impl Page {
    /// The pick or the project changed: build again on the next frame.
    pub fn reset(&mut self) {
        self.built_for = None;
    }
}

/// `7 transforms`, `1 hop`: a count with its noun from Fluent.
fn counted(s: &Services, key: &str, n: usize) -> String {
    s.i18n.t_args(key, &[("n", &n.to_string())])
}

#[allow(clippy::too_many_arguments)] // one page's parts, all of them needed
pub(crate) fn show(
    ui: &mut egui::Ui,
    s: &Services,
    theme: &Theme,
    page: &mut Page,
    project: &Project,
    root: &std::path::Path,
    pick: &Pick,
    picked_node: Option<&str>,
) {
    let material = s.settings.read().appearance.material_icons("etl");
    match pick {
        Pick::File(path) => match project.index.get(path) {
            Some(file) => file_page(ui, s, theme, page, root, file, picked_node, material),
            None => {
                // A recent file, or one restored with the tab, that the
                // folder no longer holds.
                let kind = Kind::of(path).unwrap_or(Kind::Pipeline);
                form::page_title_marked(
                    ui,
                    theme,
                    super::file_art(kind, material, theme).mark(),
                    search::file_name(path),
                    Some(path),
                );
                form::note(ui, theme, ph::WARNING, &s.t("etl-file-gone"));
            }
        },
        Pick::Metadata(folder) => {
            let entries = project
                .walk
                .metadata
                .iter()
                .find(|(kind, _)| kind == folder)
                .map_or(0, |(_, n)| *n);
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
                    counted(s, "etl-count-entries", entries),
                ),
            ];
            form::detail_table(
                ui,
                theme,
                "etl-kind-facts",
                facts.iter().map(|(k, v)| (k.as_str(), v.as_str())),
            );
        }
        Pick::Variables => {
            form::page_title_marked(
                ui,
                theme,
                super::variables_art(material, theme).mark(),
                &s.t("etl-section-variables"),
                Some(&s.t("etl-variables-sub")),
            );
            let facts = [
                (
                    s.t("etl-fact-config"),
                    s.t(if project.walk.config.found {
                        "etl-fact-config-found"
                    } else {
                        "etl-fact-config-assumed"
                    }),
                ),
                (
                    s.t("etl-section-variables"),
                    counted(
                        s,
                        "etl-count-variables",
                        project.walk.config.variables.len(),
                    ),
                ),
            ];
            form::detail_table(
                ui,
                theme,
                "etl-variables-facts",
                facts.iter().map(|(k, v)| (k.as_str(), v.as_str())),
            );
        }
    }
}

#[allow(clippy::too_many_arguments)] // one page's parts, all of them needed
fn file_page(
    ui: &mut egui::Ui,
    s: &Services,
    theme: &Theme,
    page: &mut Page,
    root: &std::path::Path,
    file: &Indexed,
    picked_node: Option<&str>,
    material: bool,
) {
    let (kind, nodes, heading, empty) = match file.kind {
        Kind::Pipeline => (
            "etl-kind-pipeline",
            "etl-count-transforms",
            "etl-transforms",
            "etl-no-transforms",
        ),
        Kind::Workflow => (
            "etl-kind-workflow",
            "etl-count-actions",
            "etl-actions",
            "etl-no-actions",
        ),
    };
    let sub = format!(
        "{} · {} · {}",
        s.t(kind),
        counted(s, nodes, file.outline.nodes.len()),
        counted(s, "etl-count-hops", file.outline.hops),
    );
    form::page_title_marked(
        ui,
        theme,
        super::file_art(file.kind, material, theme).mark(),
        search::file_name(&file.path),
        Some(&sub),
    );
    let full = crate::project::absolute(root, &file.path)
        .display()
        .to_string();
    form::detail_table(
        ui,
        theme,
        "etl-file-facts",
        [(s.t("etl-fact-path").as_str(), full.as_str())],
    );
    ui.add_space(form::PANE_GAP);
    ui.separator();
    ui.add_space(form::PANE_GAP);
    if let Some(problem) = &file.problem {
        let text = match problem {
            Problem::TooLarge(mb) => s
                .i18n
                .t_args("etl-problem-large", &[("mb", &mb.to_string())]),
            Problem::Unreadable(e) => s.i18n.t_args("etl-problem-unreadable", &[("error", e)]),
            Problem::Malformed(e) => s.i18n.t_args("etl-problem-malformed", &[("error", e)]),
        };
        form::note(ui, theme, ph::WARNING, &text);
        return;
    }
    if page.built_for.as_deref() != Some(file.path.as_str()) {
        page.rows = file
            .outline
            .nodes
            .iter()
            .map(|n| vec![n.name.clone(), n.kind.clone()])
            .collect();
        page.table = TableState {
            // The transform or action a search result pointed at.
            selected: picked_node
                .and_then(|name| file.outline.nodes.iter().position(|n| n.name == name)),
            ..Default::default()
        };
        page.built_for = Some(file.path.clone());
    }
    form::subsection(ui, theme, &s.t(heading));
    ui.add_space(form::PANE_GAP);
    let columns = [
        ColumnSpec::new(s.t("etl-col-name"), 320.0),
        ColumnSpec::new(s.t("etl-col-type"), 240.0),
    ];
    let table = DataTable {
        theme,
        columns: &columns,
        rows: &page.rows,
        row_height: hs_ui::table::ROW_HEIGHT,
        show_filter: false,
        copy_row_label: &s.t("table-copy-row"),
        built_in_menu: true,
        row_icons: None,
        empty_hint: Some(&s.t(empty)),
    };
    ui.push_id("etl-file-nodes", |ui| table.show(ui, &mut page.table));
}
