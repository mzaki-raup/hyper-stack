//! The item page (§3.3): what the column's pick shows beside it. A file
//! is its structured header, its canvas (`canvas`) and the list of its
//! transforms or actions, with the selected one's detail beside the list
//! (`detail`); a metadata kind (`metadata`) and the variables
//! (`variables`) are their tables.

use hs_core::Services;
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::table::{ColumnSpec, DataTable, TableState};
use hs_ui::theme::Theme;

use super::canvas::{Built, Canvas};
use super::detail::FieldsView;
use super::lineage::TablesPage;
use super::metadata::MetaPage;
use super::variables::VarsPage;
use super::{Project, Words};
use crate::hopfile::Kind;
use crate::search::{self, Indexed, Problem};
use crate::tree::Pick;

/// The list of a file's transforms or actions under its canvas: its
/// default height, and how far its edge can be dragged. The least holds
/// the rule, the heading, the table's header and the three rows a table
/// never goes under, so the list always fits its panel.
const NODES_DEFAULT: f32 = 196.0;
const NODES_RANGE: std::ops::RangeInclusive<f32> = 196.0..=480.0;
/// What the list always leaves the canvas above it, however far its edge
/// is dragged and however short the window.
const CANVAS_MIN: f32 = 220.0;
/// The selected node's detail beside the canvas and the list: its default
/// width, its least, and the least it leaves them.
const DETAIL_DEFAULT: f32 = 400.0;
const DETAIL_MIN: f32 = 300.0;
const LIST_MIN: f32 = 420.0;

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
    /// The selected node's detail (§4.4).
    node: FieldsView,
    pub meta: MetaPage,
    pub vars: VarsPage,
    pub tables: TablesPage,
}

/// What the user asked for on the page this frame.
pub(crate) enum Ask {
    /// A transform or an action selected on the canvas or in the list.
    Node(String),
    /// Open in Database, for the selected connection.
    OpenDatabase,
    /// A file of the project, with a transform or an action in it.
    File(String, Option<String>),
}

impl Page {
    /// The pick or the project changed: build again on the next frame.
    pub fn reset(&mut self) {
        self.built_for = None;
        self.meta.reset();
        self.vars.reset();
        self.tables.reset();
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

/// Draw the page of `pick`. The answer is what the user asked for on it
/// this frame.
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
) -> Option<Ask> {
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
                    &project.walk.config.variables,
                )
                .map(Ask::Node);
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
            if super::metadata::show(ui, s, theme, &mut page.meta, project, folder, material) {
                return Some(Ask::OpenDatabase);
            }
        }
        Pick::Variables => super::variables::show(ui, s, theme, &mut page.vars, project, material),
        Pick::Tables => {
            return super::lineage::show(ui, s, theme, &mut page.tables, project, material)
                .map(|(file, node)| Ask::File(file, node));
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
    variables: &[crate::project::Variable],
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
    // The item's facts, under a disclosure (§4.7).
    let full = crate::project::absolute(root, &file.path)
        .display()
        .to_string();
    egui::CollapsingHeader::new(s.t("etl-file-facts"))
        .id_salt("etl-file-facts-open")
        .show(ui, |ui| {
            let mut facts = vec![(s.t("etl-fact-path"), full)];
            if let Some(built) = canvas.built() {
                facts.push((s.t("etl-fact-size"), size_text(built.size)));
                if let Some(when) = built.modified {
                    facts.push((s.t("etl-fact-changed"), when_text(when)));
                }
            }
            facts.push((s.t(heading), counted(s, nodes, file.outline.nodes.len())));
            facts.push((
                s.t("etl-fact-hops"),
                counted(s, "etl-count-hops", file.outline.hops),
            ));
            // A hop the canvas could not draw is counted here (§8.3).
            let dropped = canvas.built().map_or(0, |b| b.graph.dropped_hops);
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
        });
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
    let kind_colour = super::file_art(file.kind, material, theme).colour;
    // The selected node's detail, in a column of its own beside the canvas
    // and the list (§4.4): the whole height, so its fields have room.
    let selected = picked_node.and_then(|name| {
        let built = canvas.built()?;
        let at = built.graph.nodes.iter().position(|n| n.name == name)?;
        Some((built, at))
    });
    if let Some((built, at)) = selected {
        let width = ui.available_width();
        let most = (width - LIST_MIN).max(DETAIL_MIN);
        egui::Panel::right(ui.id().with("etl-node-detail"))
            .resizable(true)
            .default_size(DETAIL_DEFAULT.clamp(DETAIL_MIN, most))
            .size_range(DETAIL_MIN..=most)
            .frame(egui::Frame::NONE.inner_margin(egui::Margin {
                left: form::PANE_MARGIN as i8,
                ..Default::default()
            }))
            .show(ui, |ui| {
                node_detail(
                    ui,
                    s,
                    theme,
                    &mut page.node,
                    file,
                    built,
                    at,
                    kind_colour,
                    variables,
                );
            });
    }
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
                    row_height: hs_ui::table::row_height(),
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
    let on_canvas = canvas.show(ui, words, theme, file.kind, kind_colour, picked_node);
    on_canvas.or(chosen)
}

/// The selected transform's or action's detail (§4.4): its heading, its
/// name led by its picture, then its facts and its type's own fields.
#[allow(clippy::too_many_arguments)] // one column's parts, all of them needed
fn node_detail(
    ui: &mut egui::Ui,
    s: &Services,
    theme: &Theme,
    view: &mut FieldsView,
    file: &Indexed,
    built: &Built,
    at: usize,
    kind_colour: egui::Color32,
    variables: &[crate::project::Variable],
) {
    let words: Words = &|key, args| s.i18n.t_args(key, args);
    let node = &built.graph.nodes[at];
    let picture = built.pictures[at];
    form::subsection(ui, theme, &s.t("etl-detail"));
    ui.add_space(form::PANE_GAP);
    ui.separator();
    ui.add_space(form::PANE_GAP);
    form::centred_row(ui, |ui| {
        ui.label(
            egui::RichText::new(picture.glyph)
                .color(picture.colour(kind_colour))
                .size(16.0),
        );
        ui.add(egui::Label::new(egui::RichText::new(&node.name).strong()).truncate());
    });
    ui.add_space(form::PANE_GAP);
    ui.separator();
    ui.add_space(form::PANE_GAP);
    egui::ScrollArea::both()
        .id_salt("etl-node-detail-scroll")
        .auto_shrink([false; 2])
        .show(ui, |ui| {
            let mut head = vec![
                (s.t("etl-col-name"), node.name.clone()),
                (s.t("etl-col-type"), node.kind.clone()),
            ];
            if !node.description.is_empty() {
                head.push((s.t("etl-col-description"), node.description.clone()));
            }
            let editor = (theme.dark, s.settings.read().editor.font_size);
            view.show(
                ui,
                words,
                theme,
                editor,
                // The content too: a Refresh that changes a field shows it.
                &format!("{}#{}#{:x}", file.path, node.name, built.print),
                &head,
                &node.fields,
                variables,
            );
            if node.fields.list.is_empty() {
                ui.add_space(form::ROW_GAP);
                form::hint(ui, theme, &s.t("etl-no-fields"));
            }
        });
}

/// A file's size in the unit that reads best.
fn size_text(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    let b = bytes as f64;
    if b < KB {
        format!("{bytes} B")
    } else if b < KB * KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{:.1} MB", b / KB / KB)
    }
}

/// When a file changed, in this machine's time.
fn when_text(when: std::time::SystemTime) -> String {
    chrono::DateTime::<chrono::Local>::from(when)
        .format("%Y-%m-%d %H:%M")
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_size_reads_in_its_best_unit() {
        assert_eq!(size_text(512), "512 B");
        assert_eq!(size_text(1536), "1.5 KB");
        assert_eq!(size_text(5 * 1024 * 1024), "5.0 MB");
    }
}
