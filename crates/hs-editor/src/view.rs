//! The egui editor widget: virtualised rendering with a gutter, highlighted
//! runs, selections and cursors; keyboard editing with multi-cursor support;
//! find/replace and go-to-line bars.

use std::ops::Range;
use std::sync::Arc;

use egui::{Color32, CornerRadius, Pos2, Rect, Sense, Vec2};
use hs_ui::icons::ph;
use hs_ui::tip::TipExt;

use crate::buffer::{Buffer, Edit, EditKind};
use crate::cursor::{Cursor, Cursors, Move, char_to_byte};
use crate::fold;
use crate::highlight::{self, Colours};
use crate::languages::Language;
use crate::minimap::{self, Minimap, Sight};
use crate::snippet::Snippet;

#[derive(Debug, Clone, PartialEq)]
pub struct EditorTheme {
    pub background: Color32,
    pub gutter_bg: Color32,
    pub gutter_fg: Color32,
    pub text: Color32,
    pub current_line: Color32,
    pub selection: Color32,
    pub cursor: Color32,
    pub bracket: Color32,
    pub find_match: Color32,
    pub find_current: Color32,
    pub error: Color32,
    pub warning: Color32,
    pub info: Color32,
    pub success: Color32,
    pub dark: bool,
}

impl EditorTheme {
    /// Follow the app colour scheme (syntax colours stay per light/dark).
    pub fn for_theme(theme: &hs_ui::theme::Theme) -> Self {
        let mut t = if theme.dark {
            Self::dark()
        } else {
            Self::light()
        };
        t.background = theme.window_bg;
        t.gutter_bg = theme.panel_bg;
        t.gutter_fg = theme.text_muted;
        t.text = theme.text;
        t.cursor = theme.text;
        // Full-strength accent at a set alpha; `linear_multiply` would
        // dim the colour as well and leave the selection barely visible
        // (the same defect the terminal had).
        t.selection = Color32::from_rgba_unmultiplied(
            theme.accent.r(),
            theme.accent.g(),
            theme.accent.b(),
            if theme.dark { 120 } else { 90 },
        );
        t.bracket = theme.secondary.linear_multiply(0.45);
        t.find_match = theme.warning.linear_multiply(0.35);
        t.find_current = theme.warning.linear_multiply(0.65);
        t.error = theme.error;
        t.warning = theme.warning;
        t.info = theme.secondary;
        t.success = theme.success;
        t
    }

    pub fn dark() -> Self {
        Self {
            background: Color32::from_rgb(0x15, 0x15, 0x1A),
            gutter_bg: Color32::from_rgb(0x1C, 0x1C, 0x23),
            gutter_fg: Color32::from_rgb(0x6A, 0x6A, 0x76),
            text: Color32::from_rgb(0xE6, 0xE6, 0xEA),
            current_line: Color32::from_rgba_unmultiplied(0xFF, 0xFF, 0xFF, 10),
            selection: Color32::from_rgba_unmultiplied(0x9A, 0x4D, 0xF0, 80),
            cursor: Color32::from_rgb(0xE6, 0xE6, 0xEA),
            bracket: Color32::from_rgba_unmultiplied(0x3F, 0x9C, 0xEE, 110),
            find_match: Color32::from_rgba_unmultiplied(0xD9, 0xB0, 0x2A, 90),
            find_current: Color32::from_rgba_unmultiplied(0xD9, 0xB0, 0x2A, 170),
            error: Color32::from_rgb(0xF0, 0x5A, 0x5A),
            warning: Color32::from_rgb(0xD9, 0xB0, 0x2A),
            info: Color32::from_rgb(0x3F, 0x9C, 0xEE),
            success: Color32::from_rgb(0x3C, 0xB3, 0x71),
            dark: true,
        }
    }
    pub fn light() -> Self {
        Self {
            background: Color32::from_rgb(0xFF, 0xFF, 0xFF),
            gutter_bg: Color32::from_rgb(0xF4, 0xF4, 0xF7),
            gutter_fg: Color32::from_rgb(0x9A, 0x9A, 0xA6),
            text: Color32::from_rgb(0x1E, 0x1E, 0x24),
            current_line: Color32::from_rgba_unmultiplied(0, 0, 0, 10),
            selection: Color32::from_rgba_unmultiplied(0x72, 0x00, 0xCA, 50),
            cursor: Color32::from_rgb(0x1E, 0x1E, 0x24),
            bracket: Color32::from_rgba_unmultiplied(0x00, 0x75, 0xD3, 90),
            find_match: Color32::from_rgba_unmultiplied(0xA7, 0x87, 0x00, 70),
            find_current: Color32::from_rgba_unmultiplied(0xA7, 0x87, 0x00, 150),
            error: Color32::from_rgb(0xC8, 0x1E, 0x1E),
            warning: Color32::from_rgb(0xA7, 0x87, 0x00),
            info: Color32::from_rgb(0x00, 0x75, 0xD3),
            success: Color32::from_rgb(0x1F, 0x8A, 0x4C),
            dark: false,
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct EditorResponse {
    pub changed: bool,
    pub save_requested: bool,
    pub focused: bool,
    pub copied: Option<String>,
    /// Text typed this frame (the last `Text` event), for completion
    /// triggers.
    pub typed: Option<String>,
    /// Keys the view left alone because [`EditorView::popup_open`] was set:
    /// arrows, Page Up/Down, Enter, Tab and Escape, in order.
    pub popup_keys: Vec<egui::Key>,
    /// The char under the mouse and where the mouse is, while it is over
    /// the text (hover requests).
    pub hover_char: Option<usize>,
    pub hover_pos: Option<Pos2>,
    /// A plain click in the text (closes popups).
    pub clicked: bool,
    /// Ctrl+click placed the cursor (go to the implementation, else the
    /// definition).
    pub ctrl_clicked: bool,
    /// The word under the mouse while Ctrl is held and
    /// [`EditorView::link_hover`] is on, as a char range: it is drawn
    /// underlined, a link a Ctrl+click follows (CR-0117).
    pub link_word: Option<(usize, usize)>,
    /// Ctrl+Alt+click placed the cursor (go to implementation).
    pub ctrl_alt_clicked: bool,
    /// A click in the gutter (left of the line numbers): the 0-based line
    /// (toggles a breakpoint).
    pub gutter_clicked: Option<usize>,
    /// A click on a test's run mark ([`EditorView::run_marks`]): the
    /// 0-based line.
    pub run_mark_clicked: Option<usize>,
    /// A click on a line's implementations arrow
    /// ([`EditorView::impl_marks`]): the 0-based line.
    pub impl_mark_clicked: Option<usize>,
}

/// The tests of a text, and the versions of it and of its tree.
type FoundTests = ((u64, u64), Arc<Vec<crate::TestMark>>);

/// The mark beside a test: what the last run said of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunMark {
    /// Not run, or skipped.
    Ready,
    Passed,
    Failed,
}

impl RunMark {
    fn on(marks: &[(usize, Self)], line: usize) -> Option<Self> {
        let i = marks.binary_search_by_key(&line, |m| m.0).ok()?;
        Some(marks[i].1)
    }

    /// A play triangle; on a disc with a tick or a cross once it has run.
    fn draw(self, painter: &egui::Painter, c: Pos2, r: f32, theme: &EditorTheme) {
        let at = |x: f32, y: f32| Pos2::new(c.x + x * r, c.y + y * r);
        let ink = egui::Stroke::new(1.5, theme.gutter_bg);
        match self {
            Self::Ready => {
                let points = vec![at(-0.6, -0.85), at(0.9, 0.0), at(-0.6, 0.85)];
                let shape = egui::Shape::convex_polygon(points, theme.success, egui::Stroke::NONE);
                painter.add(shape);
            }
            Self::Passed => {
                painter.circle_filled(c, r, theme.success);
                painter.line_segment([at(-0.5, 0.0), at(-0.1, 0.45)], ink);
                painter.line_segment([at(-0.1, 0.45), at(0.55, -0.4)], ink);
            }
            Self::Failed => {
                painter.circle_filled(c, r, theme.error);
                painter.line_segment([at(-0.4, -0.4), at(0.4, 0.4)], ink);
                painter.line_segment([at(-0.4, 0.4), at(0.4, -0.4)], ink);
            }
        }
    }
}

/// A diagnostic underline: a char range and how serious it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Squiggle {
    pub start: usize,
    pub end: usize,
    pub level: SquiggleLevel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SquiggleLevel {
    Error,
    Warning,
    Info,
    Hint,
}

/// The find bar's words. The editor is a library with no locale of its
/// own, so the app fills these from Fluent the way it fills the tab
/// strip's labels; the defaults keep a standalone view (and the tests)
/// readable.
#[derive(Debug, Clone)]
pub struct FindLabels {
    pub find: String,
    pub replace: String,
    pub replace_all: String,
    pub match_case: String,
    pub whole_word: String,
    pub regex: String,
    pub previous: String,
    pub next: String,
    pub close: String,
    pub no_results: String,
    /// "{current} of {total}", with `{n}` and `{of}` placeholders filled
    /// by the caller's locale.
    pub position: String,
}

impl Default for FindLabels {
    fn default() -> Self {
        Self {
            find: "Find".into(),
            replace: "Replace".into(),
            replace_all: "Replace All".into(),
            match_case: "Match Case".into(),
            whole_word: "Whole Word".into(),
            regex: "Regular Expression".into(),
            previous: "Previous".into(),
            next: "Next".into(),
            close: "Close".into(),
            no_results: "No results".into(),
            position: "{current} of {total}".into(),
        }
    }
}

impl FindLabels {
    /// `position` with its two placeholders filled.
    pub fn position_text(&self, current: usize, total: usize) -> String {
        self.position
            .replace("{current}", &current.to_string())
            .replace("{total}", &total.to_string())
    }
}

#[derive(Debug, Default, Clone)]
pub struct FindState {
    pub open: bool,
    pub replace_open: bool,
    pub query: String,
    pub replacement: String,
    pub regex: bool,
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub matches: Vec<(usize, usize)>,
    pub current: usize,
    pub focus_query: bool,
    last_key: (String, bool, bool, bool, u64),
}

/// How a line differs from the last commit, for the gutter marker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineMark {
    Added,
    Modified,
    /// Lines were removed just above this one.
    Deleted,
}

impl LineMark {
    pub fn colour(self) -> Color32 {
        match self {
            LineMark::Added => Color32::from_rgb(0x3F, 0xB9, 0x50),
            LineMark::Modified => Color32::from_rgb(0x4A, 0x90, 0xD9),
            LineMark::Deleted => Color32::from_rgb(0xE0, 0x4F, 0x4F),
        }
    }
}

pub struct EditorView {
    pub id: egui::Id,
    pub font_size: f32,
    pub read_only: bool,
    pub show_gutter: bool,
    pub tab_inserts_spaces: bool,
    pub language: Language,
    pub find: FindState,
    /// What the find bar calls its controls (see [`FindLabels`]).
    pub labels: FindLabels,
    pub goto_open: bool,
    pub goto_text: String,
    pub right_click_copy_paste: bool,
    /// Character ranges underlined as errors (SQL error position, …).
    pub error_ranges: Vec<(usize, usize)>,
    /// Diagnostics from a language server, underlined by severity.
    pub squiggles: Vec<Squiggle>,
    /// A popup (completion) owns the navigation keys: the view reports
    /// them in `EditorResponse::popup_keys` instead of acting on them.
    pub popup_open: bool,
    /// 0-based lines with a breakpoint, drawn as dots in the gutter; the
    /// bool says whether the adapter verified it.
    pub breakpoints: Vec<(usize, bool)>,
    /// The line the debugger stopped on (0-based), highlighted with an
    /// arrow in the gutter.
    pub exec_line: Option<usize>,
    /// Change markers at the gutter's left edge, indexed by line (the Git
    /// changes against the last commit). Lines past the end have none.
    pub line_marks: Vec<Option<LineMark>>,
    /// Lines with a background of their own: a conflict, a change. An empty
    /// range is a line across the top of the line it is at.
    pub bands: Vec<(std::ops::Range<usize>, Color32)>,
    /// Screen rectangle of the primary cursor after the last `show`, for
    /// popups anchored at the caret (completion).
    pub cursor_rect: Option<Rect>,
    /// Hovering a `{{ name }}` shows that variable's value (a secret
    /// masked), through the Services `hs_ui::varpeek::install` stored. Off
    /// by default; an owner whose text takes `{{}}` variables (an API
    /// body, a script) turns it on.
    pub var_tips: bool,
    /// Underline the word under the mouse while Ctrl is held, with a
    /// pointing hand: the owner follows a Ctrl+click on it. Off by
    /// default; on where something answers the click (CR-0117).
    pub link_hover: bool,
    /// Keep a slot right of the line numbers for the implementations
    /// arrows. On for a whole file, whether a line has one yet or not, so
    /// the text does not move when the server's answers arrive.
    pub impl_slot: bool,
    /// 0-based lines whose declaration has implementations elsewhere: each
    /// wears an arrow in that slot, and a click on it is
    /// [`EditorResponse::impl_mark_clicked`].
    pub impl_marks: Vec<usize>,
    /// The arrow's tooltip.
    pub impl_mark_tip: String,
    /// Keep the same slot for the marks beside tests, which win over an
    /// arrow on the same line.
    pub run_slot: bool,
    /// 0-based lines with a test, in order: each wears a mark a click runs
    /// it by ([`EditorResponse::run_mark_clicked`]).
    pub run_marks: Vec<(usize, RunMark)>,
    /// The mark's tooltip.
    pub run_mark_tip: String,
    /// The tests last found, and the text and parse they were found in.
    tests: Option<FoundTests>,
    /// Ranges of lines can be folded (editor.md §4.5): an arrow beside
    /// each, in a slot left of the text. Off by default.
    pub folding: bool,
    /// The file in small at the right edge, where there is room. Off by
    /// default.
    pub minimap: bool,
    map: Minimap,
    highlighter: Box<dyn Colours>,
    scroll_to_cursor: bool,
    /// Where that puts the cursor's line; `None` moves as little as it can.
    scroll_align: Option<egui::Align>,
    last_version: u64,
    dragging: bool,
    blink_start: f64,
}

const GUTTER_PAD: f32 = 12.0;
/// The width of the implementations arrows' slot, in character cells.
const IMPL_SLOT_CELLS: f32 = 2.0;
/// The width of the folding arrows' slot, in character cells.
const FOLD_SLOT_CELLS: f32 = 1.6;
/// The width of the box that stands for what is folded, in cells.
const FOLD_BOX_CELLS: f32 = 3.0;

impl EditorView {
    pub fn new(id: egui::Id, language: Language, dark: bool, font_size: f32) -> Self {
        let highlighter = highlight::colours(&language, dark);
        Self {
            id,
            font_size,
            read_only: false,
            show_gutter: true,
            tab_inserts_spaces: !language.use_tabs,
            language,
            find: FindState::default(),
            labels: FindLabels::default(),
            goto_open: false,
            goto_text: String::new(),
            right_click_copy_paste: true,
            error_ranges: Vec::new(),
            squiggles: Vec::new(),
            popup_open: false,
            breakpoints: Vec::new(),
            exec_line: None,
            line_marks: Vec::new(),
            bands: Vec::new(),
            cursor_rect: None,
            var_tips: false,
            link_hover: false,
            impl_slot: false,
            impl_marks: Vec::new(),
            run_slot: false,
            run_marks: Vec::new(),
            run_mark_tip: String::new(),
            tests: None,
            impl_mark_tip: String::new(),
            folding: false,
            minimap: false,
            map: Minimap::new(id.with("minimap")),
            highlighter,
            scroll_to_cursor: false,
            scroll_align: None,
            last_version: u64::MAX,
            dragging: false,
            blink_start: 0.0,
        }
    }

    pub fn set_language(&mut self, lang: Language) {
        self.tab_inserts_spaces = !lang.use_tabs;
        // `show` sets the theme before a line is drawn.
        self.highlighter = highlight::colours(&lang, true);
        self.language = lang;
    }

    pub fn set_dark(&mut self, dark: bool) {
        self.highlighter.set_dark(dark);
    }

    pub fn scroll_to_cursor(&mut self) {
        self.scroll_to_cursor = true;
    }

    /// Show the cursor's line in the middle, with what is around it.
    pub fn centre_cursor(&mut self) {
        self.scroll_to_cursor = true;
        self.scroll_align = Some(egui::Align::Center);
    }

    pub fn open_find(&mut self, replace: bool, seed: Option<String>) {
        self.find.open = true;
        self.find.replace_open = replace;
        if let Some(s) = seed.filter(|s| !s.is_empty() && !s.contains('\n')) {
            self.find.query = s;
        }
        self.find.focus_query = true;
    }

    fn cell(&self, ui: &egui::Ui) -> (egui::FontId, Vec2) {
        let font = egui::FontId::new(self.font_size, hs_ui::fonts::editor_family());
        let size = ui.fonts_mut(|f| {
            Vec2::new(
                f.glyph_width(&font, 'M').max(1.0),
                (f.row_height(&font) * 1.25).max(1.0),
            )
        });
        (font, size)
    }

    /// Draw and handle input. `buf` and `cursors` are owned by the caller.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        buf: &mut Buffer,
        cursors: &mut Cursors,
        theme: &EditorTheme,
    ) -> EditorResponse {
        let mut resp = EditorResponse::default();
        if buf.version() != self.last_version {
            // Changed outside the view (a new file, the AI assistant, a
            // reload): the cached highlight spans no longer match the lines.
            self.highlighter.invalidate_all();
            self.last_version = buf.version();
        }
        self.highlighter.set_dark(theme.dark);
        self.highlighter.wake(ui.ctx());
        // A cursor moved from outside: a go-to, a hit, a restored tab.
        self.reveal_cursors(buf, cursors);

        // Bars above the text.
        self.find_bar(ui, buf, cursors, theme, &mut resp);
        self.goto_bar(ui, buf, cursors, theme);

        let (font, cell) = self.cell(ui);
        // The implementations arrows' slot, between the number and the text.
        let impl_slot = if self.show_gutter && (self.impl_slot || self.run_slot) {
            IMPL_SLOT_CELLS * cell.x
        } else {
            0.0
        };
        let fold_slot = if self.show_gutter && self.folding {
            FOLD_SLOT_CELLS * cell.x
        } else {
            0.0
        };
        let gutter_w = if self.show_gutter {
            (buf.len_lines().max(1).to_string().len() as f32 + 2.5) * cell.x
                + GUTTER_PAD
                + impl_slot
                + fold_slot
        } else {
            4.0
        };
        let total_lines = buf.len_lines();
        let rows = buf.rows();
        let max_chars = buf.max_line_chars();
        let content_size = Vec2::new(
            gutter_w + (max_chars as f32 + 4.0) * cell.x,
            rows as f32 * cell.y + cell.y,
        );

        let outer = ui.available_rect_before_wrap();
        ui.painter()
            .rect_filled(outer, CornerRadius::ZERO, theme.background);

        let map_rect = (self.minimap && outer.width() >= minimap::MIN_EDITOR_WIDTH)
            .then(|| outer.with_min_x(outer.right() - minimap::WIDTH));
        let text_rect = map_rect.map_or(outer, |m| outer.with_max_x(m.left()));
        let mut text_ui = ui.new_child(egui::UiBuilder::new().max_rect(text_rect));

        let scroll = egui::ScrollArea::both()
            .id_salt(self.id.with("scroll"))
            .auto_shrink([false, false]);
        let id = self.id;
        let mut scroll_out = scroll.show_viewport(&mut text_ui, |ui, viewport| {
            ui.set_min_size(content_size);
            let origin = ui.min_rect().min;
            let text_x = origin.x + gutter_w;
            // Rows; the line of each is the buffer's to say.
            let first = ((viewport.min.y / cell.y).floor() as usize).min(rows.saturating_sub(1));
            let last = (((viewport.max.y / cell.y).ceil() as usize) + 1).min(rows);
            let visible_rows = ((viewport.height() / cell.y).floor() as usize).max(1);

            // Interaction over the whole content.
            let content_rect = Rect::from_min_size(origin, content_size.max(viewport.size()));
            let response = ui.interact(content_rect, id, Sense::click_and_drag());
            response.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, "editor")
            });
            if response.clicked() || response.drag_started() {
                ui.memory_mut(|m| m.request_focus(id));
            }
            let focused = ui.memory(|m| m.has_focus(id));
            resp.focused = focused;

            // The line under a point; none below the text.
            let line_under = |pos: Pos2| -> Option<usize> {
                let row = ((pos.y - origin.y) / cell.y).floor().max(0.0) as usize;
                (row < rows).then(|| buf.line_at(row))
            };
            let pos_to_char = |pos: Pos2| -> usize {
                let line = line_under(pos).unwrap_or(total_lines.saturating_sub(1));
                let col = (((pos.x - text_x) / cell.x) + 0.5).floor().max(0.0) as usize;
                buf.line_col_to_char(line, col)
            };

            // Mouse.
            if response.drag_started() {
                if let Some(p) = response.interact_pointer_pos() {
                    let at = pos_to_char(p);
                    let mods = ui.input(|i| i.modifiers);
                    if mods.alt {
                        cursors.list.push(Cursor::at(at));
                    } else if mods.shift {
                        let c = cursors.list.last_mut().unwrap();
                        c.head = at;
                    } else {
                        cursors.set_single(Cursor::at(at));
                    }
                    cursors.normalise(buf.len_chars());
                    self.dragging = true;
                }
            } else if response.dragged() && self.dragging {
                if let Some(p) = response.interact_pointer_pos() {
                    let at = pos_to_char(p);
                    if let Some(c) = cursors.list.last_mut() {
                        c.head = at;
                        c.goal_col = None;
                    }
                }
            } else if response.drag_stopped() {
                self.dragging = false;
                cursors.normalise(buf.len_chars());
            }
            let gutter_click = response.clicked()
                && self.show_gutter
                && response
                    .interact_pointer_pos()
                    .is_some_and(|p| p.x < text_x - GUTTER_PAD / 2.0);
            // The centre of the implementations arrows' slot, and the
            // marked line a point is on the arrow of.
            let mark_cx = text_x - GUTTER_PAD / 2.0 - fold_slot - impl_slot / 2.0;
            let mark_at = |p: Pos2| -> Option<usize> {
                let line = line_under(p)?;
                (impl_slot > 0.0
                    && (p.x - mark_cx).abs() <= impl_slot / 2.0
                    && (RunMark::on(&self.run_marks, line).is_some()
                        || self.impl_marks.contains(&line)))
                .then_some(line)
            };
            // The folding arrows in sight, and the line a point is on the
            // arrow of, or on the box after a folded line's text.
            let fold_cx = text_x - GUTTER_PAD / 2.0 - fold_slot / 2.0;
            let folded: Vec<usize> = buf.folded().iter().map(|f| f.0).collect();
            let foldable = if fold_slot > 0.0 && first < last {
                fold_starts(
                    self.highlighter.as_mut(),
                    buf,
                    buf.line_at(first)..buf.line_at(last - 1) + 1,
                )
            } else {
                Vec::new()
            };
            let box_x = |line: usize| text_x + (buf.line_len(line) as f32 + 1.0) * cell.x;
            let fold_at = |p: Pos2| -> Option<usize> {
                let line = line_under(p)?;
                let is_folded = folded.binary_search(&line).is_ok();
                let on_arrow = fold_slot > 0.0
                    && (p.x - fold_cx).abs() <= fold_slot / 2.0
                    && (is_folded || foldable.binary_search(&line).is_ok());
                let on_box = is_folded
                    && (box_x(line)..=box_x(line) + FOLD_BOX_CELLS * cell.x).contains(&p.x);
                (on_arrow || on_box).then_some(line)
            };
            let fold_clicked = response
                .interact_pointer_pos()
                .filter(|_| response.clicked())
                .and_then(fold_at);
            if fold_clicked.is_none()
                && gutter_click
                && let Some(p) = response.interact_pointer_pos()
            {
                if let Some(marked) = mark_at(p) {
                    if RunMark::on(&self.run_marks, marked).is_some() {
                        resp.run_mark_clicked = Some(marked);
                    } else {
                        resp.impl_mark_clicked = Some(marked);
                    }
                } else {
                    resp.gutter_clicked = line_under(p);
                }
            }
            if response.hovered()
                && ui
                    .input(|i| i.pointer.hover_pos())
                    .is_some_and(|p| fold_at(p).is_some())
            {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if response.hovered()
                && let Some(p) = ui.input(|i| i.pointer.hover_pos())
                && let Some(line) = mark_at(p)
            {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                let tip = match RunMark::on(&self.run_marks, line) {
                    Some(_) => &self.run_mark_tip,
                    None => &self.impl_mark_tip,
                };
                if !tip.is_empty() {
                    response.clone().on_hover_text_at_pointer(tip.as_str());
                }
            }
            if response.clicked()
                && !self.dragging
                && !gutter_click
                && fold_clicked.is_none()
                && let Some(p) = response.interact_pointer_pos()
            {
                let at = pos_to_char(p);
                let mods = ui.input(|i| i.modifiers);
                if mods.command && mods.alt {
                    // Asked for before Alt alone, which adds a cursor.
                    cursors.set_single(Cursor::at(at));
                    resp.ctrl_alt_clicked = true;
                } else if mods.alt {
                    cursors.list.push(Cursor::at(at));
                } else if mods.shift {
                    cursors.list.last_mut().unwrap().head = at;
                } else {
                    cursors.set_single(Cursor::at(at));
                    resp.ctrl_clicked = mods.command;
                }
                resp.clicked = true;
                cursors.normalise(buf.len_chars());
                self.blink_start = ui.input(|i| i.time);
            }
            if response.double_clicked()
                && let Some(p) = response.interact_pointer_pos()
            {
                let at = pos_to_char(p);
                cursors.set_single(Cursor {
                    head: buf.word_end(at),
                    anchor: buf.word_start(at),
                    goal_col: None,
                });
            }
            if response.triple_clicked()
                && let Some(p) = response.interact_pointer_pos()
            {
                let at = pos_to_char(p);
                let (line, _) = buf.char_to_line_col(at);
                let s = buf.line_start(line);
                let e = if line + 1 < total_lines {
                    buf.line_start(line + 1)
                } else {
                    buf.len_chars()
                };
                cursors.set_single(Cursor {
                    head: e,
                    anchor: s,
                    goal_col: None,
                });
            }
            if self.right_click_copy_paste && response.secondary_clicked() {
                ui.memory_mut(|m| m.request_focus(id));
                let selected = selected_text(buf, cursors);
                if selected.is_empty() {
                    ui.ctx()
                        .send_viewport_cmd(egui::ViewportCommand::RequestPaste);
                } else {
                    ui.ctx().copy_text(selected.clone());
                    for c in &mut cursors.list {
                        c.collapse();
                    }
                    resp.copied = Some(selected);
                }
            }
            if ui.input(|i| i.modifiers.command) && response.hovered() {
                let dy = ui.input(|i| i.smooth_scroll_delta.y);
                if dy.abs() > 0.0 {
                    self.font_size = (self.font_size + dy.signum() * 1.0).clamp(8.0, 40.0);
                }
            }
            if response.hovered()
                && let Some(p) = ui.input(|i| i.pointer.hover_pos())
                && p.x >= text_x
            {
                resp.hover_char = Some(pos_to_char(p));
                resp.hover_pos = Some(p);
                if self.link_hover && ui.input(|i| i.modifiers.command) {
                    // The cell under the pointer (not the nearest gap).
                    let col = ((p.x - text_x) / cell.x).floor().max(0.0) as usize;
                    if let Some(line) = line_under(p)
                        && col < buf.line_len(line)
                    {
                        let at = buf.line_col_to_char(line, col);
                        if buf.char_at(at).is_some_and(Buffer::is_word_char) {
                            let (from, to) = (buf.word_start(at), buf.word_end(at));
                            let first = buf.char_to_line_col(from).1;
                            let y = origin.y + (buf.row_of(line) + 1) as f32 * cell.y - 1.0;
                            ui.painter().hline(
                                text_x + first as f32 * cell.x
                                    ..=text_x + (first + (to - from)) as f32 * cell.x,
                                y,
                                egui::Stroke::new(1.0, theme.info),
                            );
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            resp.link_word = Some((from, to));
                        }
                    }
                }
                if self.var_tips {
                    // The cell under the pointer (not the nearest gap).
                    let col = ((p.x - text_x) / cell.x).floor().max(0.0) as usize;
                    if let Some(line) = line_under(p)
                        && col < buf.line_len(line)
                    {
                        let text = buf.line_text(line);
                        if text.contains("{{")
                            && let Some((byte, _)) = text.char_indices().nth(col)
                        {
                            hs_ui::varpeek::installed_reference_tip(&response, &text, byte);
                        }
                    }
                }
            }

            if let Some(line) = fold_clicked {
                self.toggle_fold(buf, cursors, line);
                ui.ctx().request_repaint();
            }

            // Keyboard.
            if focused {
                let changed = self.handle_keys(ui, buf, cursors, visible_rows, &mut resp);
                if changed {
                    resp.changed = true;
                    self.scroll_to_cursor = true;
                }
                if self.reveal_cursors(buf, cursors) {
                    ui.ctx().request_repaint();
                }
                ui.memory_mut(|m| {
                    m.set_focus_lock_filter(
                        id,
                        egui::EventFilter {
                            tab: true,
                            horizontal_arrows: true,
                            vertical_arrows: true,
                            // It only leaves the snippet.
                            escape: buf.snippet.is_some(),
                        },
                    )
                });
            }

            // Render visible lines. A key can have changed how many there are.
            let last = last.min(buf.rows());
            let first = first.min(last);
            let painter = ui.painter_at(
                viewport
                    .translate(origin.to_vec2())
                    .union(Rect::from_min_size(origin, content_size)),
            );
            let painter = painter.with_clip_rect(Rect::from_min_size(
                origin + viewport.min.to_vec2(),
                viewport.size(),
            ));
            let primary_line = buf.char_to_line_col(cursors.primary().head).0;
            if self.show_gutter {
                let gutter_rect = Rect::from_min_size(
                    Pos2::new(origin.x, origin.y + viewport.min.y),
                    Vec2::new(gutter_w - 4.0, viewport.height()),
                );
                painter.rect_filled(gutter_rect, CornerRadius::ZERO, theme.gutter_bg);
            }
            let bracket = if cursors.list.len() == 1 && !cursors.primary().has_selection() {
                buf.matching_bracket(cursors.primary().head, 20_000)
            } else {
                None
            };
            let blink_on = {
                let t = ui.input(|i| i.time) - self.blink_start;
                !focused || (t % 1.0) < 0.55
            };
            // The columns in sight of a line too long to highlight.
            let columns = |line_len: usize| {
                let col = |x: f32| ((x - gutter_w) / cell.x).max(0.0);
                (
                    (col(viewport.min.x).floor() as usize).min(line_len),
                    (col(viewport.max.x).ceil() as usize + 1).min(line_len),
                )
            };
            // The cursors in sight, picked out once a frame. Every cursor
            // was asked about for every line and drawn in sight or not, and
            // 587,820 of them made a frame take 40 to 100 ms (BUG-0132).
            let near: Vec<Cursor> = if first < last {
                let ends = |line: usize| {
                    let len = buf.line_len(line);
                    let (a, b) = if len > crate::highlight::MAX_HIGHLIGHT_LINE {
                        columns(len)
                    } else {
                        (0, len)
                    };
                    (buf.line_start(line) + a, buf.line_start(line) + b)
                };
                let (from, to) = (ends(buf.line_at(first)).0, ends(buf.line_at(last - 1)).1);
                cursors
                    .list
                    .iter()
                    .filter(|c| {
                        let (s, e) = c.range();
                        e >= from && s <= to
                    })
                    .copied()
                    .collect()
            } else {
                Vec::new()
            };
            for row in first..last {
                let line = buf.line_at(row);
                let y = origin.y + row as f32 * cell.y;
                let line_start = buf.line_start(line);
                let line_len = buf.line_len(line);
                // A line too long to highlight (a minified body, a file on
                // one line) is drawn by its visible columns only: egui lays
                // a text out whole, and one of 16 MB took 13 s (BUG-0129).
                let long = line_len > crate::highlight::MAX_HIGHLIGHT_LINE;
                let text = if long {
                    String::new()
                } else {
                    buf.line_text(line)
                };
                // The columns of such a line that are in sight.
                let in_sight = long.then(|| columns(line_len));
                for (lines, colour) in &self.bands {
                    let height = if lines.contains(&line) {
                        cell.y
                    } else if lines.is_empty() && lines.start == line {
                        2.0
                    } else {
                        continue;
                    };
                    let width = viewport.width().max(content_size.x);
                    painter.rect_filled(
                        Rect::from_min_size(Pos2::new(text_x - 2.0, y), Vec2::new(width, height)),
                        CornerRadius::ZERO,
                        if height < cell.y {
                            colour.to_opaque()
                        } else {
                            *colour
                        },
                    );
                }
                if line == primary_line && focused {
                    painter.rect_filled(
                        Rect::from_min_size(
                            Pos2::new(text_x - 2.0, y),
                            Vec2::new(viewport.width().max(content_size.x), cell.y),
                        ),
                        CornerRadius::ZERO,
                        theme.current_line,
                    );
                }
                if self.exec_line == Some(line) {
                    painter.rect_filled(
                        Rect::from_min_size(
                            Pos2::new(text_x - 2.0, y),
                            Vec2::new(viewport.width().max(content_size.x), cell.y),
                        ),
                        CornerRadius::ZERO,
                        theme.warning.linear_multiply(0.22),
                    );
                }
                // Selection.
                for c in &near {
                    if !c.has_selection() {
                        continue;
                    }
                    let (s, e) = c.range();
                    let ls = line_start;
                    let le = line_start + line_len;
                    if e < ls || s > le {
                        continue;
                    }
                    let a = s.max(ls) - ls;
                    let b = e.min(le) - ls;
                    if let Some((c0, c1)) = in_sight
                        && (b < c0 || a > c1)
                    {
                        continue;
                    }
                    let extra = if e > le { cell.x * 0.5 } else { 0.0 };
                    painter.rect_filled(
                        Rect::from_min_size(
                            Pos2::new(text_x + a as f32 * cell.x, y),
                            Vec2::new((b - a) as f32 * cell.x + extra, cell.y),
                        ),
                        CornerRadius::ZERO,
                        theme.selection,
                    );
                }
                // Find matches.
                if self.find.open {
                    for (i, (s, e)) in self.find.matches.iter().enumerate() {
                        if *e < line_start || *s > line_start + line_len {
                            continue;
                        }
                        let a = s.max(&line_start) - line_start;
                        let b = e.min(&(line_start + line_len)) - line_start;
                        // One line can hold every match of a search.
                        if let Some((c0, c1)) = in_sight
                            && (b < c0 || a > c1)
                        {
                            continue;
                        }
                        let col = if i == self.find.current {
                            theme.find_current
                        } else {
                            theme.find_match
                        };
                        painter.rect_filled(
                            Rect::from_min_size(
                                Pos2::new(text_x + a as f32 * cell.x, y),
                                Vec2::new((b - a).max(1) as f32 * cell.x, cell.y),
                            ),
                            CornerRadius::same(2),
                            col,
                        );
                    }
                }
                // Bracket highlight.
                if let Some((bs, be)) = bracket {
                    for b in [bs, be] {
                        if b >= line_start && b < line_start + line_len {
                            painter.rect_filled(
                                Rect::from_min_size(
                                    Pos2::new(text_x + (b - line_start) as f32 * cell.x, y),
                                    cell,
                                ),
                                CornerRadius::same(2),
                                theme.bracket,
                            );
                        }
                    }
                }
                // Change marker.
                if self.show_gutter
                    && let Some(Some(m)) = self.line_marks.get(line)
                {
                    let x = origin.x + 1.0;
                    match m {
                        LineMark::Deleted => {
                            // A wedge on the line where text was removed.
                            painter.add(egui::Shape::convex_polygon(
                                vec![
                                    Pos2::new(x, y - 3.0),
                                    Pos2::new(x + 5.0, y),
                                    Pos2::new(x, y + 3.0),
                                ],
                                m.colour(),
                                egui::Stroke::NONE,
                            ));
                        }
                        _ => {
                            painter.rect_filled(
                                Rect::from_min_size(Pos2::new(x, y), Vec2::new(3.0, cell.y)),
                                CornerRadius::ZERO,
                                m.colour(),
                            );
                        }
                    }
                }
                // Breakpoint dot and the execution arrow, left of the number.
                if self.show_gutter {
                    let cx = origin.x + 6.0 + cell.x * 0.5;
                    let cy = y + cell.y / 2.0;
                    if let Some((_, verified)) = self.breakpoints.iter().find(|(l, _)| *l == line) {
                        let r = (cell.y * 0.28).clamp(3.0, 6.0);
                        if *verified {
                            painter.circle_filled(Pos2::new(cx, cy), r, theme.error);
                        } else {
                            painter.circle_stroke(
                                Pos2::new(cx, cy),
                                r,
                                egui::Stroke::new(1.5, theme.error),
                            );
                        }
                    }
                    if self.exec_line == Some(line) {
                        let w = (cell.y * 0.35).clamp(4.0, 7.0);
                        painter.add(egui::Shape::convex_polygon(
                            vec![
                                Pos2::new(cx - w * 0.6, cy - w),
                                Pos2::new(cx + w, cy),
                                Pos2::new(cx - w * 0.6, cy + w),
                            ],
                            theme.warning,
                            egui::Stroke::NONE,
                        ));
                    }
                }
                // The implementations arrow, right of the number: a disc
                // with a down arrow cut into it.
                if let Some(mark) = RunMark::on(&self.run_marks, line).filter(|_| impl_slot > 0.0) {
                    let c = Pos2::new(mark_cx, y + cell.y / 2.0);
                    mark.draw(&painter, c, (cell.y * 0.36).clamp(4.0, 8.0), theme);
                } else if impl_slot > 0.0 && self.impl_marks.contains(&line) {
                    let c = Pos2::new(mark_cx, y + cell.y / 2.0);
                    let r = (cell.y * 0.36).clamp(4.0, 8.0);
                    painter.circle_filled(c, r, theme.info);
                    let a = r * 0.55;
                    let ink = egui::Stroke::new(1.5, theme.gutter_bg);
                    painter.line_segment([Pos2::new(c.x, c.y - a), Pos2::new(c.x, c.y + a)], ink);
                    painter.line_segment(
                        [
                            Pos2::new(c.x - a * 0.8, c.y + a * 0.2),
                            Pos2::new(c.x, c.y + a),
                        ],
                        ink,
                    );
                    painter.line_segment(
                        [
                            Pos2::new(c.x + a * 0.8, c.y + a * 0.2),
                            Pos2::new(c.x, c.y + a),
                        ],
                        ink,
                    );
                }
                if let Ok(i) = folded.binary_search(&line)
                    && buf.is_hidden(folded[i] + 1)
                {
                    let r = Rect::from_min_size(
                        Pos2::new(text_x + (line_len as f32 + 1.0) * cell.x, y + cell.y * 0.2),
                        Vec2::new(FOLD_BOX_CELLS * cell.x, cell.y * 0.6),
                    );
                    painter.rect_filled(r, CornerRadius::same(3), theme.selection);
                    for i in -1i8..=1 {
                        let at = r.center() + Vec2::new(f32::from(i) * cell.x * 0.7, 0.0);
                        painter.circle_filled(at, 1.3, theme.text);
                    }
                }
                if fold_slot > 0.0 {
                    let closed = folded.binary_search(&line).is_ok();
                    if closed || foldable.binary_search(&line).is_ok() {
                        let c = Pos2::new(fold_cx, y + cell.y / 2.0);
                        let (a, b) = (cell.x * 0.45, cell.x * 0.25);
                        let points = if closed {
                            [Vec2::new(-b, -a), Vec2::new(b, 0.0), Vec2::new(-b, a)]
                        } else {
                            [Vec2::new(-a, -b), Vec2::new(0.0, b), Vec2::new(a, -b)]
                        };
                        let ink = if closed { theme.text } else { theme.gutter_fg };
                        painter.add(egui::Shape::line(
                            points.map(|p| c + p).to_vec(),
                            egui::Stroke::new(1.5, ink),
                        ));
                    }
                }
                // Gutter number.
                if self.show_gutter {
                    let n = (line + 1).to_string();
                    let col = if line == primary_line {
                        theme.text
                    } else {
                        theme.gutter_fg
                    };
                    painter.text(
                        Pos2::new(
                            origin.x + gutter_w - GUTTER_PAD - impl_slot - fold_slot,
                            y + (cell.y - self.font_size) / 2.0 - 1.0,
                        ),
                        egui::Align2::RIGHT_TOP,
                        n,
                        font.clone(),
                        col,
                    );
                }
                // Text runs.
                let spans = self.highlighter.spans(buf, line);
                let text_y = y + (cell.y - self.font_size) / 2.0 - 1.0;
                if let Some((c0, c1)) = in_sight {
                    if c0 < c1 {
                        // Millions of columns along, the offset is past
                        // what an `f32` holds to the pixel; the product at
                        // least is not rounded twice. The view's own
                        // origin is an `f32`, so the text can still sit a
                        // few pixels off there.
                        let x = (f64::from(text_x) + c0 as f64 * f64::from(cell.x)) as f32;
                        painter.text(
                            Pos2::new(x, text_y),
                            egui::Align2::LEFT_TOP,
                            buf.slice(line_start + c0, line_start + c1),
                            font.clone(),
                            theme.text,
                        );
                    }
                } else if spans.is_empty() {
                    if !text.is_empty() {
                        painter.text(
                            Pos2::new(text_x, text_y),
                            egui::Align2::LEFT_TOP,
                            &text,
                            font.clone(),
                            theme.text,
                        );
                    }
                } else {
                    let chars: Vec<char> = text.chars().collect();
                    for s in spans {
                        let a = s.start.min(chars.len());
                        let b = s.end.min(chars.len());
                        if a >= b {
                            continue;
                        }
                        let piece: String = chars[a..b].iter().collect();
                        if piece.trim().is_empty() {
                            continue;
                        }
                        painter.text(
                            Pos2::new(text_x + a as f32 * cell.x, text_y),
                            egui::Align2::LEFT_TOP,
                            piece,
                            font.clone(),
                            s.fg,
                        );
                    }
                }
                // Error underlines.
                for (s, e) in &self.error_ranges {
                    if *e < line_start || *s > line_start + line_len {
                        continue;
                    }
                    let a = s.max(&line_start) - line_start;
                    let b = e.min(&(line_start + line_len)) - line_start;
                    let x0 = text_x + a as f32 * cell.x;
                    let x1 = text_x + b.max(a + 1) as f32 * cell.x;
                    let base = y + cell.y - 2.0;
                    let mut pts = Vec::new();
                    let mut x = x0;
                    let mut up = false;
                    while x < x1 {
                        pts.push(Pos2::new(x, if up { base - 2.0 } else { base }));
                        x += 2.0;
                        up = !up;
                    }
                    pts.push(Pos2::new(x1, base));
                    painter.add(egui::Shape::line(pts, egui::Stroke::new(1.2, theme.error)));
                }
                // Diagnostics.
                for sq in &self.squiggles {
                    if sq.end < line_start || sq.start > line_start + line_len {
                        continue;
                    }
                    let a = sq.start.max(line_start) - line_start;
                    let b = sq.end.min(line_start + line_len) - line_start;
                    let x0 = text_x + a as f32 * cell.x;
                    let x1 = text_x + b.max(a + 1) as f32 * cell.x;
                    let colour = match sq.level {
                        SquiggleLevel::Error => theme.error,
                        SquiggleLevel::Warning => theme.warning,
                        SquiggleLevel::Info => theme.info,
                        SquiggleLevel::Hint => theme.gutter_fg,
                    };
                    wave(&painter, x0, x1, y + cell.y - 2.0, colour);
                }
                // Cursors.
                if focused && blink_on {
                    for c in &near {
                        if c.head >= line_start
                            && c.head <= line_start + line_len
                            && in_sight
                                .is_none_or(|(c0, c1)| (c0..=c1).contains(&(c.head - line_start)))
                        {
                            let x = text_x + (c.head - line_start) as f32 * cell.x;
                            painter.rect_filled(
                                Rect::from_min_size(Pos2::new(x - 1.0, y), Vec2::new(2.0, cell.y)),
                                CornerRadius::ZERO,
                                theme.cursor,
                            );
                        }
                    }
                }
            }
            if focused {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(500));
            }
            {
                let (l, c) = buf.char_to_line_col(cursors.primary().head);
                self.cursor_rect = Some(Rect::from_min_size(
                    Pos2::new(
                        text_x + c as f32 * cell.x,
                        origin.y + buf.row_of(l) as f32 * cell.y,
                    ),
                    Vec2::new(2.0, cell.y),
                ));
            }
            // Keep the primary cursor in view after edits/moves.
            if self.scroll_to_cursor {
                self.scroll_to_cursor = false;
                let (l, c) = buf.char_to_line_col(cursors.primary().head);
                let r = Rect::from_min_size(
                    Pos2::new(
                        text_x + c as f32 * cell.x - cell.x,
                        origin.y + buf.row_of(l) as f32 * cell.y,
                    ),
                    Vec2::new(cell.x * 3.0, cell.y),
                );
                ui.scroll_to_rect(r, self.scroll_align.take());
            }
        });
        ui.allocate_rect(outer, Sense::hover());
        if let Some(rect) = map_rect {
            let sight = Sight {
                rows: buf.rows() as f32,
                first: scroll_out.state.offset.y / cell.y,
                shown: scroll_out.inner_rect.height() / cell.y,
                fit: (rect.height() / 3.0).floor(),
            };
            let colours = self.highlighter.as_mut();
            if let Some(row) = self.map.show(ui, rect, sight, buf, colours, theme) {
                scroll_out.state.offset.y = row * cell.y;
                scroll_out.state.store(ui.ctx(), scroll_out.id);
                ui.ctx().request_repaint();
            }
        }
        resp
    }

    // ---- folding ------------------------------------------------------------

    /// Open the folds a cursor is in; whether there was one.
    fn reveal_cursors(&self, buf: &mut Buffer, cursors: &Cursors) -> bool {
        if buf.rows() == buf.len_lines() {
            return false;
        }
        let mut any = false;
        for c in &cursors.list {
            any |= buf.reveal(buf.char_to_line_col(c.head).0);
        }
        any
    }

    /// The tests in the text, from its syntax tree; found again only when
    /// the text or its tree has changed.
    pub fn tests(&mut self, buf: &Buffer) -> Arc<Vec<crate::TestMark>> {
        let key = (buf.version(), self.highlighter.stamp());
        if let Some((k, found)) = &self.tests
            && *k == key
        {
            return found.clone();
        }
        let found = Arc::new(self.highlighter.tests(buf));
        self.tests = Some(((buf.version(), self.highlighter.stamp()), found.clone()));
        found
    }

    /// The ranges that can fold and touch `lines`.
    fn fold_ranges(&mut self, buf: &Buffer, lines: &Range<usize>) -> Vec<(usize, usize)> {
        self.highlighter.folds(buf, lines).unwrap_or_else(|| {
            let mut all = fold::indent_ranges(buf.rope());
            all.retain(|r| r.0 < lines.end && r.1 >= lines.start);
            all
        })
    }

    /// Fold, and move a cursor that is now out of sight to the end of the
    /// line that stays.
    fn fold_lines(&mut self, buf: &mut Buffer, cursors: &mut Cursors, ranges: &[(usize, usize)]) {
        buf.fold(ranges);
        for c in &mut cursors.list {
            let line = buf.char_to_line_col(c.head).0;
            if buf.is_hidden(line) {
                let stays = buf.line_at(buf.row_of(line));
                *c = Cursor::at(buf.line_start(stays) + buf.line_len(stays));
            }
        }
        cursors.normalise(buf.len_chars());
    }

    fn toggle_fold(&mut self, buf: &mut Buffer, cursors: &mut Cursors, line: usize) {
        if buf.unfold(line) {
            return;
        }
        let ranges = self.fold_ranges(buf, &(line..line + 1));
        if let Some(range) = ranges.iter().find(|r| r.0 == line) {
            self.fold_lines(buf, cursors, &[*range]);
        }
    }

    /// Fold the innermost open range around the cursor.
    pub fn fold_at_cursor(&mut self, buf: &mut Buffer, cursors: &mut Cursors) {
        let line = buf.char_to_line_col(cursors.primary().head).0;
        let folded = buf.folded();
        let inner = self
            .fold_ranges(buf, &(line..line + 1))
            .into_iter()
            .filter(|r| r.0 <= line && line <= r.1 && !folded.iter().any(|f| f.0 == r.0))
            .max_by_key(|r| r.0);
        if let Some(range) = inner {
            self.fold_lines(buf, cursors, &[range]);
            self.scroll_to_cursor = true;
        }
    }

    /// Open the fold on the cursor's line.
    pub fn unfold_at_cursor(&mut self, buf: &mut Buffer, cursors: &Cursors) {
        buf.unfold(buf.char_to_line_col(cursors.primary().head).0);
        self.scroll_to_cursor = true;
    }

    pub fn fold_all(&mut self, buf: &mut Buffer, cursors: &mut Cursors) {
        let ranges = self.fold_ranges(buf, &(0..buf.len_lines()));
        self.fold_lines(buf, cursors, &ranges);
        self.scroll_to_cursor = true;
    }

    #[cfg(test)]
    pub(crate) fn minimap_made(&self) -> usize {
        self.map.made
    }

    #[cfg(test)]
    pub(crate) fn minimap_first(&self) -> f32 {
        self.map.first
    }

    pub fn unfold_all(&mut self, buf: &mut Buffer) {
        buf.unfold_all();
        self.scroll_to_cursor = true;
    }

    // ---- editing ------------------------------------------------------------

    /// Insert `text` at every cursor, replacing selections.
    pub fn insert_at_cursors(
        &mut self,
        buf: &mut Buffer,
        cursors: &mut Cursors,
        text: &str,
        kind: EditKind,
    ) {
        if self.read_only {
            return;
        }
        let before = cursors.snapshot();
        // In order and merged, so no edit reaches into another's and a
        // cursor is moved only by the cursors before it.
        cursors.normalise(buf.len_chars());
        // Apply from the highest cursor down so earlier positions stay valid.
        let n = text.chars().count();
        let edits: Vec<Edit> = cursors
            .list
            .iter()
            .rev()
            .map(|c| {
                let (s, e) = c.range();
                Edit {
                    pos: s,
                    removed: buf.slice(s, e),
                    inserted: text.to_string(),
                }
            })
            .collect();
        let min_line = buf.char_to_line_col(cursors.list[0].range().0).0;
        // Each cursor lands after its own text, moved on by what the cursors
        // before it put in and took out. Moving every other cursor for each
        // one cost 209 ms a key at 10,000 cursors (BUG-0132).
        let (mut added, mut removed) = (0usize, 0usize);
        for c in &mut cursors.list {
            let (s, e) = c.range();
            *c = Cursor::at(s + added - removed + n);
            added += n;
            removed += e - s;
        }
        buf.apply(edits, kind, before, cursors.snapshot());
        cursors.normalise(buf.len_chars());
        self.highlighter.invalidate_from(min_line);
        self.last_version = buf.version();
    }

    /// Delete the selection, or `count` chars before/after each cursor.
    fn delete_at_cursors(
        &mut self,
        buf: &mut Buffer,
        cursors: &mut Cursors,
        forward: bool,
        word: bool,
    ) {
        if self.read_only {
            return;
        }
        let before = cursors.snapshot();
        // In order and merged, as for typing.
        cursors.normalise(buf.len_chars());
        // What goes: the union of what each cursor asks for, as ranges in
        // order that do not meet. A word's deletion can reach into the
        // next cursor's or back past the one before; made one after the
        // other, such deletions took text no cursor asked for (BUG-0133).
        let mut gone: Vec<(usize, usize)> = Vec::with_capacity(cursors.list.len());
        for c in &cursors.list {
            let (mut s, mut e) = if c.has_selection() {
                c.range()
            } else if forward {
                let e = if word {
                    buf.next_word_boundary(c.head)
                } else {
                    (c.head + 1).min(buf.len_chars())
                };
                (c.head, e)
            } else {
                let s = if word {
                    buf.prev_word_boundary(c.head)
                } else {
                    c.head.saturating_sub(1)
                };
                (s, c.head)
            };
            if s == e {
                continue;
            }
            // The cursors are in order, so a range that reaches an earlier
            // one reaches the last of them first.
            while let Some(&(ls, le)) = gone.last() {
                if s >= le {
                    break;
                }
                s = s.min(ls);
                e = e.max(le);
                gone.pop();
            }
            gone.push((s, e));
        }
        let Some(&(lowest, _)) = gone.first() else {
            return;
        };
        let min_line = buf.char_to_line_col(lowest).0;
        // From the highest range down so earlier positions stay valid.
        let edits: Vec<Edit> = gone
            .iter()
            .rev()
            .map(|&(s, e)| Edit {
                pos: s,
                removed: buf.slice(s, e),
                inserted: String::new(),
            })
            .collect();
        // Each cursor lands where the range it is in starts, moved back by
        // the ranges before it. One walk of both: moving every other cursor
        // for each one cost the square of their number (BUG-0132).
        let (mut next, mut removed) = (0usize, 0usize);
        for c in &mut cursors.list {
            let at = c.range().0;
            while let Some(&(s, e)) = gone.get(next) {
                if e > at {
                    break;
                }
                removed += e - s;
                next += 1;
            }
            let start = gone.get(next).map_or(at, |&(s, _)| s.min(at));
            *c = Cursor::at(start - removed);
        }
        buf.apply(edits, EditKind::Deleting, before, cursors.snapshot());
        cursors.normalise(buf.len_chars());
        self.highlighter.invalidate_from(min_line);
        self.last_version = buf.version();
    }

    /// Replace the whole buffer text (used by replace-all and reload).
    pub fn replace_all_text(&mut self, buf: &mut Buffer, cursors: &mut Cursors, new_text: &str) {
        let old = buf.text();
        if old == new_text {
            return;
        }
        let before = cursors.snapshot();
        buf.apply(
            vec![Edit {
                pos: 0,
                removed: old,
                inserted: new_text.to_string(),
            }],
            EditKind::Other,
            before,
            vec![(0, 0)],
        );
        cursors.set_single(Cursor::at(0));
        self.highlighter.invalidate_all();
        self.last_version = buf.version();
    }

    /// Apply char-range edits (`start`, `end`, replacement), given
    /// last-first so earlier offsets stay valid, as one undo step; the
    /// cursor lands at `cursor` when given (a completion's final position),
    /// else stays where it was, shifted by the edits.
    pub fn apply_edits(
        &mut self,
        buf: &mut Buffer,
        cursors: &mut Cursors,
        edits: &[(usize, usize, String)],
        cursor: Option<usize>,
    ) {
        if self.read_only || edits.is_empty() {
            return;
        }
        let before = cursors.snapshot();
        let mut min_line = usize::MAX;
        let mut list = Vec::with_capacity(edits.len());
        let mut head = cursors.primary().head;
        for (s, e, text) in edits {
            let s = (*s).min(buf.len_chars());
            let e = (*e).min(buf.len_chars()).max(s);
            min_line = min_line.min(buf.char_to_line_col(s).0);
            let n = text.chars().count();
            if head >= e {
                head = head + n - (e - s);
            } else if head > s {
                head = s + n;
            }
            list.push(Edit {
                pos: s,
                removed: buf.slice(s, e),
                inserted: text.clone(),
            });
        }
        let after = cursor.unwrap_or(head);
        buf.apply(list, EditKind::Other, before, vec![(after, after)]);
        cursors.set_single(Cursor::at(after.min(buf.len_chars())));
        if min_line != usize::MAX {
            self.highlighter.invalidate_from(min_line);
        }
        self.last_version = buf.version();
        self.scroll_to_cursor = true;
    }

    /// Put a snippet in the place of `at`, with other edits that come with
    /// it, and go to its first stop (editor.md §4.3).
    pub fn insert_snippet(
        &mut self,
        buf: &mut Buffer,
        cursors: &mut Cursors,
        mut edits: Vec<(usize, usize, String)>,
        at: (usize, usize),
        body: &str,
    ) {
        if self.read_only {
            return;
        }
        let indent = buf.indent_of(buf.char_to_line_col(at.0).0);
        let snippet = Snippet::parse(body, &indent, &self.indent_unit());
        let mut start = at.0;
        for (s, e, text) in &edits {
            if *e <= at.0 {
                start = start + text.chars().count() - (e - s);
            }
        }
        edits.push((at.0, at.1, snippet.text.clone()));
        edits.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
        let (from, to) = snippet.first();
        self.apply_edits(buf, cursors, &edits, Some(start + to));
        if let Some(c) = cursors.list.first_mut() {
            c.anchor = start + from;
        }
        // Without stops of its own it is text for the one it is put in.
        if let Some(visit) = snippet.visit(start) {
            buf.snippet = Some(visit);
            self.select_stop(buf, cursors);
        }
    }

    /// Every place of the snippet's stop in turn gets a cursor.
    fn select_stop(&mut self, buf: &mut Buffer, cursors: &mut Cursors) {
        let Some(visit) = &buf.snippet else {
            return;
        };
        let mut places = visit.places();
        places.sort_unstable();
        cursors.list = places
            .into_iter()
            .map(|(start, end)| Cursor {
                head: end,
                anchor: start,
                goal_col: None,
            })
            .collect();
        // The last one is where the snippet ends: Tab is Tab again.
        if visit.is_over() {
            buf.snippet = None;
        }
        self.scroll_to_cursor = true;
    }

    /// Tab and Shift+Tab in a snippet; whether the cursor was in one.
    fn step_snippet(&mut self, buf: &mut Buffer, cursors: &mut Cursors, forward: bool) -> bool {
        let heads = || cursors.list.iter().map(|c| c.head);
        let Some(visit) = buf.snippet.as_mut().filter(|v| v.holds(heads())) else {
            buf.snippet = None;
            return false;
        };
        visit.step(forward);
        buf.break_undo_group();
        self.select_stop(buf, cursors);
        true
    }

    fn lines_of_selection(buf: &Buffer, c: &Cursor) -> (usize, usize) {
        let (s, e) = c.range();
        let (ls, _) = buf.char_to_line_col(s);
        let (mut le, col) = buf.char_to_line_col(e);
        if le > ls && col == 0 {
            le -= 1;
        }
        (ls, le)
    }

    /// Apply a per-line transform over the selected lines of the primary cursor.
    fn transform_lines(
        &mut self,
        buf: &mut Buffer,
        cursors: &mut Cursors,
        f: impl Fn(&str) -> String,
    ) {
        if self.read_only {
            return;
        }
        let c = cursors.primary();
        let (ls, le) = Self::lines_of_selection(buf, &c);
        let start = buf.line_start(ls);
        let end = buf.line_start(le) + buf.line_len(le);
        let old = buf.slice(start, end);
        let new: Vec<String> = old.split('\n').map(f).collect();
        let new = new.join("\n");
        if new == old {
            return;
        }
        let before = cursors.snapshot();
        buf.apply(
            vec![Edit {
                pos: start,
                removed: old,
                inserted: new.clone(),
            }],
            EditKind::Other,
            before,
            vec![],
        );
        let new_end = start + new.chars().count();
        cursors.set_single(Cursor {
            head: new_end,
            anchor: start,
            goal_col: None,
        });
        self.highlighter.invalidate_from(ls);
        self.last_version = buf.version();
    }

    fn toggle_comment(&mut self, buf: &mut Buffer, cursors: &mut Cursors) {
        let Some(token) = self.language.line_comment else {
            return;
        };
        let c = cursors.primary();
        let (ls, le) = Self::lines_of_selection(buf, &c);
        let all_commented = (ls..=le).all(|l| {
            let t = buf.line_text(l);
            t.trim().is_empty() || t.trim_start().starts_with(token)
        });
        let token = token.to_string();
        self.transform_lines(buf, cursors, |line| {
            if line.trim().is_empty() {
                return line.to_string();
            }
            let indent_len = line.len() - line.trim_start().len();
            let (indent, rest) = line.split_at(indent_len);
            if all_commented {
                let rest = rest.strip_prefix(token.as_str()).unwrap_or(rest);
                let rest = rest.strip_prefix(' ').unwrap_or(rest);
                format!("{indent}{rest}")
            } else {
                format!("{indent}{token} {rest}")
            }
        });
    }

    fn indent_unit(&self) -> String {
        if self.tab_inserts_spaces {
            " ".repeat(self.language.indent.max(1))
        } else {
            "\t".into()
        }
    }

    fn handle_keys(
        &mut self,
        ui: &mut egui::Ui,
        buf: &mut Buffer,
        cursors: &mut Cursors,
        visible_rows: usize,
        resp: &mut EditorResponse,
    ) -> bool {
        let events = ui.input(|i| i.events.clone());
        let mut changed = false;
        for ev in events {
            match ev {
                egui::Event::Text(t) => {
                    if ui.input(|i| i.modifiers.alt) {
                        continue;
                    }
                    resp.typed = Some(t.clone());
                    let open = match t.as_str() {
                        "(" => Some(")"),
                        "[" => Some("]"),
                        "{" => Some("}"),
                        _ => None,
                    };
                    let closers = [")", "]", "}"];
                    // Overtype a closing bracket that is already there.
                    if closers.contains(&t.as_str())
                        && cursors.list.len() == 1
                        && !cursors.primary().has_selection()
                        && buf.char_at(cursors.primary().head).map(|c| c.to_string())
                            == Some(t.clone())
                    {
                        cursors.move_all(buf, Move::Right, false);
                        changed = true;
                        continue;
                    }
                    if let Some(close) = open
                        .filter(|_| cursors.list.len() == 1 && !cursors.primary().has_selection())
                    {
                        let next = buf.char_at(cursors.primary().head);
                        if next.is_none_or(|c| {
                            c.is_whitespace() || closers.iter().any(|x| x.starts_with(c))
                        }) {
                            self.insert_at_cursors(
                                buf,
                                cursors,
                                &format!("{t}{close}"),
                                EditKind::Typing,
                            );
                            cursors.move_all(buf, Move::Left, false);
                            changed = true;
                            continue;
                        }
                    }
                    self.insert_at_cursors(buf, cursors, &t, EditKind::Typing);
                    changed = true;
                }
                egui::Event::Paste(text) => {
                    let text = text.replace("\r\n", "\n");
                    self.insert_at_cursors(buf, cursors, &text, EditKind::Other);
                    changed = true;
                }
                egui::Event::Copy | egui::Event::Cut => {
                    let text = selected_text(buf, cursors);
                    if !text.is_empty() {
                        ui.ctx().copy_text(text.clone());
                        resp.copied = Some(text);
                    }
                    if matches!(ev, egui::Event::Cut) && cursors.has_selection() {
                        self.delete_at_cursors(buf, cursors, false, false);
                        changed = true;
                    }
                }
                egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers: m,
                    ..
                } => {
                    use egui::Key as K;
                    let ctrl = m.command;
                    let shift = m.shift;
                    let alt = m.alt;
                    if self.popup_open
                        && !ctrl
                        && !alt
                        && matches!(
                            key,
                            K::ArrowUp
                                | K::ArrowDown
                                | K::PageUp
                                | K::PageDown
                                | K::Enter
                                | K::Tab
                                | K::Escape
                        )
                    {
                        resp.popup_keys.push(key);
                        continue;
                    }
                    match key {
                        K::ArrowLeft => cursors.move_all(
                            buf,
                            if ctrl { Move::WordLeft } else { Move::Left },
                            shift,
                        ),
                        K::ArrowRight => cursors.move_all(
                            buf,
                            if ctrl { Move::WordRight } else { Move::Right },
                            shift,
                        ),
                        K::ArrowUp if ctrl && alt => cursors.add_cursor_vertical(buf, false),
                        K::ArrowDown if ctrl && alt => cursors.add_cursor_vertical(buf, true),
                        K::ArrowUp if alt => {
                            self.move_lines(buf, cursors, -1);
                            changed = true;
                        }
                        K::ArrowDown if alt && !shift => {
                            self.move_lines(buf, cursors, 1);
                            changed = true;
                        }
                        K::ArrowDown if alt && shift => {
                            self.duplicate_lines(buf, cursors);
                            changed = true;
                        }
                        K::ArrowUp => cursors.move_all(buf, Move::Up, shift),
                        K::ArrowDown => cursors.move_all(buf, Move::Down, shift),
                        K::Home => cursors.move_all(
                            buf,
                            if ctrl {
                                Move::DocStart
                            } else {
                                Move::LineStart
                            },
                            shift,
                        ),
                        K::End => cursors.move_all(
                            buf,
                            if ctrl { Move::DocEnd } else { Move::LineEnd },
                            shift,
                        ),
                        K::PageUp => cursors.move_all(buf, Move::PageUp(visible_rows), shift),
                        K::PageDown => cursors.move_all(buf, Move::PageDown(visible_rows), shift),
                        K::Backspace => {
                            self.delete_at_cursors(buf, cursors, false, ctrl);
                            changed = true;
                        }
                        K::Delete => {
                            self.delete_at_cursors(buf, cursors, true, ctrl);
                            changed = true;
                        }
                        K::Enter if !ctrl => {
                            // Auto-indent: copy the current line's indentation; extra level after an opener.
                            let (line, col) = buf.char_to_line_col(cursors.primary().head);
                            let indent = buf.indent_of(line);
                            let before_cursor =
                                buf.line_text(line).chars().take(col).collect::<String>();
                            let opener = before_cursor.trim_end().ends_with(['{', '(', '[', ':']);
                            let mut text = format!("\n{indent}");
                            if opener {
                                text.push_str(&self.indent_unit());
                            }
                            self.insert_at_cursors(buf, cursors, &text, EditKind::Typing);
                            changed = true;
                        }
                        K::Tab => {
                            if self.step_snippet(buf, cursors, !shift) {
                                // The cursor moved; the text did not change.
                            } else if shift {
                                let unit = self.indent_unit();
                                self.transform_lines(buf, cursors, |l| {
                                    l.strip_prefix(unit.as_str())
                                        .or_else(|| l.strip_prefix('\t'))
                                        .unwrap_or(l)
                                        .to_string()
                                });
                                changed = true;
                            } else if cursors.has_selection()
                                && selected_text(buf, cursors).contains('\n')
                            {
                                let unit = self.indent_unit();
                                self.transform_lines(buf, cursors, |l| {
                                    if l.is_empty() {
                                        String::new()
                                    } else {
                                        format!("{unit}{l}")
                                    }
                                });
                                changed = true;
                            } else {
                                let unit = if self.tab_inserts_spaces {
                                    let (_, col) = buf.char_to_line_col(cursors.primary().head);
                                    let w = self.language.indent.max(1);
                                    " ".repeat(w - (col % w))
                                } else {
                                    "\t".into()
                                };
                                self.insert_at_cursors(buf, cursors, &unit, EditKind::Typing);
                                changed = true;
                            }
                        }
                        K::Escape => {
                            if self.find.open || self.goto_open {
                                self.find.open = false;
                                self.goto_open = false;
                            } else {
                                buf.snippet = None;
                                cursors.collapse_to_primary();
                            }
                        }
                        K::A if ctrl => cursors.set_single(Cursor {
                            head: buf.len_chars(),
                            anchor: 0,
                            goal_col: None,
                        }),
                        K::Z if ctrl && !shift => {
                            if let Some(snap) = buf.undo() {
                                cursors.restore(&snap, buf.len_chars());
                                self.highlighter.invalidate_all();
                                changed = true;
                            }
                        }
                        K::Y if ctrl => {
                            if let Some(snap) = buf.redo() {
                                cursors.restore(&snap, buf.len_chars());
                                self.highlighter.invalidate_all();
                                changed = true;
                            }
                        }
                        K::Z if ctrl && shift => {
                            if let Some(snap) = buf.redo() {
                                cursors.restore(&snap, buf.len_chars());
                                self.highlighter.invalidate_all();
                                changed = true;
                            }
                        }
                        K::D if ctrl => cursors.select_next_occurrence(buf),
                        K::F3 if alt => cursors.select_all_occurrences(buf),
                        K::K if ctrl && shift => {
                            self.delete_lines(buf, cursors);
                            changed = true;
                        }
                        K::Slash if ctrl => {
                            self.toggle_comment(buf, cursors);
                            changed = true;
                        }
                        K::F if ctrl => self.open_find(false, Some(selected_text(buf, cursors))),
                        K::H if ctrl => self.open_find(true, Some(selected_text(buf, cursors))),
                        K::G if ctrl => {
                            self.goto_open = true;
                            self.goto_text.clear();
                        }
                        K::F3 => self.find_step(buf, cursors, !shift),
                        _ => {}
                    }
                    if matches!(
                        key,
                        K::ArrowLeft
                            | K::ArrowRight
                            | K::ArrowUp
                            | K::ArrowDown
                            | K::Home
                            | K::End
                            | K::PageUp
                            | K::PageDown
                    ) {
                        buf.break_undo_group();
                        self.scroll_to_cursor = true;
                        self.blink_start = ui.input(|i| i.time);
                    }
                }
                _ => {}
            }
        }
        changed
    }

    fn move_lines(&mut self, buf: &mut Buffer, cursors: &mut Cursors, dir: i32) {
        if self.read_only {
            return;
        }
        let c = cursors.primary();
        let (ls, le) = Self::lines_of_selection(buf, &c);
        let total = buf.len_lines();
        if (dir < 0 && ls == 0) || (dir > 0 && le + 1 >= total) {
            return;
        }
        let (block_s, block_e) = (buf.line_start(ls), buf.line_start(le) + buf.line_len(le));
        let block = buf.slice(block_s, block_e);
        let (other_line, new_first_line) = if dir < 0 {
            (ls - 1, ls - 1)
        } else {
            (le + 1, ls + 1)
        };
        let other = buf.line_text(other_line);
        let (region_s, region_e) = if dir < 0 {
            (buf.line_start(other_line), block_e)
        } else {
            (
                block_s,
                buf.line_start(other_line) + buf.line_len(other_line),
            )
        };
        let new = if dir < 0 {
            format!("{block}\n{other}")
        } else {
            format!("{other}\n{block}")
        };
        let before = cursors.snapshot();
        let old = buf.slice(region_s, region_e);
        buf.apply(
            vec![Edit {
                pos: region_s,
                removed: old,
                inserted: new,
            }],
            EditKind::Other,
            before,
            vec![],
        );
        let head_off = c.head - block_s;
        let anchor_off = c.anchor - block_s;
        let new_block_start = buf.line_start(new_first_line);
        cursors.set_single(Cursor {
            head: new_block_start + head_off,
            anchor: new_block_start + anchor_off,
            goal_col: None,
        });
        self.highlighter.invalidate_from(ls.min(other_line));
        self.last_version = buf.version();
    }

    fn duplicate_lines(&mut self, buf: &mut Buffer, cursors: &mut Cursors) {
        if self.read_only {
            return;
        }
        let c = cursors.primary();
        let (ls, le) = Self::lines_of_selection(buf, &c);
        let s = buf.line_start(ls);
        let e = buf.line_start(le) + buf.line_len(le);
        let block = buf.slice(s, e);
        let before = cursors.snapshot();
        buf.apply(
            vec![Edit {
                pos: e,
                removed: String::new(),
                inserted: format!("\n{block}"),
            }],
            EditKind::Other,
            before,
            vec![],
        );
        let shift = block.chars().count() + 1;
        cursors.set_single(Cursor {
            head: c.head + shift,
            anchor: c.anchor + shift,
            goal_col: None,
        });
        self.highlighter.invalidate_from(ls);
        self.last_version = buf.version();
    }

    fn delete_lines(&mut self, buf: &mut Buffer, cursors: &mut Cursors) {
        if self.read_only {
            return;
        }
        let c = cursors.primary();
        let (ls, le) = Self::lines_of_selection(buf, &c);
        let s = buf.line_start(ls);
        let e = if le + 1 < buf.len_lines() {
            buf.line_start(le + 1)
        } else {
            buf.len_chars()
        };
        let s = if e == buf.len_chars() && s > 0 {
            s - 1
        } else {
            s
        };
        let before = cursors.snapshot();
        let removed = buf.slice(s, e);
        buf.apply(
            vec![Edit {
                pos: s,
                removed,
                inserted: String::new(),
            }],
            EditKind::Other,
            before,
            vec![(s, s)],
        );
        cursors.set_single(Cursor::at(s.min(buf.len_chars())));
        self.highlighter.invalidate_from(ls.saturating_sub(1));
        self.last_version = buf.version();
    }

    // ---- find / replace / go to ---------------------------------------------

    fn recompute_matches(&mut self, buf: &Buffer) {
        let key = (
            self.find.query.clone(),
            self.find.regex,
            self.find.case_sensitive,
            self.find.whole_word,
            buf.version(),
        );
        if key == self.find.last_key {
            return;
        }
        self.find.last_key = key;
        self.find.matches.clear();
        if self.find.query.is_empty() {
            return;
        }
        let text = buf.text();
        let pattern = if self.find.regex {
            self.find.query.clone()
        } else {
            regex::escape(&self.find.query)
        };
        let pattern = if self.find.whole_word {
            format!(r"\b(?:{pattern})\b")
        } else {
            pattern
        };
        let pattern = if self.find.case_sensitive {
            pattern
        } else {
            format!("(?i){pattern}")
        };
        let Ok(re) = regex::Regex::new(&pattern) else {
            return;
        };
        // Each place is counted on from the one before. Counted from the
        // start of the text every time, matches spread through a large
        // text cost their number times its size: 15 s for 9,797 of them
        // in 16 MB (BUG-0130).
        let (mut at_byte, mut at_char) = (0usize, 0usize);
        let mut place = |byte: usize| {
            at_char += text[at_byte..byte].chars().count();
            at_byte = byte;
            at_char
        };
        for m in re.find_iter(&text).take(20_000) {
            if m.start() == m.end() {
                continue;
            }
            let start = place(m.start());
            self.find.matches.push((start, place(m.end())));
        }
        if self.find.current >= self.find.matches.len() {
            self.find.current = 0;
        }
    }

    fn find_step(&mut self, buf: &Buffer, cursors: &mut Cursors, forward: bool) {
        self.recompute_matches(buf);
        if self.find.matches.is_empty() {
            return;
        }
        let head = cursors.primary().head;
        let n = self.find.matches.len();
        let idx = if forward {
            self.find
                .matches
                .iter()
                .position(|(s, _)| *s >= head.max(cursors.primary().range().1))
                .unwrap_or(0)
        } else {
            self.find
                .matches
                .iter()
                .rposition(|(s, _)| *s < cursors.primary().range().0)
                .unwrap_or(n - 1)
        };
        self.find.current = idx;
        let (s, e) = self.find.matches[idx];
        cursors.set_single(Cursor {
            head: e,
            anchor: s,
            goal_col: None,
        });
        self.scroll_to_cursor = true;
    }

    fn find_bar(
        &mut self,
        ui: &mut egui::Ui,
        buf: &mut Buffer,
        cursors: &mut Cursors,
        theme: &EditorTheme,
        resp: &mut EditorResponse,
    ) {
        if !self.find.open {
            return;
        }
        self.recompute_matches(buf);
        let mut step: Option<bool> = None;
        let mut replace_one = false;
        let mut replace_all = false;
        egui::Frame::new()
            .fill(theme.gutter_bg)
            .inner_margin(egui::Margin::symmetric(8, 6))
            .show(ui, |ui| {
                hs_ui::form::centred_row(ui, |ui| {
                    let r = ui.add(
                        hs_ui::form::line_edit(&mut self.find.query)
                            .desired_width(220.0)
                            .hint_text(self.labels.find.clone()),
                    );
                    if self.find.focus_query {
                        r.request_focus();
                        self.find.focus_query = false;
                    }
                    if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        step = Some(!ui.input(|i| i.modifiers.shift));
                        r.request_focus();
                    }
                    // Framed buttons, not `toggle_value`: a frameless
                    // toggle is invisible until the pointer touches it and
                    // then sprouts a box around the text, which reads as
                    // the control growing. A button that is always a
                    // button only changes its highlight (CR-0026).
                    // Labelled, not glyphs alone: "Aa" and ".*" say
                    // nothing to someone who has not met them before
                    // (owner's report, CR-0027).
                    for (on, label) in [
                        (&mut self.find.case_sensitive, &self.labels.match_case),
                        (&mut self.find.whole_word, &self.labels.whole_word),
                        (&mut self.find.regex, &self.labels.regex),
                    ] {
                        hs_ui::form::toggle_button(ui, on, label);
                    }
                    let n = self.find.matches.len();
                    let label = if n == 0 {
                        self.labels.no_results.clone()
                    } else {
                        self.labels.position_text((self.find.current + 1).min(n), n)
                    };
                    ui.label(egui::RichText::new(label).weak());
                    if ui
                        .button(format!("{} {}", ph::CARET_UP, self.labels.previous))
                        .tip("Shift+F3")
                        .clicked()
                    {
                        step = Some(false);
                    }
                    if ui
                        .button(format!("{} {}", ph::CARET_DOWN, self.labels.next))
                        .tip("F3")
                        .clicked()
                    {
                        step = Some(true);
                    }
                    if ui.button(self.labels.close.clone()).clicked() {
                        self.find.open = false;
                    }
                });
                if self.find.replace_open && !self.read_only {
                    hs_ui::form::centred_row(ui, |ui| {
                        ui.add(
                            hs_ui::form::line_edit(&mut self.find.replacement)
                                .desired_width(220.0)
                                .hint_text(self.labels.replace.clone()),
                        );
                        if ui.button(self.labels.replace.clone()).clicked() {
                            replace_one = true;
                        }
                        if ui.button(self.labels.replace_all.clone()).clicked() {
                            replace_all = true;
                        }
                    });
                }
            });
        if let Some(forward) = step {
            self.find_step(buf, cursors, forward);
        }
        if replace_one && !self.find.matches.is_empty() {
            let (s, e) = self.find.matches[self.find.current.min(self.find.matches.len() - 1)];
            cursors.set_single(Cursor {
                head: e,
                anchor: s,
                goal_col: None,
            });
            let rep = self.find.replacement.clone();
            self.insert_at_cursors(buf, cursors, &rep, EditKind::Other);
            resp.changed = true;
            self.find_step(buf, cursors, true);
        }
        if replace_all && !self.find.matches.is_empty() {
            let out = replace_matches(&buf.text(), &self.find.matches, &self.find.replacement);
            self.replace_all_text(buf, cursors, &out);
            resp.changed = true;
        }
    }

    fn goto_bar(
        &mut self,
        ui: &mut egui::Ui,
        buf: &Buffer,
        cursors: &mut Cursors,
        theme: &EditorTheme,
    ) {
        if !self.goto_open {
            return;
        }
        // The same frame as the find bar: without it the label sits flush
        // against the pane's left edge (BUG-0037).
        egui::Frame::new()
            .fill(theme.gutter_bg)
            .inner_margin(egui::Margin::symmetric(8, 6))
            .show(ui, |ui| {
                hs_ui::form::centred_row(ui, |ui| {
                    ui.label("Go to Line");
                    let r = ui.add(hs_ui::form::line_edit(&mut self.goto_text).desired_width(80.0));
                    if self.goto_text.is_empty() {
                        r.request_focus();
                    }
                    if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        let mut parts = self.goto_text.split(':');
                        let line: usize = parts
                            .next()
                            .and_then(|p| p.trim().parse().ok())
                            .unwrap_or(1);
                        let col: usize = parts
                            .next()
                            .and_then(|p| p.trim().parse().ok())
                            .unwrap_or(1);
                        let pos =
                            buf.line_col_to_char(line.saturating_sub(1), col.saturating_sub(1));
                        cursors.set_single(Cursor::at(pos));
                        self.goto_open = false;
                        self.scroll_to_cursor = true;
                    }
                    if ui.small_button("✕").clicked() {
                        self.goto_open = false;
                    }
                });
            });
    }
}

/// A wavy underline from `x0` to `x1` with its baseline at `base`.
fn wave(painter: &egui::Painter, x0: f32, x1: f32, base: f32, colour: Color32) {
    let mut pts = Vec::new();
    let mut x = x0;
    let mut up = false;
    while x < x1 {
        pts.push(Pos2::new(x, if up { base - 2.0 } else { base }));
        x += 2.0;
        up = !up;
    }
    pts.push(Pos2::new(x1, base));
    painter.add(egui::Shape::line(pts, egui::Stroke::new(1.2, colour)));
}

/// Selected text across cursors, joined with newlines.
pub fn selected_text(buf: &Buffer, cursors: &Cursors) -> String {
    let mut parts: Vec<String> = cursors
        .list
        .iter()
        .filter(|c| c.has_selection())
        .map(|c| {
            let (s, e) = c.range();
            buf.slice(s, e)
        })
        .collect();
    if parts.is_empty() {
        return String::new();
    }
    if parts.len() == 1 {
        return parts.remove(0);
    }
    parts.join("\n")
}

/// `text` with each of `matches` (places in characters, in order) replaced.
fn replace_matches(text: &str, matches: &[(usize, usize)], replacement: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last = 0usize;
    // Each place is found on from the one before, in one walk of the
    // text: found from its start every time, 10,000 matches in 8 MB took
    // 66 s (BUG-0130).
    let (mut at_byte, mut at_char) = (0usize, 0usize);
    let mut byte_of = |ch: usize| {
        at_byte += char_to_byte(&text[at_byte..], ch.saturating_sub(at_char));
        at_char = at_char.max(ch);
        at_byte
    };
    for &(s, e) in matches {
        let bs = byte_of(s);
        let be = byte_of(e);
        out.push_str(&text[last..bs]);
        out.push_str(replacement);
        last = be;
    }
    out.push_str(&text[last..]);
    out
}

/// The lines among `lines` that a range which can fold begins on.
fn fold_starts(colours: &mut dyn Colours, buf: &Buffer, lines: Range<usize>) -> Vec<usize> {
    match colours.folds(buf, &lines) {
        Some(ranges) => ranges
            .into_iter()
            .map(|r| r.0)
            .filter(|l| lines.contains(l))
            .collect(),
        None => lines
            .filter(|&l| fold::indent_begins(buf.rope(), l))
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::languages;

    fn view() -> EditorView {
        EditorView::new(egui::Id::new("t"), languages::detect("a.rs"), true, 13.0)
    }

    /// Nothing else would wake an idle window when its file is parsed.
    #[test]
    fn a_file_is_drawn_again_once_it_is_parsed() {
        let mut v = view();
        let mut cursors = Cursors::default();
        let ctx = egui::Context::default();
        hs_ui::icons::install_fonts(&ctx);
        let mut frame = |v: &mut EditorView, buf: &mut Buffer| {
            let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
                v.show(ui, buf, &mut cursors, &EditorTheme::dark());
            });
        };
        let (send, asked) = std::sync::mpsc::channel();
        ctx.set_request_repaint_callback(move |_| {
            let _ = send.send(());
        });
        let mut buf = Buffer::from_text(&"fn f() {}\n".repeat(200_000));
        // The fonts and the scroll area ask for a few frames of their own.
        loop {
            frame(&mut v, &mut buf);
            if asked.try_iter().count() == 0 {
                break;
            }
        }
        assert!(
            v.highlighter.spans(&buf, 0).is_empty(),
            "still being parsed"
        );
        let limit = std::time::Duration::from_secs(60);
        asked.recv_timeout(limit).expect("no repaint was asked for");
        assert!(!v.highlighter.spans(&buf, 0).is_empty());
    }

    #[test]
    fn a_snippet_is_filled_in_stop_by_stop() {
        let mut v = view();
        let mut buf = Buffer::from_text("use a;\n    fo");
        let mut cursors = Cursors::single(13);
        // With an edit that comes with it, above.
        let edits = vec![(6, 6, "\nuse b;".to_string())];
        let body = "for ${1:i} in $2 {\n\tf($1);\n}$0";
        v.insert_snippet(&mut buf, &mut cursors, edits, (11, 13), body);
        let text = "use a;\nuse b;\n    for i in  {\n        f(i);\n    }";
        assert_eq!(buf.text(), text);
        assert_eq!(cursors.snapshot(), vec![(23, 22), (41, 40)]);
        v.insert_at_cursors(&mut buf, &mut cursors, "row", EditKind::Typing);
        assert!(v.step_snippet(&mut buf, &mut cursors, true));
        assert_eq!(cursors.snapshot(), vec![(29, 29)]);
        v.insert_at_cursors(&mut buf, &mut cursors, "rows", EditKind::Typing);
        // Back to the first, and on to the end from there.
        assert!(v.step_snippet(&mut buf, &mut cursors, false));
        assert_eq!(cursors.snapshot(), vec![(25, 22), (49, 46)]);
        assert!(v.step_snippet(&mut buf, &mut cursors, true));
        assert!(v.step_snippet(&mut buf, &mut cursors, true));
        let end = buf.len_chars();
        assert_eq!(cursors.snapshot(), vec![(end, end)]);
        assert_eq!(
            buf.text(),
            "use a;\nuse b;\n    for row in rows {\n        f(row);\n    }"
        );
        assert!(!v.step_snippet(&mut buf, &mut cursors, true), "it is over");
    }

    #[test]
    fn a_snippet_ends_with_an_edit_or_a_tab_outside_it() {
        let start = |v: &mut EditorView, buf: &mut Buffer, cursors: &mut Cursors| {
            v.insert_snippet(buf, cursors, Vec::new(), (3, 3), "f($1, $2)");
            assert!(buf.snippet.is_some());
        };
        let mut v = view();
        let mut buf = Buffer::from_text("a\n\n\nb");
        let mut cursors = Cursors::single(3);
        start(&mut v, &mut buf, &mut cursors);
        cursors.set_single(Cursor::at(0));
        assert!(!v.step_snippet(&mut buf, &mut cursors, true));
        assert!(buf.snippet.is_none());

        let mut buf = Buffer::from_text("a\n\n\nb");
        let mut cursors = Cursors::single(3);
        start(&mut v, &mut buf, &mut cursors);
        cursors.set_single(Cursor::at(0));
        v.insert_at_cursors(&mut buf, &mut cursors, "x", EditKind::Typing);
        assert!(buf.snippet.is_none());

        // Undone, there is nothing to go through.
        let mut buf = Buffer::from_text("a\n\n\nb");
        let mut cursors = Cursors::single(3);
        start(&mut v, &mut buf, &mut cursors);
        buf.undo();
        assert_eq!(buf.text(), "a\n\n\nb");
        assert!(buf.snippet.is_none());
    }

    /// `println!("{}", ${1:x})`, and `len()$0` chosen for its x.
    #[test]
    fn a_snippet_without_stops_leaves_the_one_it_is_put_in() {
        let mut v = view();
        let mut buf = Buffer::from_text("");
        let mut cursors = Cursors::single(0);
        v.insert_snippet(&mut buf, &mut cursors, Vec::new(), (0, 0), "p(${1:x}, $2)");
        v.insert_snippet(&mut buf, &mut cursors, Vec::new(), (2, 3), "len()$0");
        assert_eq!(buf.text(), "p(len(), )");
        assert!(v.step_snippet(&mut buf, &mut cursors, true));
        assert_eq!(cursors.snapshot(), vec![(9, 9)]);
    }

    #[test]
    fn multi_cursor_insert_and_delete_keep_positions_consistent() {
        let mut buf = Buffer::from_text("ab\ncd\nef");
        let mut cursors = Cursors {
            list: vec![Cursor::at(0), Cursor::at(3), Cursor::at(6)],
        };
        let mut v = view();
        v.insert_at_cursors(&mut buf, &mut cursors, "X", EditKind::Typing);
        assert_eq!(buf.text(), "Xab\nXcd\nXef");
        assert_eq!(cursors.snapshot(), vec![(1, 1), (5, 5), (9, 9)]);
        v.delete_at_cursors(&mut buf, &mut cursors, false, false);
        assert_eq!(buf.text(), "ab\ncd\nef");
        assert_eq!(cursors.snapshot(), vec![(0, 0), (3, 3), (6, 6)]);
    }

    #[test]
    fn comment_toggle_and_line_moves() {
        let mut buf = Buffer::from_text("a\n    b\nc");
        let mut cursors = Cursors::single(0);
        let mut v = view();
        cursors.set_single(Cursor {
            head: buf.len_chars(),
            anchor: 0,
            goal_col: None,
        });
        v.toggle_comment(&mut buf, &mut cursors);
        assert_eq!(buf.text(), "// a\n    // b\n// c");
        v.toggle_comment(&mut buf, &mut cursors);
        assert_eq!(buf.text(), "a\n    b\nc");
        cursors.set_single(Cursor::at(0));
        v.move_lines(&mut buf, &mut cursors, 1);
        assert_eq!(buf.text(), "    b\na\nc");
        assert_eq!(buf.char_to_line_col(cursors.primary().head).0, 1);
        v.duplicate_lines(&mut buf, &mut cursors);
        assert_eq!(buf.text(), "    b\na\na\nc");
        v.delete_lines(&mut buf, &mut cursors);
        assert_eq!(buf.text(), "    b\na\nc");
    }

    #[test]
    fn find_matches_and_replace_all() {
        let mut buf = Buffer::from_text("foo Foo foobar");
        let mut cursors = Cursors::single(0);
        let mut v = view();
        v.find.open = true;
        v.find.query = "foo".into();
        v.recompute_matches(&buf);
        assert_eq!(v.find.matches.len(), 3);
        v.find.case_sensitive = true;
        v.recompute_matches(&buf);
        assert_eq!(v.find.matches.len(), 2);
        v.find.whole_word = true;
        v.recompute_matches(&buf);
        assert_eq!(v.find.matches, vec![(0, 3)]);
        v.find.whole_word = false;
        v.find.case_sensitive = false;
        v.find.replacement = "x".into();
        v.recompute_matches(&buf);
        let text = buf.text();
        let mut out = String::new();
        let mut last = 0;
        for &(s, e) in &v.find.matches {
            out.push_str(&text[char_to_byte(&text, last)..char_to_byte(&text, s)]);
            out.push_str(&v.find.replacement);
            last = e;
        }
        out.push_str(&text[char_to_byte(&text, last)..]);
        v.replace_all_text(&mut buf, &mut cursors, &out);
        assert_eq!(buf.text(), "x x xbar");
        assert!(buf.undo().is_some());
        assert_eq!(buf.text(), "foo Foo foobar");
    }

    /// BUG-0130: each match's place was counted from the start of the
    /// text, so matches spread through a large one cost their number times
    /// its size - 15 s for 9,797 of them in 16 MB. One walk of the text
    /// places them all, and Replace All cuts the text the same way.
    #[test]
    fn matches_spread_through_a_large_text_are_placed_in_one_walk() {
        // 8 MB on one line, a match in each of 10,000 records, and
        // characters of two bytes so a place is not a byte offset.
        let filler = "lorem ipsum dolor sit amet ".repeat(29);
        let text: String = (0..10_000)
            .map(|i| format!(r#"{{"id":{i},"sku":"A-{i}","né":"{filler}"}},"#))
            .collect();
        assert!(text.len() > 8_000_000);
        let buf = Buffer::from_text(&text);
        let mut v = view();
        v.find.open = true;
        v.find.query = "sku".into();
        let started = std::time::Instant::now();
        v.recompute_matches(&buf);
        let took = started.elapsed();
        assert_eq!(v.find.matches.len(), 10_000);
        assert!(
            v.find
                .matches
                .iter()
                .all(|&(s, e)| buf.slice(s, e) == "sku"),
            "every match is placed on its word"
        );
        assert!(took.as_millis() < 1_000, "the search took {took:?}");

        let started = std::time::Instant::now();
        let out = replace_matches(&text, &v.find.matches, "SKU");
        let took = started.elapsed();
        assert!(out == text.replace("sku", "SKU"), "every match is replaced");
        assert!(took.as_millis() < 1_000, "Replace All took {took:?}");
    }

    #[test]
    fn edits_at_selections_and_carets_together_land_in_place() {
        // Carets at 0, in "three" and at the end; "two" selected twice, the
        // first from its end back to its start.
        let mut buf = Buffer::from_text("one two three two one");
        let sel = |anchor: usize, head: usize| Cursor {
            head,
            anchor,
            goal_col: None,
        };
        let mut cursors = Cursors {
            list: vec![
                Cursor::at(0),
                sel(7, 4),
                Cursor::at(10),
                sel(14, 17),
                Cursor::at(21),
            ],
        };
        let mut v = view();
        v.insert_at_cursors(&mut buf, &mut cursors, "ab", EditKind::Typing);
        assert_eq!(buf.text(), "abone ab thabree ab oneab");
        assert_eq!(
            cursors.snapshot(),
            vec![(2, 2), (8, 8), (13, 13), (19, 19), (25, 25)]
        );

        // Backspace: nothing before the first caret, one character before
        // the next two, and the selection whole.
        let mut buf = Buffer::from_text("one two three");
        let mut cursors = Cursors {
            list: vec![Cursor::at(0), Cursor::at(3), Cursor::at(5), sel(8, 13)],
        };
        v.delete_at_cursors(&mut buf, &mut cursors, false, false);
        assert_eq!(buf.text(), "on wo ");
        assert_eq!(cursors.snapshot(), vec![(0, 0), (2, 2), (3, 3), (6, 6)]);

        // Delete: nothing after the last caret.
        let mut buf = Buffer::from_text("one two");
        let mut cursors = Cursors {
            list: vec![Cursor::at(0), Cursor::at(4), Cursor::at(7)],
        };
        v.delete_at_cursors(&mut buf, &mut cursors, true, false);
        assert_eq!(buf.text(), "ne wo");
        assert_eq!(cursors.snapshot(), vec![(0, 0), (3, 3), (5, 5)]);
    }

    /// BUG-0133: word deletions that reached each other were made one
    /// after the other, so Ctrl+Delete took a character after both and
    /// Ctrl+Backspace a further word before both. What goes is now the
    /// union of what each cursor asked for.
    #[test]
    fn word_deletions_that_reach_each_other_take_only_what_was_asked() {
        let sel = |anchor: usize, head: usize| Cursor {
            head,
            anchor,
            goal_col: None,
        };
        let mut v = view();
        // (text, cursors, forward, by word, text after, cursors after)
        type Case = (
            &'static str,
            Vec<Cursor>,
            bool,
            bool,
            &'static str,
            Vec<(usize, usize)>,
        );
        let at = Cursor::at;
        let cases: Vec<Case> = vec![
            // Ctrl+Delete in "abc": the first caret asks for "bc ", the
            // second for the space alone.
            (
                "abc def",
                vec![at(1), at(3)],
                true,
                true,
                "adef",
                vec![(1, 1)],
            ),
            // Three carets in one word ask for the same end.
            (
                "abcdef gh",
                vec![at(1), at(2), at(4)],
                true,
                true,
                "agh",
                vec![(1, 1)],
            ),
            // Ctrl+Backspace in "abcdef": both carets ask back to the
            // word's start, and "x " is nobody's.
            (
                "x abcdef",
                vec![at(4), at(7)],
                false,
                true,
                "x f",
                vec![(2, 2)],
            ),
            // A selection inside a caret's word goes with the word, made
            // forwards or backwards.
            (
                "abcdef",
                vec![sel(1, 2), at(4)],
                false,
                true,
                "ef",
                vec![(0, 0)],
            ),
            (
                "x abcdef",
                vec![sel(5, 3), at(7)],
                false,
                true,
                "x f",
                vec![(2, 2)],
            ),
            // A word that reaches back over two selections takes both.
            (
                "abcdef",
                vec![sel(1, 2), sel(3, 4), at(6)],
                false,
                true,
                "",
                vec![(0, 0)],
            ),
            // Over a line end: the line end is one caret's, the word
            // after it the other's, and the two only touch.
            (
                "ab\ncd",
                vec![at(3), at(5)],
                false,
                true,
                "ab",
                vec![(2, 2)],
            ),
            ("ab\ncd", vec![at(2), at(3)], true, true, "ab", vec![(2, 2)]),
            // Words that do not reach each other go as before.
            (
                "one two three",
                vec![at(0), at(8)],
                true,
                true,
                "two ",
                vec![(0, 0), (4, 4)],
            ),
            (
                "one two three",
                vec![at(3), at(13)],
                false,
                true,
                " two ",
                vec![(0, 0), (5, 5)],
            ),
            // Backspace at carets side by side: a character each.
            ("abc", vec![at(1), at(2)], false, false, "c", vec![(0, 0)]),
            // Backspace at a caret on the end of a selection takes the
            // selection and nothing before it ...
            (
                "one two",
                vec![sel(0, 3), at(3)],
                false,
                false,
                " two",
                vec![(0, 0)],
            ),
            // ... and when the selection is that one character, the
            // character before it stays.
            (
                "abcd",
                vec![sel(2, 3), at(3)],
                false,
                false,
                "abd",
                vec![(2, 2)],
            ),
        ];
        for (text, list, forward, word, after, placed) in cases {
            let mut buf = Buffer::from_text(text);
            let mut cursors = Cursors { list };
            let before = cursors.snapshot();
            v.delete_at_cursors(&mut buf, &mut cursors, forward, word);
            assert_eq!(buf.text(), after, "{text:?} from {before:?}");
            assert_eq!(cursors.snapshot(), placed, "{text:?} from {before:?}");
            assert_eq!(buf.undo(), Some(before), "Undo of {text:?}");
            assert_eq!(buf.text(), text, "Undo restores {text:?}");
            assert!(buf.redo().is_some(), "Redo of {text:?}");
            assert_eq!(buf.text(), after, "Redo repeats {text:?}");
        }
    }

    /// BUG-0132: typing or deleting at many cursors moved every other
    /// cursor for each one, so a key cost the square of their number -
    /// 209 ms at 10,000. Each cursor is now moved once.
    #[test]
    fn typing_and_deleting_at_many_cursors_move_each_cursor_once() {
        // "bb" selected on each of 40,000 lines.
        let lines = 40_000;
        let mut buf = Buffer::from_text(&"aa bb cc\n".repeat(lines));
        let mut cursors = Cursors {
            list: (0..lines)
                .map(|i| Cursor {
                    head: i * 9 + 5,
                    anchor: i * 9 + 3,
                    goal_col: None,
                })
                .collect(),
        };
        let mut v = view();

        let started = std::time::Instant::now();
        v.insert_at_cursors(&mut buf, &mut cursors, "xyz", EditKind::Typing);
        let typed = started.elapsed();
        assert!(
            buf.text() == "aa xyz cc\n".repeat(lines),
            "typed on every line"
        );
        assert_eq!(cursors.list.len(), lines);
        assert!(
            cursors
                .list
                .iter()
                .enumerate()
                .all(|(i, c)| (c.head, c.anchor) == (i * 10 + 6, i * 10 + 6)),
            "every cursor is after what it typed"
        );

        let started = std::time::Instant::now();
        v.delete_at_cursors(&mut buf, &mut cursors, false, false);
        let deleted = started.elapsed();
        assert!(
            buf.text() == "aa xy cc\n".repeat(lines),
            "deleted on every line"
        );
        assert_eq!(cursors.list.len(), lines);
        assert!(
            cursors
                .list
                .iter()
                .enumerate()
                .all(|(i, c)| (c.head, c.anchor) == (i * 9 + 5, i * 9 + 5)),
            "every cursor is where it deleted"
        );

        assert!(typed.as_millis() < 1_000, "typing took {typed:?}");
        assert!(deleted.as_millis() < 1_000, "deleting took {deleted:?}");
    }
}
