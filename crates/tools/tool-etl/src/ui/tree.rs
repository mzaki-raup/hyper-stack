//! The browse column (§3.3, §4.2): a filter field over the project tree,
//! or, with Search on, a field over the index and its results. Both lists
//! draw only the rows on screen and answer the keyboard.

use std::collections::HashSet;

use egui::{CornerRadius, Key, Sense, Vec2};
use hs_core::Services;
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::theme::Theme;
use hs_ui::tip::TipExt;
use hs_ui::tree::{LABEL_FONT, LABEL_X, TreeIcon};

use super::Project;
use crate::search::{self, Hit, Index};
use crate::tree::{Node, Pick, Row, Tree};

/// The most results one search lists; more than this says so.
const MAX_HITS: usize = 500;

/// A two-line result row's height, as `form::list_row_icon` and
/// `form::conn_list_row` draw it.
const HIT_ROW: f32 = 44.0;

/// What the user picked in the column: an item, and for a search result
/// that matched a transform or an action, its name.
pub(crate) struct Chosen {
    pub pick: Pick,
    pub node: Option<String>,
}

#[derive(Default)]
pub(crate) struct Browse {
    filter: String,
    /// The ids of the open rows. Kept across Refresh.
    open: HashSet<String>,
    /// The first walk has opened the sections; a later one leaves what
    /// the user closed closed.
    opened_once: bool,
    /// The rows on screen, worked out when `stale` and not per frame.
    rows: Vec<Row>,
    stale: bool,
    /// The row the keyboard is on, as its node.
    cursor: Option<usize>,
    scroll_to_cursor: bool,
    pub searching: bool,
    /// Ask the search field for the keyboard on the next frame.
    focus_search: bool,
    query: String,
    hits: Vec<Hit>,
    more: bool,
    /// The query `hits` answers; `None` after a new index.
    hits_for: Option<String>,
    hit_cursor: usize,
    scroll_to_hit: bool,
}

impl Browse {
    /// A new walk arrived: keep what was open, and work the rows and the
    /// results out again.
    pub fn reset(&mut self, tree: &Tree) {
        if !std::mem::replace(&mut self.opened_once, true) {
            self.open = tree.open_at_first();
        }
        self.stale = true;
        self.cursor = None;
        self.hits_for = None;
    }

    pub fn open_search(&mut self) {
        self.searching = true;
        self.focus_search = true;
    }

    /// Open the folders above a pick and put the keyboard's row on it, so
    /// what the page shows is also what the tree shows.
    pub fn reveal(&mut self, tree: &Tree, pick: &Pick) {
        if let Some(at) = tree.find(pick) {
            tree.reveal(at, &mut self.open);
            self.cursor = Some(at);
            self.scroll_to_cursor = true;
            self.stale = true;
        }
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        s: &Services,
        theme: &Theme,
        project: &Project,
        picked: Option<&Pick>,
        picked_node: Option<&str>,
    ) -> Option<Chosen> {
        let material = s.settings.read().appearance.material_icons("etl");
        if self.searching {
            self.show_search(ui, s, theme, &project.index, picked, picked_node, material)
        } else {
            self.show_tree(ui, s, theme, &project.tree, picked, material)
                .map(|pick| Chosen { pick, node: None })
        }
    }

    fn refresh(&mut self, tree: &Tree) {
        if std::mem::take(&mut self.stale) {
            self.rows = tree.rows(&self.open, &self.filter);
        }
    }

    fn filtering(&self) -> bool {
        !self.filter.trim().is_empty()
    }

    /// Open or close a row. A filter shows everything it kept open, so it
    /// leaves what is open alone.
    fn set_open(&mut self, node: &Node, open: bool) {
        if self.filtering() {
            return;
        }
        if open {
            self.open.insert(node.id.clone());
        } else {
            self.open.remove(&node.id);
        }
        self.stale = true;
    }

    fn show_tree(
        &mut self,
        ui: &mut egui::Ui,
        s: &Services,
        theme: &Theme,
        tree: &Tree,
        picked: Option<&Pick>,
        material: bool,
    ) -> Option<Pick> {
        if form::text_field(ui, &mut self.filter, &s.t("etl-filter")).changed() {
            self.stale = true;
            // The rows move under a new filter, and back when it is
            // cleared: keep what the page shows in view.
            if let Some(at) = picked.and_then(|p| tree.find(p)) {
                self.cursor = Some(at);
                self.scroll_to_cursor = true;
            }
        }
        ui.add_space(form::PANE_GAP);
        self.refresh(tree);
        if self.rows.is_empty() {
            form::note(ui, theme, ph::LIGHTBULB, &s.t("etl-filter-none"));
            return None;
        }
        // The list takes the keyboard as one stop: Tab reaches it, a click
        // on a row gives it, and the arrows then stay inside it.
        let keys_id = ui.make_persistent_id("etl-tree-keys");
        ui.interact(
            ui.available_rect_before_wrap(),
            keys_id,
            Sense::focusable_noninteractive(),
        );
        let focused = ui.memory(|m| m.has_focus(keys_id));
        let mut chosen = None;
        if focused {
            ui.memory_mut(|m| {
                m.set_focus_lock_filter(
                    keys_id,
                    egui::EventFilter {
                        tab: false,
                        horizontal_arrows: true,
                        vertical_arrows: true,
                        escape: false,
                    },
                )
            });
            if self.cursor.is_none() {
                self.cursor = picked
                    .and_then(|p| tree.find(p))
                    .filter(|at| self.rows.iter().any(|r| r.node == *at))
                    .or(Some(self.rows[0].node));
            }
            chosen = self.tree_keys(ui, tree);
            self.refresh(tree);
        }
        let cursor_row = self
            .cursor
            .and_then(|c| self.rows.iter().position(|r| r.node == c));
        let mut clicked: Option<usize> = None;
        let out = egui::ScrollArea::vertical()
            .id_salt("etl-tree")
            .auto_shrink([false, false])
            .show_rows(ui, hs_ui::tree::row(), self.rows.len(), |ui, range| {
                for at in range {
                    let row = self.rows[at];
                    let node = &tree.nodes[row.node];
                    let selected = node.pick.is_some() && node.pick.as_ref() == picked;
                    let under_keys = focused && cursor_row == Some(at);
                    if tree_row(ui, theme, node, row, selected, under_keys, material).clicked() {
                        clicked = Some(at);
                    }
                }
            });
        if std::mem::take(&mut self.scroll_to_cursor)
            && let Some(at) = cursor_row
        {
            scroll_to_row(ui, out, at, hs_ui::tree::row());
        }
        if let Some(at) = clicked {
            let row = self.rows[at];
            let node = &tree.nodes[row.node];
            self.cursor = Some(row.node);
            ui.memory_mut(|m| m.request_focus(keys_id));
            match (&node.pick, row.open) {
                (Some(pick), _) => chosen = Some(pick.clone()),
                (None, Some(open)) => self.set_open(node, !open),
                (None, None) => {}
            }
        }
        chosen
    }

    /// The arrows, Home and End move the keyboard's row; Right opens a
    /// folder and Left closes it or goes to its parent; Enter and Space
    /// open a folder or pick an item.
    fn tree_keys(&mut self, ui: &egui::Ui, tree: &Tree) -> Option<Pick> {
        let pressed = |k: Key| ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, k));
        let at = self
            .cursor
            .and_then(|c| self.rows.iter().position(|r| r.node == c));
        let last = self.rows.len() - 1;
        let mut go: Option<usize> = None;
        let mut chosen = None;
        if pressed(Key::ArrowDown) {
            go = Some(at.map_or(0, |a| (a + 1).min(last)));
        }
        if pressed(Key::ArrowUp) {
            go = Some(at.map_or(0, |a| a.saturating_sub(1)));
        }
        if pressed(Key::Home) {
            go = Some(0);
        }
        if pressed(Key::End) {
            go = Some(last);
        }
        if let Some(a) = at {
            let row = self.rows[a];
            let node = &tree.nodes[row.node];
            if pressed(Key::ArrowRight) {
                match row.open {
                    Some(false) => self.set_open(node, true),
                    Some(true) => go = Some((a + 1).min(last)),
                    None => {}
                }
            }
            if pressed(Key::ArrowLeft) {
                if row.open == Some(true) && !self.filtering() {
                    self.set_open(node, false);
                } else if let Some(parent) = node.parent {
                    go = self.rows.iter().position(|r| r.node == parent);
                }
            }
            if pressed(Key::Enter) || pressed(Key::Space) {
                match (&node.pick, row.open) {
                    (Some(pick), _) => chosen = Some(pick.clone()),
                    (None, Some(open)) => self.set_open(node, !open),
                    (None, None) => {}
                }
            }
        }
        if let Some(to) = go {
            self.cursor = Some(self.rows[to].node);
            self.scroll_to_cursor = true;
        }
        chosen
    }

    #[allow(clippy::too_many_arguments)] // one column's parts, all of them needed
    fn show_search(
        &mut self,
        ui: &mut egui::Ui,
        s: &Services,
        theme: &Theme,
        index: &Index,
        picked: Option<&Pick>,
        picked_node: Option<&str>,
        material: bool,
    ) -> Option<Chosen> {
        let field = form::text_field(ui, &mut self.query, &s.t("etl-search-hint"));
        if std::mem::take(&mut self.focus_search) {
            field.request_focus();
        }
        // Once per change of the query, never per frame: the index is
        // already read (§7).
        if self.hits_for.as_deref() != Some(self.query.as_str()) {
            (self.hits, self.more) = index.search(&self.query, MAX_HITS);
            self.hits_for = Some(self.query.clone());
            self.hit_cursor = 0;
        }
        ui.add_space(form::ROW_GAP);
        if self.query.trim().is_empty() {
            form::hint(ui, theme, &s.t("etl-search-idle"));
            return None;
        }
        if self.hits.is_empty() {
            form::note(ui, theme, ph::LIGHTBULB, &s.t("etl-search-none"));
            return None;
        }
        let n = self.hits.len().to_string();
        ui.label(s.i18n.t_args(
            if self.more {
                "etl-search-first"
            } else {
                "etl-search-count"
            },
            &[("n", &n)],
        ));
        ui.add_space(form::PANE_GAP);
        // With the keyboard in the field, the arrows walk the results and
        // Enter opens the one they are on.
        let mut chosen: Option<usize> = None;
        if field.has_focus() || field.lost_focus() {
            let last = self.hits.len() - 1;
            let pressed = |k: Key| ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, k));
            if pressed(Key::ArrowDown) {
                self.hit_cursor = (self.hit_cursor + 1).min(last);
                self.scroll_to_hit = true;
            }
            if pressed(Key::ArrowUp) {
                self.hit_cursor = self.hit_cursor.saturating_sub(1);
                self.scroll_to_hit = true;
            }
            if field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                chosen = Some(self.hit_cursor);
                // Enter takes the keyboard from a one-line field; give it
                // back, so the arrows go on walking the results.
                field.request_focus();
            }
        }
        let under_keys = field.has_focus().then_some(self.hit_cursor);
        let out = egui::ScrollArea::vertical()
            .id_salt("etl-results")
            .auto_shrink([false, false])
            .show_rows(ui, HIT_ROW, self.hits.len(), |ui, range| {
                for at in range {
                    let hit = self.hits[at];
                    let file = &index.files()[hit.file];
                    let node = hit.node.map(|n| &file.outline.nodes[n]);
                    let selected = matches!(picked, Some(Pick::File(p)) if *p == file.path)
                        && picked_node == node.map(|n| n.name.as_str());
                    let art = super::file_art(file.kind, material, theme);
                    let (title, detail) = match node {
                        Some(n) if n.kind.is_empty() => (n.name.as_str(), file.path.clone()),
                        Some(n) => (n.name.as_str(), format!("{} · {}", n.kind, file.path)),
                        None => (search::file_name(&file.path), file.path.clone()),
                    };
                    // The picture, or with Material icons off the glyph in
                    // the picture's colour, as the tree draws the file.
                    let row = match &art.icon {
                        TreeIcon::Image(_) => form::list_row_icon(
                            ui,
                            theme,
                            selected,
                            &art.icon,
                            title,
                            Some(&detail),
                        ),
                        TreeIcon::Glyph(_) => form::conn_list_row(
                            ui,
                            theme,
                            selected,
                            art.tinted(),
                            title,
                            Some(&detail),
                        ),
                    };
                    if under_keys == Some(at) {
                        ui.painter().rect_stroke(
                            row.rect,
                            CornerRadius::same(6),
                            egui::Stroke::new(1.0, theme.accent),
                            egui::StrokeKind::Inside,
                        );
                    }
                    if row.tip(&detail).clicked() {
                        chosen = Some(at);
                    }
                }
            });
        if std::mem::take(&mut self.scroll_to_hit) {
            scroll_to_row(ui, out, self.hit_cursor, HIT_ROW);
        }
        chosen.map(|at| {
            self.hit_cursor = at;
            let hit = self.hits[at];
            let file = &index.files()[hit.file];
            Chosen {
                pick: Pick::File(file.path.clone()),
                node: hit.node.map(|n| file.outline.nodes[n].name.clone()),
            }
        })
    }
}

/// Bring row `at` of a `show_rows` list into view, moving no further than
/// it must. Rows off screen are not laid out, so the offset is worked out
/// from the row's height rather than asked of a widget.
fn scroll_to_row(ui: &egui::Ui, out: egui::scroll_area::ScrollAreaOutput<()>, at: usize, row: f32) {
    let top = at as f32 * (row + ui.spacing().item_spacing.y);
    let bottom = top + row;
    let view = out.inner_rect.height();
    let mut state = out.state;
    if top < state.offset.y {
        state.offset.y = top;
    } else if bottom > state.offset.y + view {
        state.offset.y = bottom - view;
    } else {
        return;
    }
    state.store(ui.ctx(), out.id);
    ui.ctx().request_repaint();
}

/// One row of the tree: caret, picture, name and count on one middle line
/// (`hs_ui::tree`'s measures). Hover and selection change the fill; the
/// keyboard's row is outlined. Nothing grows.
fn tree_row(
    ui: &mut egui::Ui,
    theme: &Theme,
    node: &Node,
    row: Row,
    selected: bool,
    under_keys: bool,
    material: bool,
) -> egui::Response {
    let (rect, r) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), hs_ui::tree::row()),
        Sense::click(),
    );
    let x0 =
        hs_ui::tree::paint_row_start(ui, theme, rect, row.depth, row.open, selected, r.hovered());
    if under_keys {
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(3),
            egui::Stroke::new(1.0, theme.accent),
            egui::StrokeKind::Inside,
        );
    }
    let mid = rect.center().y;
    let font = egui::FontId::proportional(LABEL_FONT);
    let art = super::row_art(node, material, theme);
    hs_ui::tree::paint_row_icon(ui, x0, mid, &art.icon, art.colour);
    // The count keeps its place; the name takes what is left and ends in
    // an ellipsis when that is not enough, its whole text then on hover.
    let count = node.count.map(|n| {
        ui.painter().layout_no_wrap(
            format!("({n})"),
            egui::FontId::proportional(12.0),
            theme.text_muted,
        )
    });
    let count_width = count.as_ref().map_or(0.0, |g| g.size().x + 6.0);
    let left = x0 + LABEL_X;
    let room = (rect.right() - 6.0 - count_width - left).max(0.0);
    let mut job = egui::text::LayoutJob::simple_singleline(node.label.clone(), font, theme.text);
    job.wrap = egui::text::TextWrapping::truncate_at_width(room);
    let name = ui.painter().layout_job(job);
    let elided = name.elided;
    let name_right = left + name.size().x;
    ui.painter().galley(
        egui::pos2(left, mid - name.size().y / 2.0),
        name,
        theme.text,
    );
    if let Some(count) = count {
        ui.painter().galley(
            egui::pos2(name_right + 6.0, mid - count.size().y / 2.0),
            count,
            theme.text_muted,
        );
    }
    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &node.label));
    match &node.pick {
        Some(Pick::File(path)) => r.tip(path),
        _ if elided => r.tip(&node.label),
        _ => r,
    }
}
