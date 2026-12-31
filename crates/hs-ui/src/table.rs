//! DataTable v1 (docs/04 §6): virtualised rows, resizable columns, click-to-sort,
//! inline filter, cell/row copy. Later milestones add multi-sort, cell viewers
//! and export.

use egui_extras::{Column, TableBuilder};

use crate::theme::Theme;

/// How narrow a column may be dragged, and the floor used when adding
/// the declared widths up.
const MIN_COLUMN: f32 = 40.0;

/// One data row's height. Every table in the app uses this, so a row is
/// the same to read and the same to hit wherever it is drawn (CR-0028);
/// shorter when the window's rows are Compact (FEAT-0260).
pub fn row_height() -> f32 {
    crate::density::pick(26.0, 22.0)
}

/// The header row's height: taller than a data row, which is part of
/// what says it is a header, with air above and below the text (CR-0046).
pub fn header_height() -> f32 {
    crate::density::pick(34.0, 30.0)
}

/// Header text, larger than a cell's and always bold (CR-0046).
pub const HEADER_TEXT: f32 = 14.5;

/// How far a header's title sits in from its column's left edge, and a
/// left-aligned cell's text with it, so the two start at the same x in
/// every table.
pub const HEADER_INDENT: f32 = 8.0;

/// Every cell lays its content out from the left, centred on the row's
/// height, so text sits in the middle of its row in every table (CR-0046).
pub fn cell_layout() -> egui::Layout {
    egui::Layout::left_to_right(egui::Align::Center)
}

#[derive(Debug, Clone, PartialEq)]
pub struct ColumnSpec {
    pub name: String,
    pub width: f32,
    pub numeric: bool,
}

impl ColumnSpec {
    pub fn new(name: impl Into<String>, width: f32) -> Self {
        Self {
            name: name.into(),
            width,
            numeric: false,
        }
    }
    pub fn numeric(mut self) -> Self {
        self.numeric = true;
        self
    }
}

#[derive(Debug, Default, Clone)]
pub struct TableState {
    pub sort: Option<(usize, bool)>, // column, ascending
    pub filter: String,
    pub selected: Option<usize>, // row index in the original data
    /// Rows can be dragged to another tool; set by the owner of the table.
    pub draggable: bool,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct TableResponse {
    pub clicked: Option<usize>,
    pub double_clicked: Option<usize>,
    /// Text copied to the clipboard this frame (row as TSV).
    pub copied: Option<String>,
    /// Right-clicked row, for a caller that draws its own menu
    /// (`built_in_menu: false`).
    pub secondary: Option<usize>,
    /// The row a drag started on, when `TableState::draggable`.
    pub dragged: Option<usize>,
}

/// A numeric column's cell as a number, even when the cell is written
/// with its currency and thousands separators ($1,234.57, 1,234): the
/// column then sorts as numbers while it reads as the product formats it.
/// A percentage keeps the value it shows, so the order matches the text.
pub fn numeric_cell(text: &str) -> f64 {
    let t = text.trim();
    let negative = (t.starts_with('(') && t.ends_with(')')) || t.starts_with('-');
    let digits: String = t
        .chars()
        .filter(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    match digits.parse::<f64>() {
        Ok(v) if negative => -v,
        Ok(v) => v,
        Err(_) => f64::NAN,
    }
}

/// What draws a caller's items in a row's right-click menu
/// ([`DataTable::show_with_menu`]): given the menu's `Ui` and the row, as
/// an index into `rows`.
pub type RowMenu<'a> = &'a mut dyn FnMut(&mut egui::Ui, usize);

pub struct DataTable<'a> {
    pub theme: &'a Theme,
    pub columns: &'a [ColumnSpec],
    pub rows: &'a [Vec<String>],
    pub row_height: f32,
    pub show_filter: bool,
    /// Context-menu label for copying a row (Title Case, from the locale).
    pub copy_row_label: &'a str,
    /// Draw the built-in Copy Row menu. Set false when the caller has a
    /// menu of its own to show for `TableResponse::secondary`.
    pub built_in_menu: bool,
    /// An icon for the first column of each row, in `rows` order. A file
    /// listing reads far faster with its file-type icons than without.
    pub row_icons: Option<&'a [egui::ImageSource<'static>]>,
    /// One sentence-case line drawn under the header when there are no
    /// rows, so an empty table says so (CR-0061). `None` for a caller
    /// that shows its empty state elsewhere.
    pub empty_hint: Option<&'a str>,
}

impl DataTable<'_> {
    /// Row indices in display order after filter and sort.
    pub fn order(&self, state: &TableState) -> Vec<usize> {
        let needle = state.filter.to_lowercase();
        let mut idx: Vec<usize> = (0..self.rows.len())
            .filter(|&i| {
                needle.is_empty()
                    || self.rows[i]
                        .iter()
                        .any(|c| c.to_lowercase().contains(&needle))
            })
            .collect();
        if let Some((col, asc)) = state.sort {
            let numeric = self.columns.get(col).is_some_and(|c| c.numeric);
            idx.sort_by(|&a, &b| {
                let (x, y) = (self.rows[a].get(col), self.rows[b].get(col));
                let ord = if numeric {
                    let px = x.map(|s| numeric_cell(s)).unwrap_or(f64::NAN);
                    let py = y.map(|s| numeric_cell(s)).unwrap_or(f64::NAN);
                    px.partial_cmp(&py).unwrap_or(std::cmp::Ordering::Equal)
                } else {
                    x.cmp(&y)
                };
                if asc { ord } else { ord.reverse() }
            });
        }
        idx
    }

    /// What the data columns add up to, with the spacing between them.
    /// Never narrower than the pane: a table with two columns in a wide
    /// pane should fill it rather than huddle on the left, which is what
    /// the trailing remainder column is for.
    ///
    /// A column the user has dragged wider is not tracked here -
    /// `egui_extras` keeps that in its own state - so the scroll range
    /// follows the declared widths. `tool-db::grid` reads the real widths
    /// back through `TableBody::widths()` where that matters; this table
    /// does not need it, and guessing would be worse.
    pub fn content_width(&self, ui: &egui::Ui) -> f32 {
        let spacing = ui.spacing().item_spacing.x;
        let natural: f32 = self
            .columns
            .iter()
            .map(|c| c.width.max(MIN_COLUMN) + spacing)
            .sum();
        natural.max(ui.available_width())
    }

    pub fn show(&self, ui: &mut egui::Ui, state: &mut TableState) -> TableResponse {
        self.show_coloured(ui, state, &|_, _| None)
    }

    /// [`DataTable::show`] where `cell_colour(row, column)` may give one
    /// cell's text its own colour - a slow command's duration in the
    /// log-level colours (owner, 2026-11-07). `row` indexes `rows`.
    pub fn show_coloured(
        &self,
        ui: &mut egui::Ui,
        state: &mut TableState,
        cell_colour: &dyn Fn(usize, usize) -> Option<egui::Color32>,
    ) -> TableResponse {
        self.show_rows(ui, state, cell_colour, None, None)
    }

    /// [`DataTable::show`] for a list that selects several rows: a row
    /// `marked(row)` says is selected is drawn so, beside `state.selected`
    /// (the row last clicked). `row` indexes `rows`; what a click does to
    /// the set is the caller's (Ctrl and Shift read from the response's
    /// frame).
    pub fn show_marked(
        &self,
        ui: &mut egui::Ui,
        state: &mut TableState,
        marked: &dyn Fn(usize) -> bool,
    ) -> TableResponse {
        self.show_rows(ui, state, &|_, _| None, None, Some(marked))
    }

    /// [`DataTable::show_coloured`] with the caller's items in each row's
    /// right-click menu, in place of the built-in Copy Row: `row_menu`
    /// draws them for the row it is given (an index into `rows`) inside
    /// the row's own `context_menu`, so the menu opens, closes and takes
    /// the keyboard as every other menu does.
    pub fn show_with_menu(
        &self,
        ui: &mut egui::Ui,
        state: &mut TableState,
        cell_colour: &dyn Fn(usize, usize) -> Option<egui::Color32>,
        row_menu: RowMenu<'_>,
    ) -> TableResponse {
        self.show_rows(ui, state, cell_colour, Some(row_menu), None)
    }

    fn show_rows(
        &self,
        ui: &mut egui::Ui,
        state: &mut TableState,
        cell_colour: &dyn Fn(usize, usize) -> Option<egui::Color32>,
        mut row_menu: Option<RowMenu<'_>>,
        marked: Option<&dyn Fn(usize) -> bool>,
    ) -> TableResponse {
        let mut resp = TableResponse::default();
        // No columns is no table: a header band with no titles reads as a
        // bug (NoSQL with no documents, 2026-11-07). The caller's empty
        // state says why.
        if self.columns.is_empty() {
            return resp;
        }
        if self.show_filter {
            crate::form::centred_row(ui, |ui| {
                ui.label(crate::icons::SEARCH);
                ui.add(
                    crate::form::line_edit(&mut state.filter)
                        .desired_width(220.0)
                        .hint_text("filter"),
                );
                if !state.filter.is_empty() && ui.small_button(crate::icons::TAB_CLOSE).clicked() {
                    state.filter.clear();
                }
                ui.colored_label(
                    self.theme.text_muted,
                    format!("{} / {}", self.order(state).len(), self.rows.len()),
                );
            });
            // Air between the filter and the header band, in every
            // activity's table at once (CR-0031).
            ui.add_space(crate::form::PANE_GAP);
        }
        let order = self.order(state);
        let mut new_sort = None;
        let mut copy_row = None;
        // The width the columns actually want. `TableBuilder` only ever
        // *shares out* the width it is handed, so a table asked to fit a
        // narrow pane shrinks its columns, clips them, and leaves nothing
        // to scroll to - the columns past the edge become unreachable.
        // Working the total out here, from the same numbers the columns
        // are built with, is what makes scrolling possible at all.
        let content_width = self.content_width(ui);
        // `egui_extras` paints a selected row's text in the selection
        // stroke colour - accent on the accent fill, unreadable. Each
        // cell puts the table's own text colour back (owner, 2026-11-06).
        let text_override = ui.visuals().override_text_color;
        let scroll_id = ui.next_auto_id();
        ui.skip_ahead_auto_ids(1);
        egui::ScrollArea::horizontal()
            .id_salt(scroll_id)
            .show(ui, |ui| {
                // Both bounds. The table reads `available_rect_before_wrap` to
                // share out its width, and inside a horizontal ScrollArea that is
                // unbounded, which would make a trailing remainder column
                // infinitely wide.
                ui.set_min_width(content_width);
                ui.set_max_width(content_width);
                let band = begin_header_band(ui);
                let mut builder = TableBuilder::new(ui)
                    .striped(true)
                    .resizable(true)
                    // `egui_extras` never lets a scrolling body go under
                    // 200 px, whatever room it was given, so a table in a
                    // short pane ran past it. Three rows is the least a
                    // table is worth scrolling; above that it takes what
                    // its pane has (BUG-0078).
                    .min_scrolled_height(self.row_height * 3.0)
                    .cell_layout(cell_layout())
                    .sense(if state.draggable {
                        egui::Sense::click_and_drag()
                    } else {
                        egui::Sense::click()
                    });
                for c in self.columns {
                    builder =
                        builder.column(Column::initial(c.width).at_least(MIN_COLUMN).clip(true));
                }
                // The remainder only soaks up slack when the columns do not fill
                // the pane; it is not counted in `content_width`, or the content
                // would wedge at whatever width it first had.
                builder = builder.column(Column::remainder());
                builder
                    .header(header_height(), |mut header| {
                        for (i, c) in self.columns.iter().enumerate() {
                            header.col(|ui| {
                                let arrow = match state.sort {
                                    Some((col, true)) if col == i => " ▲",
                                    Some((col, false)) if col == i => " ▼",
                                    _ => "",
                                };
                                ui.add_space(HEADER_INDENT);
                                if ui
                                    .add(
                                        egui::Label::new(
                                            egui::RichText::new(format!("{}{arrow}", c.name))
                                                .strong()
                                                .size(HEADER_TEXT),
                                        )
                                        .selectable(false)
                                        .sense(egui::Sense::click()),
                                    )
                                    .clicked()
                                {
                                    new_sort = Some(match state.sort {
                                        Some((col, true)) if col == i => Some((i, false)),
                                        Some((col, false)) if col == i => None,
                                        _ => Some((i, true)),
                                    });
                                }
                            });
                        }
                        header.col(|_| {});
                    })
                    .body(|body| {
                        body.rows(self.row_height.max(row_height()), order.len(), |mut row| {
                            let data_idx = order[row.index()];
                            let selected = state.selected == Some(data_idx)
                                || marked.is_some_and(|m| m(data_idx));
                            row.set_selected(selected);
                            for (ci, c) in self.columns.iter().enumerate() {
                                row.col(|ui| {
                                    readable_on_selection(ui, text_override);
                                    // A selected row keeps the normal text
                                    // colour on the selection fill (ui.md
                                    // "A selected row stays readable").
                                    if !selected && let Some(colour) = cell_colour(data_idx, ci) {
                                        ui.visuals_mut().override_text_color = Some(colour);
                                    }
                                    if !c.numeric {
                                        ui.add_space(HEADER_INDENT);
                                    }
                                    let text = self.rows[data_idx]
                                        .get(ci)
                                        .map(String::as_str)
                                        .unwrap_or("");
                                    if c.numeric {
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                ui.add(
                                                    egui::Label::new(
                                                        egui::RichText::new(text).monospace(),
                                                    )
                                                    .truncate()
                                                    .selectable(false),
                                                );
                                            },
                                        );
                                    } else if ci == 0
                                        && let Some(icon) =
                                            self.row_icons.and_then(|icons| icons.get(data_idx))
                                    {
                                        // The icon and the name read as one thing.
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 6.0;
                                            ui.add(
                                                egui::Image::new(icon.clone())
                                                    .fit_to_exact_size(egui::vec2(16.0, 16.0)),
                                            );
                                            ui.add(
                                                egui::Label::new(text).truncate().selectable(false),
                                            );
                                        });
                                    } else {
                                        // Not selectable: a selectable label takes the
                                        // click, so the row would not select or open.
                                        ui.add(egui::Label::new(text).truncate().selectable(false));
                                    }
                                });
                            }
                            row.col(|_| {});
                            let r = row
                                .response()
                                .on_hover_cursor(egui::CursorIcon::PointingHand);
                            if r.clicked() {
                                state.selected = Some(data_idx);
                                resp.clicked = Some(data_idx);
                            }
                            if r.double_clicked() {
                                resp.double_clicked = Some(data_idx);
                            }
                            if r.drag_started() {
                                resp.dragged = Some(data_idx);
                            }
                            if r.secondary_clicked() {
                                resp.secondary = Some(data_idx);
                            }
                            if let Some(menu) = row_menu.as_deref_mut() {
                                r.context_menu(|ui| menu(ui, data_idx));
                            } else if self.built_in_menu {
                                r.context_menu(|ui| {
                                    // A glyph, as on every menu item (BUG-0152).
                                    if ui
                                        .button(format!(
                                            "{} {}",
                                            crate::icons::ph::COPY,
                                            self.copy_row_label
                                        ))
                                        .clicked()
                                    {
                                        copy_row = Some(data_idx);
                                        ui.close();
                                    }
                                });
                            }
                        });
                    });
                end_header_band(ui, self.theme, band);
            });
        if self.rows.is_empty()
            && let Some(text) = self.empty_hint
        {
            draw_empty_hint(ui, self.theme, text);
        }
        if let Some(s) = new_sort {
            state.sort = s;
        }
        if let Some(i) = copy_row {
            let tsv = self.rows[i].join("\t");
            ui.ctx().copy_text(tsv.clone());
            resp.copied = Some(tsv);
        }
        resp
    }
}

/// The header row's background, reserved before the table is laid out
/// and painted once it is: one band the full width of the table's row,
/// behind every header cell and the gaps between them, so it never
/// stops short at the last column (owner, 2026-11-06).
pub struct HeaderBand {
    idx: egui::layers::ShapeIdx,
    left: f32,
    right: f32,
    top: f32,
}

/// Reserve the header band. Call before `TableBuilder::new`, and
/// [`end_header_band`] after the table.
pub fn begin_header_band(ui: &egui::Ui) -> HeaderBand {
    let r = ui.available_rect_before_wrap();
    HeaderBand {
        idx: ui.painter().add(egui::Shape::Noop),
        left: r.left(),
        // Out to the visible edge for a table that scrolls sideways, but
        // never past the area the table sits in (a card).
        right: r
            .right()
            .max(ui.clip_rect().right().min(ui.max_rect().right())),
        top: ui.cursor().top(),
    }
}

/// The header's fill: the accent, light enough to keep the bold titles
/// readable, so the header row stands apart from the data cells.
pub fn header_fill(theme: &Theme) -> egui::Color32 {
    theme.accent.gamma_multiply(0.22)
}

/// Paint the band reserved by [`begin_header_band`]: the accent fill
/// across the full row, with an accent rule under it.
pub fn end_header_band(ui: &egui::Ui, theme: &Theme, band: HeaderBand) {
    let rect = egui::Rect::from_min_max(
        egui::pos2(band.left, band.top),
        egui::pos2(band.right, band.top + header_height()),
    );
    ui.painter().set(
        band.idx,
        egui::Shape::rect_filled(rect, 0.0, header_fill(theme)),
    );
    ui.painter().hline(
        rect.x_range(),
        rect.bottom() - 0.5,
        egui::Stroke::new(1.0, theme.accent.gamma_multiply(0.6)),
    );
}

/// Undo `egui_extras`' selected-row text colour inside a body cell:
/// it sets `override_text_color` to the selection stroke (the accent),
/// which on the accent selection fill cannot be read. `outer` is the
/// override the table was drawn with, usually `None`. Call first thing
/// in every `row.col` of a table that selects rows.
pub fn readable_on_selection(ui: &mut egui::Ui, outer: Option<egui::Color32>) {
    ui.visuals_mut().override_text_color = outer;
}

/// The muted line an empty table shows under its header, indented as
/// the header's titles are.
fn draw_empty_hint(ui: &mut egui::Ui, theme: &Theme, text: &str) {
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.add_space(HEADER_INDENT);
        crate::form::hint(ui, theme, text);
    });
}

/// One column of an [`edit_table`]: its header and its narrowest width.
/// Spare width is shared over the columns in proportion to it; a column
/// with `width` 0 (row actions) keeps its content's width.
pub struct EditColumn<'a> {
    pub name: &'a str,
    pub width: f32,
}

impl<'a> EditColumn<'a> {
    pub fn new(name: &'a str, width: f32) -> Self {
        Self { name, width }
    }
}

/// How tall an [`edit_table`] row is: a field's height and air above and
/// below it, so the inputs in a row sit in its middle with room between
/// rows (CR-0061).
pub fn edit_row_height(ui: &egui::Ui) -> f32 {
    crate::form::field_height(ui) + crate::density::pick(8.0, 4.0)
}

/// A table whose cells are inputs - a form laid out in rows (a table's
/// columns, a list of rules). It follows the table standard every
/// `DataTable` does: the header band, bold header text at [`HEADER_TEXT`]
/// on a [`header_height`] row, striped rows, every cell laid out from the
/// left and centred on the row ([`cell_layout`]); and every control in a
/// cell - field, dropdown, checkbox, button - is a field's height, so the
/// inputs of a row line up (CR-0061). `cell(ui, row, column)` draws one
/// cell. With no rows, `empty_hint` is drawn under the header.
pub fn edit_table(
    ui: &mut egui::Ui,
    theme: &Theme,
    id: impl std::hash::Hash + std::fmt::Debug,
    columns: &[EditColumn<'_>],
    rows: usize,
    empty_hint: Option<&str>,
    mut cell: impl FnMut(&mut egui::Ui, usize, usize),
) {
    let field_h = crate::form::field_height(ui);
    let row_h = edit_row_height(ui);
    let avail = ui.available_width();
    let spacing = ui.spacing().item_spacing.x * columns.len() as f32;
    let band = begin_header_band(ui);
    let mut builder = TableBuilder::new(ui)
        .id_salt(id)
        .striped(true)
        .resizable(false)
        .vscroll(false)
        .cell_layout(cell_layout());
    // A width is the column's floor; the spare width of the pane is
    // shared out over the columns in proportion, so a field shows its
    // value instead of a sliver of it (CR-0061). A width of 0 marks a
    // column (row actions) that keeps its content's width.
    let floor: f32 = columns.iter().map(|c| c.width).sum();
    let grow = if floor > 0.0 {
        ((avail - spacing - 90.0) / floor).max(1.0)
    } else {
        1.0
    };
    for c in columns {
        builder = builder.column(if c.width > 0.0 {
            Column::exact((c.width * grow).floor())
        } else {
            Column::auto().at_least(MIN_COLUMN)
        });
    }
    builder
        .header(header_height(), |mut header| {
            for c in columns {
                header.col(|ui| {
                    ui.add_space(HEADER_INDENT);
                    ui.add(
                        egui::Label::new(egui::RichText::new(c.name).strong().size(HEADER_TEXT))
                            .selectable(false),
                    );
                });
            }
        })
        .body(|body| {
            body.rows(row_h, rows, |mut row| {
                let r = row.index();
                for c in 0..columns.len() {
                    row.col(|ui| {
                        ui.spacing_mut().interact_size.y = field_h;
                        // The field's edge under the header's title.
                        ui.add_space(HEADER_INDENT);
                        cell(ui, r, c);
                    });
                }
            });
        });
    end_header_band(ui, theme, band);
    if rows == 0
        && let Some(text) = empty_hint
    {
        draw_empty_hint(ui, theme, text);
    }
}

/// Which way a [`paging`] row was asked to move.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageMove {
    Previous,
    Next,
}

/// The paging row under a list (`docs/tools/email.md` §4.2): what is
/// shown ("1–50 of 1,284", worded by the caller), then Previous and Next,
/// each drawn disabled where there is nowhere to go. The labels come from
/// the caller's locale.
pub fn paging(
    ui: &mut egui::Ui,
    theme: &Theme,
    text: &str,
    [previous, next]: [&str; 2],
    [can_go_back, can_go_on]: [bool; 2],
) -> Option<PageMove> {
    let mut go = None;
    crate::form::centred_row(ui, |ui| {
        ui.label(egui::RichText::new(text).color(theme.text_muted));
        ui.add_space(crate::form::BUTTON_GAP);
        let back = ui
            .add_enabled_ui(can_go_back, |ui| {
                crate::form::button(ui, theme, crate::icons::ph::CARET_LEFT, previous)
            })
            .inner;
        if back.clicked() {
            go = Some(PageMove::Previous);
        }
        let on = ui
            .add_enabled_ui(can_go_on, |ui| {
                crate::form::button(ui, theme, crate::icons::ph::CARET_RIGHT, next)
            })
            .inner;
        if on.clicked() {
            go = Some(PageMove::Next);
        }
    });
    go
}

/// Which of `n` rows, `step` apart from `top` on, reach into `clip`.
fn rows_in(top: f32, step: f32, n: usize, clip: egui::Rangef) -> std::ops::Range<usize> {
    let at = |y: f32| (((y - top) / step).max(0.0) as usize).min(n);
    let first = at(clip.min);
    first..(at(clip.max) + 1).min(n).max(first)
}

/// Draw only those of `n` rows, all `height` tall, that are on screen; the
/// others leave their room (BUG-0219). For a list among other things in a
/// scroll area, where `ScrollArea::show_rows` cannot be used.
pub fn visible_rows(
    ui: &mut egui::Ui,
    height: f32,
    n: usize,
    mut row: impl FnMut(&mut egui::Ui, usize),
) {
    let gap = ui.spacing().item_spacing.y;
    let step = height + gap;
    let shown = rows_in(ui.cursor().top(), step, n, ui.clip_rect().y_range());
    let leave = |ui: &mut egui::Ui, k: usize| {
        if k > 0 {
            ui.allocate_space(egui::vec2(0.0, k as f32 * step - gap));
            // As many ids as the rows would have taken, so that a row keeps
            // its own while the list scrolls.
            ui.skip_ahead_auto_ids(k - 1);
        }
    };
    leave(ui, shown.start);
    for i in shown.clone() {
        row(ui, i);
    }
    leave(ui, n - shown.end);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// BUG-0219: a list of 50,000 rows draws the ones on screen, wherever
    /// it is scrolled to, and is as tall as all of them.
    #[test]
    fn only_the_rows_on_screen_are_drawn() {
        let clip = egui::Rangef::new(0.0, 500.0);
        assert_eq!(rows_in(0.0, 20.0, 50_000, clip), 0..26);
        assert_eq!(rows_in(-400_000.0, 20.0, 50_000, clip), 20_000..20_026);
        assert_eq!(rows_in(600.0, 20.0, 50_000, clip), 0..1);
        assert!(rows_in(-2_000_000.0, 20.0, 50_000, clip).is_empty());
        let mut drawn = 0;
        let mut tall = 0.0;
        egui::__run_test_ui(|ui| {
            ui.set_clip_rect(egui::Rect::from_min_size(
                ui.cursor().min,
                egui::vec2(300.0, 500.0),
            ));
            let top = ui.cursor().top();
            drawn = 0;
            visible_rows(ui, 20.0, 50_000, |ui, _| {
                ui.allocate_space(egui::vec2(10.0, 20.0));
                drawn += 1;
            });
            tall = ui.cursor().top() - top;
        });
        assert!((1..60).contains(&drawn), "{drawn}");
        assert!(tall >= 50_000.0 * 20.0, "{tall}");
    }

    #[test]
    fn filter_and_sort_order() {
        let theme = Theme::dark();
        let cols = [
            ColumnSpec::new("name", 100.0),
            ColumnSpec::new("size", 60.0).numeric(),
        ];
        let rows = vec![
            vec!["b.txt".to_string(), "10".to_string()],
            vec!["a.txt".to_string(), "9".to_string()],
            vec!["c.log".to_string(), "100".to_string()],
        ];
        let t = DataTable {
            theme: &theme,
            columns: &cols,
            rows: &rows,
            row_height: 18.0,
            show_filter: true,
            copy_row_label: "Copy Row",
            built_in_menu: true,
            row_icons: None,
            empty_hint: None,
        };
        let mut st = TableState::default();
        assert_eq!(t.order(&st), vec![0, 1, 2]);
        st.sort = Some((1, true));
        assert_eq!(t.order(&st), vec![1, 0, 2]); // numeric, not lexical
        st.sort = Some((0, false));
        assert_eq!(t.order(&st), vec![2, 0, 1]);
        st.filter = "txt".into();
        assert_eq!(t.order(&st), vec![0, 1]);
    }

    fn text_colour(shapes: &[egui::epaint::ClippedShape], text: &str) -> Option<egui::Color32> {
        fn find(shape: &egui::Shape, text: &str) -> Option<egui::Color32> {
            match shape {
                egui::Shape::Text(t) if t.galley.text() == text => {
                    Some(t.override_text_color.unwrap_or(t.fallback_color))
                }
                egui::Shape::Vec(v) => v.iter().find_map(|s| find(s, text)),
                _ => None,
            }
        }
        shapes.iter().find_map(|c| find(&c.shape, text))
    }

    /// A selected row's text keeps the normal text colour, not the
    /// selection stroke's accent (owner, 2026-11-06).
    #[test]
    fn a_formatted_number_still_sorts_as_a_number() {
        let theme = Theme::dark();
        let cols = [ColumnSpec::new("amount", 100.0).numeric()];
        let rows = vec![
            vec!["$1,234.57".to_string()],
            vec!["$999.00".to_string()],
            vec!["$1,000.00".to_string()],
        ];
        let t = DataTable {
            theme: &theme,
            columns: &cols,
            rows: &rows,
            row_height: 18.0,
            show_filter: false,
            copy_row_label: "Copy Row",
            built_in_menu: true,
            row_icons: None,
            empty_hint: None,
        };
        let st = TableState {
            sort: Some((0, true)),
            ..TableState::default()
        };
        assert_eq!(t.order(&st), vec![1, 2, 0], "999 < 1000 < 1234.57");
        assert_eq!(numeric_cell("$1,234.57"), 1234.57);
        assert_eq!(numeric_cell("-5"), -5.0);
        assert_eq!(numeric_cell("(1,234)"), -1234.0);
        assert_eq!(numeric_cell("12.5%"), 12.5);
        assert!(numeric_cell("n/a").is_nan());
    }

    #[test]
    fn selected_row_text_stays_readable() {
        let theme = Theme::dark();
        let cols = [ColumnSpec::new("name", 120.0)];
        let rows = vec![vec!["picked".to_string()], vec!["other".to_string()]];
        let t = DataTable {
            theme: &theme,
            columns: &cols,
            rows: &rows,
            row_height: 18.0,
            show_filter: false,
            copy_row_label: "Copy Row",
            built_in_menu: false,
            row_icons: None,
            empty_hint: None,
        };
        let ctx = egui::Context::default();
        let mut normal = egui::Color32::TRANSPARENT;
        let mut accent = egui::Color32::TRANSPARENT;
        let mut out = None;
        for _ in 0..2 {
            out = Some(ctx.run_ui(egui::RawInput::default(), |ui| {
                normal = ui.visuals().text_color();
                accent = ui.visuals().selection.stroke.color;
                let mut st = TableState {
                    selected: Some(0),
                    ..Default::default()
                };
                t.show(ui, &mut st);
            }));
        }
        let shapes = out.expect("ran").shapes;
        assert_ne!(normal, accent);
        assert_eq!(text_colour(&shapes, "picked"), Some(normal));
        assert_eq!(text_colour(&shapes, "other"), Some(normal));
    }

    /// A caller's row menu is the row's own context menu: a right-click
    /// on a row opens it for that row, and a click on an item reaches the
    /// caller with the row's index.
    #[test]
    fn a_callers_row_menu_opens_on_the_row_that_was_right_clicked() {
        let theme = Theme::dark();
        let cols = [ColumnSpec::new("name", 120.0)];
        let rows = vec![vec!["first".to_string()], vec!["second".to_string()]];
        let t = DataTable {
            theme: &theme,
            columns: &cols,
            rows: &rows,
            row_height: 18.0,
            show_filter: false,
            copy_row_label: "Copy Row",
            built_in_menu: false,
            row_icons: None,
            empty_hint: None,
        };
        let ctx = egui::Context::default();
        let mut st = TableState::default();
        let mut chosen = None;
        let mut frame = 0;
        let mut run = |events: Vec<egui::Event>, chosen: &mut Option<usize>| {
            frame += 1;
            let input = egui::RawInput {
                time: Some(f64::from(frame) / 60.0),
                events,
                ..Default::default()
            };
            ctx.run_ui(input, |ui| {
                t.show_with_menu(ui, &mut st, &|_, _| None, &mut |ui, row| {
                    if ui.button("Open It").clicked() {
                        *chosen = Some(row);
                        ui.close();
                    }
                });
            })
            .shapes
        };
        let place = |shapes: &[egui::epaint::ClippedShape], text: &str| {
            fn find(shape: &egui::Shape, text: &str) -> Option<egui::Pos2> {
                match shape {
                    egui::Shape::Text(t) if t.galley.text() == text => {
                        Some(egui::Rect::from_min_size(t.pos, t.galley.size()).center())
                    }
                    egui::Shape::Vec(all) => all.iter().find_map(|s| find(s, text)),
                    _ => None,
                }
            }
            shapes.iter().find_map(|c| find(&c.shape, text))
        };
        let click = |at: egui::Pos2, button: egui::PointerButton| {
            let press = |pressed| egui::Event::PointerButton {
                pos: at,
                button,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            [
                vec![egui::Event::PointerMoved(at)],
                vec![press(true)],
                vec![press(false)],
            ]
        };
        run(Vec::new(), &mut chosen);
        let shapes = run(Vec::new(), &mut chosen);
        assert!(place(&shapes, "Open It").is_none(), "no menu yet");
        let second = place(&shapes, "second").expect("the row is drawn");
        for events in click(second, egui::PointerButton::Secondary) {
            run(events, &mut chosen);
        }
        let shapes = run(Vec::new(), &mut chosen);
        let item = place(&shapes, "Open It").expect("the menu is open");
        assert_eq!(chosen, None, "opening it chooses nothing");
        for events in click(item, egui::PointerButton::Primary) {
            run(events, &mut chosen);
        }
        assert_eq!(chosen, Some(1), "the row that was right-clicked");
        let shapes = run(Vec::new(), &mut chosen);
        let shapes = if place(&shapes, "Open It").is_some() {
            run(Vec::new(), &mut chosen)
        } else {
            shapes
        };
        assert!(place(&shapes, "Open It").is_none(), "a choice closes it");
    }

    /// A header band inside a card stops at the card's edge; it never
    /// spills to the window's clip edge (Devtools Hashes and Cron,
    /// 2026-11-07).
    #[test]
    fn header_band_stays_inside_its_area() {
        let theme = Theme::dark();
        let cols = [EditColumn::new("name", 80.0)];
        let ctx = egui::Context::default();
        let mut out = None;
        for _ in 0..2 {
            out = Some(ctx.run_ui(egui::RawInput::default(), |ui| {
                let area =
                    egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(300.0, 400.0));
                ui.scope_builder(egui::UiBuilder::new().max_rect(area), |ui| {
                    edit_table(ui, &theme, "band", &cols, 1, None, |ui, _, _| {
                        ui.label("x");
                    });
                });
            }));
        }
        let fill = header_fill(&theme);
        let band = out
            .expect("ran")
            .shapes
            .iter()
            .find_map(|c| match &c.shape {
                egui::Shape::Rect(r) if r.fill == fill => Some(r.rect),
                _ => None,
            })
            .expect("a header band");
        assert!(band.right() <= 300.5, "band runs to {}", band.right());
    }

    /// A table with no columns draws nothing, not an empty header band.
    #[test]
    fn a_table_with_no_columns_draws_no_band() {
        let theme = Theme::dark();
        let rows: Vec<Vec<String>> = Vec::new();
        let t = DataTable {
            theme: &theme,
            columns: &[],
            rows: &rows,
            row_height: row_height(),
            show_filter: false,
            copy_row_label: "Copy Row",
            built_in_menu: false,
            row_icons: None,
            empty_hint: None,
        };
        let ctx = egui::Context::default();
        let out = ctx.run_ui(egui::RawInput::default(), |ui| {
            t.show(ui, &mut TableState::default());
        });
        let fill = header_fill(&theme);
        assert!(
            !out.shapes
                .iter()
                .any(|c| matches!(&c.shape, egui::Shape::Rect(r) if r.fill == fill))
        );
    }

    /// A table with more rows than its pane holds scrolls inside the pane:
    /// it never claims more height than it was given (BUG-0078: a table
    /// under the ETL canvas ran 19 px past its panel, and egui then gave
    /// the canvas the panel's top).
    #[test]
    fn a_long_table_in_a_short_pane_stays_inside_it() {
        let theme = Theme::dark();
        let cols = [ColumnSpec::new("Name", 120.0)];
        let rows: Vec<Vec<String>> = (0..40).map(|i| vec![format!("row {i}")]).collect();
        let t = DataTable {
            theme: &theme,
            columns: &cols,
            rows: &rows,
            row_height: row_height(),
            show_filter: false,
            copy_row_label: "Copy Row",
            built_in_menu: false,
            row_icons: None,
            empty_hint: None,
        };
        let ctx = egui::Context::default();
        let mut state = TableState::default();
        let area = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(400.0, 150.0));
        let mut used = egui::Rect::NOTHING;
        for _ in 0..3 {
            let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
                used = ui
                    .scope_builder(egui::UiBuilder::new().max_rect(area), |ui| {
                        t.show(ui, &mut state);
                    })
                    .response
                    .rect;
            });
        }
        assert!(
            used.bottom() <= area.bottom() + 0.5,
            "the table runs to {} in a pane that ends at {}",
            used.bottom(),
            area.bottom()
        );
        // And it still shows rows: the header and at least three of them.
        assert!(used.height() >= header_height() + 3.0 * row_height());
    }
}
