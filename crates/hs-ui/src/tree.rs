//! A lazy tree for sidebars (project files, schema, hosts, buckets).

use std::collections::HashSet;

use egui::{Align2, CornerRadius, Sense, Vec2};

use crate::theme::Theme;
use crate::tip::TipExt;

/// A node icon: a font glyph (Phosphor, Nerd Font) or an embedded image such
/// as the Material file icons in [`crate::fileicons`].
#[derive(Debug, Clone)]
pub enum TreeIcon {
    Glyph(String),
    Image(egui::ImageSource<'static>),
}

impl PartialEq for TreeIcon {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (TreeIcon::Glyph(a), TreeIcon::Glyph(b)) => a == b,
            // Embedded images are identified by their URI (`bytes://…`).
            (TreeIcon::Image(a), TreeIcon::Image(b)) => a.uri() == b.uri(),
            _ => false,
        }
    }
}

impl From<&str> for TreeIcon {
    fn from(s: &str) -> Self {
        TreeIcon::Glyph(s.to_string())
    }
}
impl From<String> for TreeIcon {
    fn from(s: String) -> Self {
        TreeIcon::Glyph(s)
    }
}
impl From<egui::ImageSource<'static>> for TreeIcon {
    fn from(s: egui::ImageSource<'static>) -> Self {
        TreeIcon::Image(s)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct TreeNode {
    pub id: String,
    pub label: String,
    pub icon: TreeIcon,
    /// `None` = children not loaded yet (shows a caret; the shell loads on expand).
    pub children: Option<Vec<TreeNode>>,
    pub leaf: bool,
    pub badge: Option<String>,
    /// Colour for the label and badge instead of the default (Git status
    /// in the editor's project tree).
    pub tint: Option<egui::Color32>,
    /// Colour for a glyph icon instead of the default: its item's kind's.
    pub icon_tint: Option<egui::Color32>,
}

impl TreeNode {
    pub fn leaf(
        id: impl Into<String>,
        label: impl Into<String>,
        icon: impl Into<TreeIcon>,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            icon: icon.into(),
            children: None,
            leaf: true,
            badge: None,
            tint: None,
            icon_tint: None,
        }
    }
    pub fn branch(
        id: impl Into<String>,
        label: impl Into<String>,
        icon: impl Into<TreeIcon>,
        children: Vec<TreeNode>,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            icon: icon.into(),
            children: Some(children),
            leaf: false,
            badge: None,
            tint: None,
            icon_tint: None,
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct TreeState {
    pub expanded: HashSet<String>,
    pub selected: Option<String>,
    /// Rows can be dragged to another tool; set by the owner of the tree.
    pub draggable: bool,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct TreeResponse {
    /// The row a drag started on, when `TreeState::draggable`.
    pub dragged: Option<String>,
    pub clicked: Option<String>,
    pub double_clicked: Option<String>,
    pub secondary: Option<String>,
    /// Branches whose children must be loaded (`children == None` and now expanded).
    pub load: Vec<String>,
}

/// One row's height; shorter when the window's rows are Compact
/// (FEAT-0260).
pub fn row() -> f32 {
    crate::density::pick(22.0, 19.0)
}
pub const INDENT: f32 = 16.0;
/// Where a row's name starts, from the x [`paint_row_start`] returns.
pub const LABEL_X: f32 = 34.0;
/// The size a row's name is drawn at.
pub const LABEL_FONT: f32 = 13.0;

/// A row's fill and caret, as every tree draws them: the selection or
/// hover fill over `rect`, and for a row with children (`open` is `Some`)
/// the caret at the row's depth. Returns the x the caret sits at, which
/// the picture and the name are placed from. A tree that draws its own
/// rows - to draw only those on screen, or to answer the keyboard - starts
/// each row here, so its measures stay this file's.
pub fn paint_row_start(
    ui: &egui::Ui,
    theme: &Theme,
    rect: egui::Rect,
    depth: usize,
    open: Option<bool>,
    selected: bool,
    hovered: bool,
) -> f32 {
    if selected {
        ui.painter().rect_filled(
            rect,
            CornerRadius::same(3),
            theme.accent.linear_multiply(0.3),
        );
    } else if hovered {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(3), theme.surface_hover);
    }
    let x0 = rect.left() + 6.0 + depth as f32 * INDENT;
    if let Some(open) = open {
        let caret = if open {
            crate::icons::CARET_DOWN
        } else {
            crate::icons::CARET_RIGHT
        };
        ui.painter().text(
            egui::pos2(x0, rect.center().y),
            Align2::LEFT_CENTER,
            caret,
            egui::FontId::proportional(11.0),
            theme.text_muted,
        );
    }
    x0
}

/// A row's picture, after the caret [`paint_row_start`] drew at `x0`: an
/// image at 16 px, or a glyph in `glyph_colour`, on the middle line `mid`.
pub fn paint_row_icon(
    ui: &egui::Ui,
    x0: f32,
    mid: f32,
    icon: &TreeIcon,
    glyph_colour: egui::Color32,
) {
    match icon {
        TreeIcon::Glyph(g) => {
            ui.painter().text(
                egui::pos2(x0 + 14.0, mid),
                Align2::LEFT_CENTER,
                g,
                egui::FontId::proportional(LABEL_FONT),
                glyph_colour,
            );
        }
        TreeIcon::Image(src) => {
            let icon_rect =
                egui::Rect::from_center_size(egui::pos2(x0 + 14.0 + 8.0, mid), Vec2::splat(16.0));
            egui::Image::new(src.clone())
                .fit_to_exact_size(Vec2::splat(16.0))
                .paint_at(ui, icon_rect);
        }
    }
}

pub fn show(
    ui: &mut egui::Ui,
    theme: &Theme,
    state: &mut TreeState,
    nodes: &[TreeNode],
) -> TreeResponse {
    let mut resp = TreeResponse::default();
    for n in nodes {
        show_node(ui, theme, state, n, 0, &mut resp);
    }
    resp
}

fn show_node(
    ui: &mut egui::Ui,
    theme: &Theme,
    state: &mut TreeState,
    node: &TreeNode,
    depth: usize,
    resp: &mut TreeResponse,
) {
    let sense = if state.draggable {
        Sense::click_and_drag()
    } else {
        Sense::click()
    };
    let (rect, r) = ui.allocate_exact_size(Vec2::new(ui.available_width(), row()), sense);
    if r.drag_started() {
        resp.dragged = Some(node.id.clone());
    }
    let selected = state.selected.as_deref() == Some(node.id.as_str());
    let expanded = state.expanded.contains(&node.id);
    let mut r = r;
    // A row off screen keeps its room and nothing more (BUG-0219).
    if ui.is_rect_visible(rect) {
        let x0 = paint_row_start(
            ui,
            theme,
            rect,
            depth,
            (!node.leaf).then_some(expanded),
            selected,
            r.hovered(),
        );
        let glyph_colour = node.icon_tint.unwrap_or(theme.text_muted);
        paint_row_icon(ui, x0, rect.center().y, &node.icon, glyph_colour);
        let label_rect = ui.painter().text(
            egui::pos2(x0 + LABEL_X, rect.center().y),
            Align2::LEFT_CENTER,
            &node.label,
            egui::FontId::proportional(LABEL_FONT),
            node.tint.unwrap_or(theme.text),
        );
        if let Some(b) = node.badge.as_ref().filter(|b| !b.is_empty()) {
            // Drawn only where it fits beside the label; otherwise on hover.
            let galley = ui.painter().layout_no_wrap(
                b.clone(),
                egui::FontId::proportional(11.0),
                node.tint.unwrap_or(theme.text_muted),
            );
            let left = rect.right() - 6.0 - galley.size().x;
            if left > label_rect.right() + 8.0 {
                ui.painter().galley(
                    egui::pos2(left, rect.center().y - galley.size().y / 2.0),
                    galley,
                    node.tint.unwrap_or(theme.text_muted),
                );
            } else {
                r = r.tip(b);
            }
        }
    }
    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &node.label));
    if r.clicked() {
        state.selected = Some(node.id.clone());
        resp.clicked = Some(node.id.clone());
        if !node.leaf {
            if expanded {
                state.expanded.remove(&node.id);
            } else {
                state.expanded.insert(node.id.clone());
                if node.children.is_none() {
                    resp.load.push(node.id.clone());
                }
            }
        }
    }
    if r.double_clicked() {
        resp.double_clicked = Some(node.id.clone());
    }
    if r.secondary_clicked() {
        state.selected = Some(node.id.clone());
        resp.secondary = Some(node.id.clone());
    }
    if !node.leaf
        && state.expanded.contains(&node.id)
        && let Some(children) = &node.children
    {
        for c in children {
            show_node(ui, theme, state, c, depth + 1, resp);
        }
    }
}
