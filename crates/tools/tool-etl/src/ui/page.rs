//! The item page (§3.3): what the column's pick shows beside it. A file
//! is its structured header, its canvas (`canvas`) and the list of its
//! transforms or actions; a metadata kind and the variables are their
//! facts. The node detail and the metadata tables arrive with their own
//! item (FEAT-0141).

use hs_core::Services;
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::table::{ColumnSpec, DataTable, TableState};
use hs_ui::theme::Theme;

use super::canvas::Canvas;
use super::{Project, Words};
use crate::hopfile::Kind;
use crate::search::{self, Indexed, Problem};
use crate::tree::Pick;

/// The list of a file's transforms or actions under its canvas: its
/// default height, and how far its edge can be dragged. The least holds
/// the rule, the heading, the table's header and the three rows a table
/// never goes under, so the list always fits its panel.
const NODES_DEFAULT: f32 = 180.0;
const NODES_RANGE: std::ops::RangeInclusive<f32> = 180.0..=480.0;
/// What the list always leaves the canvas above it, however far its edge
/// is dragged and however short the window.
const CANVAS_MIN: f32 = 220.0;

/// The file page's table, built when the pick changes and not per frame.
#[derive(Default)]
pub(crate) struct Page {
    /// The file `rows` were built from.
    built_for: Option<String>,
    rows: Vec<Vec<String>>,
    table: TableState,
    /// The selected node the table's row was last set from, so the row
    /// follows a selection made on the canvas.
    seen_node: Option<String>,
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

/// Why a file could not be read, in the user's language.
pub(crate) fn problem_text(words: Words, problem: &Problem) -> String {
    match problem {
        Problem::TooLarge(mb) => words("etl-problem-large", &[("mb", &mb.to_string())]),
        Problem::Unreadable(e) => words("etl-problem-unreadable", &[("error", e)]),
        Problem::Malformed(e) => words("etl-problem-malformed", &[("error", e)]),
    }
}

/// Draw the page of `pick`. The answer is the transform or action the
/// user selected on it this frame, on the canvas or in the list.
#[allow(clippy::too_many_arguments)] // one page's parts, all of them needed
pub(crate) fn show(
    ui: &mut egui::Ui,
    s: &Services,
    theme: &Theme,
    page: &mut Page,
    canvas: &mut Canvas,
    project: &Project,
    root: &std::path::Path,
    pick: &Pick,
    picked_node: Option<&str>,
) -> Option<String> {
    let material = s.settings.read().appearance.material_icons("etl");
    match pick {
        Pick::File(path) => match project.index.get(path) {
            Some(file) => {
                return file_page(
                    ui,
                    s,
                    theme,
                    page,
                    canvas,
                    root,
                    file,
                    picked_node,
                    material,
                );
            }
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
    None
}

#[allow(clippy::too_many_arguments)] // one page's parts, all of them needed
fn file_page(
    ui: &mut egui::Ui,
    s: &Services,
    theme: &Theme,
    page: &mut Page,
    canvas: &mut Canvas,
    root: &std::path::Path,
    file: &Indexed,
    picked_node: Option<&str>,
    material: bool,
) -> Option<String> {
    let words: Words = &|key, args| s.i18n.t_args(key, args);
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
    // A hop the canvas could not draw is counted in the file's facts (§8.3).
    let dropped = canvas.built().map_or(0, |b| b.graph.dropped_hops);
    let mut facts = vec![(s.t("etl-fact-path"), full)];
    if dropped > 0 {
        facts.push((
            s.t("etl-fact-dropped"),
            counted(s, "etl-count-hops", dropped),
        ));
    }
    form::detail_table(
        ui,
        theme,
        "etl-file-facts",
        facts.iter().map(|(k, v)| (k.as_str(), v.as_str())),
    );
    ui.add_space(form::PANE_GAP);
    ui.separator();
    ui.add_space(form::PANE_GAP);
    if let Some(problem) = &file.problem {
        form::note(ui, theme, ph::WARNING, &problem_text(words, problem));
        return None;
    }
    if page.built_for.as_deref() != Some(file.path.as_str()) {
        page.rows = file
            .outline
            .nodes
            .iter()
            .map(|n| vec![n.name.clone(), n.kind.clone()])
            .collect();
        page.table = TableState::default();
        page.seen_node = None;
        page.built_for = Some(file.path.clone());
    }
    // The row follows the selection, wherever it was made: a search
    // result, the canvas, the list itself.
    if page.seen_node.as_deref() != picked_node {
        page.seen_node = picked_node.map(str::to_string);
        page.table.selected =
            picked_node.and_then(|name| file.outline.nodes.iter().position(|n| n.name == name));
    }
    let mut chosen = None;
    // The list under the canvas, its edge dragged to give either more
    // room; it never takes the canvas's least height. A file with nothing
    // in it has no list: the canvas says so once.
    let most = (ui.available_height() - CANVAS_MIN).clamp(*NODES_RANGE.start(), *NODES_RANGE.end());
    if !file.outline.nodes.is_empty() {
        egui::Panel::bottom(ui.id().with("etl-file-nodes"))
            .resizable(true)
            .default_size(NODES_DEFAULT.min(most))
            .size_range(*NODES_RANGE.start()..=most)
            .frame(egui::Frame::NONE)
            .show_separator_line(false)
            .show(ui, |ui| {
                // The canvas's section ends here, ruled off.
                ui.add_space(form::PANE_GAP);
                ui.separator();
                ui.add_space(form::PANE_GAP);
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
                if let Some(row) = table.show(ui, &mut page.table).clicked
                    && let Some(node) = file.outline.nodes.get(row)
                {
                    chosen = Some(node.name.clone());
                }
            });
    }
    let kind_colour = super::file_art(file.kind, material, theme).colour;
    let on_canvas = canvas.show(ui, words, theme, file.kind, kind_colour, picked_node);
    on_canvas.or(chosen)
}
