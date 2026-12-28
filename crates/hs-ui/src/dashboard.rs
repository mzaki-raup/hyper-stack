//! An activity's home tab: what it has open, as a grid of cards.
//!
//! One widget serves every activity, because the question is the same in
//! all of them — *what have I got open here, and take me to it*. A tool
//! supplies the summary above the grid, since only it knows what counts as
//! a summary of itself. Owner's requirement, 2026-10-17.

use hs_core::open_tabs::TabInfo;
use hs_core::presentation::shown;

use crate::theme::Theme;

/// A card is wide enough for a legible thumbnail and a two-line label.
const CARD_WIDTH: f32 = 220.0;
const THUMB_HEIGHT: f32 = 124.0;

/// Labels the grid needs, so nothing here reaches for Fluent itself.
pub struct DashboardLabels<'a> {
    pub open_heading: &'a str,
    /// Shown when the activity has nothing open but itself.
    pub nothing_open: &'a str,
    /// Shown on a card for a tab never looked at this session.
    pub no_preview: &'a str,
}

/// The band at the top of a dashboard: the activity's icon and name,
/// with its subtitle under them, on a filled and bordered strip.
///
/// It stops short of the pane's edges rather than running into them -
/// the dashboard is a page, and a page has margins (owner's
/// requirement, 2026-10-27). The work pane's own `header` band sits
/// above every *working* tab; this is the dashboard's answer to it, and
/// the two deliberately look alike.
pub fn head(ui: &mut egui::Ui, theme: &Theme, icon: &str, title: &str, subtitle: &str) {
    let fill = if theme.dark {
        theme.surface
    } else {
        theme.surface_hover
    };
    ui.add_space(HEAD_MARGIN);
    // The band is inset on both sides, so `horizontal` is given the
    // width that is left rather than the whole pane.
    ui.horizontal(|ui| {
        ui.add_space(HEAD_MARGIN);
        let width = (ui.available_width() - HEAD_MARGIN).max(120.0);
        egui::Frame::new()
            .fill(fill)
            .stroke(egui::Stroke::new(1.0, theme.border))
            .corner_radius(egui::CornerRadius::same(8))
            .inner_margin(egui::Margin {
                left: 14,
                right: 14,
                top: 10,
                bottom: 10,
            })
            .show(ui, |ui| {
                // A `Frame` sizes to its content, so the content has to
                // claim the row or the band stops where the words do.
                ui.set_min_width(width - 28.0);
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        if !icon.is_empty() {
                            ui.label(egui::RichText::new(icon).size(22.0).color(theme.accent));
                            ui.add_space(4.0);
                        }
                        ui.label(egui::RichText::new(title).size(20.0).strong());
                    });
                    if !subtitle.is_empty() {
                        ui.label(
                            egui::RichText::new(subtitle)
                                .size(12.5)
                                .color(theme.text_muted),
                        );
                    }
                });
            });
    });
}

/// How far the band and the rules stay clear of the pane's edges; a
/// section an activity draws itself lines up with it.
pub const HEAD_MARGIN: f32 = 8.0;

/// A full-width rule with room above and below it.
///
/// Dashboards are a stack of sections and this is what separates them,
/// so the spacing lives here rather than being retyped at every call
/// site and drifting apart.
pub fn rule(ui: &mut egui::Ui, theme: &Theme) {
    ui.add_space(10.0);
    let width = (ui.available_width() - HEAD_MARGIN * 2.0).max(40.0);
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), egui::Sense::hover());
    let y = rect.center().y;
    let x0 = rect.left() + HEAD_MARGIN;
    ui.painter()
        .hline(x0..=(x0 + width), y, egui::Stroke::new(1.0, theme.border));
    ui.add_space(10.0);
}

/// A section heading inside a dashboard - big enough to read as one.
pub fn section(ui: &mut egui::Ui, theme: &Theme, title: &str) {
    ui.horizontal(|ui| {
        ui.add_space(HEAD_MARGIN);
        ui.label(
            egui::RichText::new(title)
                .size(15.0)
                .strong()
                .color(theme.text),
        );
    });
    ui.add_space(6.0);
}

/// One figure on a dashboard: how many of something, and what.
pub struct Stat<'a> {
    pub icon: &'a str,
    pub value: &'a str,
    pub label: &'a str,
    /// The Material picture drawn in place of the glyph ([`picture`]);
    /// `None` keeps the glyph, in the palette colour of its place in the
    /// row (CR-0106).
    pub picture: Option<egui::ImageSource<'static>>,
}

/// The bundled Material picture called `name` for a figure, when the
/// activity's Material icons are `on`
/// (`settings.appearance.material_icons(<tool id>)`); `None` otherwise,
/// and for a name that is not bundled, so the figure keeps its glyph.
pub fn picture(on: bool, name: &str) -> Option<egui::ImageSource<'static>> {
    on.then(|| crate::fileicons::by_name(name)).flatten()
}

/// The summary row: each figure in its own rounded box, every box the
/// same size.
///
/// The width is measured from the widest `icon + label` and the widest
/// value, so the boxes line up as a row of equals rather than hugging
/// their own text - a count of 7 beside a count of 1204 looked like two
/// unrelated controls (owner's requirement, 2026-10-27).
///
/// Every figure wears a multi-colour mark: its [`Stat::picture`] when it
/// has one, else its glyph in the rotating palette colour of its place in
/// the row, so two neighbours never share a colour (owner, 2026-12-06,
/// CR-0106).
pub fn stats(ui: &mut egui::Ui, theme: &Theme, stats: &[Stat<'_>]) {
    if stats.is_empty() {
        return;
    }
    const VALUE: f32 = 26.0;
    const LABEL: f32 = 13.0;
    const ICON: f32 = 14.0;
    const PAD: f32 = 16.0;
    // Read the spacing before taking the font lock: `ui.fonts_mut`
    // holds the context, and asking it for anything else inside the
    // closure deadlocks (CLAUDE.md).
    let gap = ui.spacing().item_spacing.x;
    // Measure what is actually drawn. Laying the icon and the label out
    // as one string at one size is not the same thing - the icon is a
    // point bigger and a real gap sits between them - so a label
    // measured that way overflowed its box and the frame grew to fit,
    // which is how two boxes meant to be equal ended up different.
    let measured: Vec<(f32, f32)> = ui.fonts_mut(|f| {
        let value_font = egui::FontId::proportional(VALUE);
        let label_font = egui::FontId::proportional(LABEL);
        let icon_font = egui::FontId::proportional(ICON);
        stats
            .iter()
            .map(|s| {
                let value = f
                    .layout_no_wrap(s.value.to_string(), value_font.clone(), theme.text)
                    .size()
                    .x;
                let icon = if s.picture.is_some() {
                    ICON
                } else {
                    f.layout_no_wrap(s.icon.to_string(), icon_font.clone(), theme.text)
                        .size()
                        .x
                };
                let label = f
                    .layout_no_wrap(s.label.to_string(), label_font.clone(), theme.text)
                    .size()
                    .x;
                let row = if s.icon.is_empty() && s.picture.is_none() {
                    label
                } else {
                    icon + gap + label
                };
                (value, row)
            })
            .collect()
    });
    // One width for every box, taken from the widest thing any of them
    // has to hold: a row of figures reads as a row only if the boxes
    // are equals (owner's requirement, 2026-10-27).
    let content = measured
        .iter()
        .map(|(v, r)| v.max(*r))
        .fold(0.0_f32, f32::max);
    let row_height = LABEL + 6.0;
    ui.horizontal(|ui| {
        ui.add_space(HEAD_MARGIN);
        for (i, (s, (_, row_width))) in stats.iter().zip(measured.iter()).enumerate() {
            egui::Frame::new()
                .fill(theme.panel_bg)
                .stroke(egui::Stroke::new(1.0, theme.border))
                .corner_radius(egui::CornerRadius::same(10))
                .inner_margin(egui::Margin {
                    left: PAD as i8,
                    right: PAD as i8,
                    top: 12,
                    bottom: 12,
                })
                .show(ui, |ui| {
                    // `set_width` and not `set_min_width`: the latter
                    // does not cap, and the first box then took the
                    // whole row and pushed the second off it.
                    ui.set_width(content);
                    ui.vertical_centered(|ui| {
                        ui.label(
                            egui::RichText::new(s.value)
                                .size(VALUE)
                                .strong()
                                .color(theme.text),
                        );
                        ui.add_space(2.0);
                        // A row of known width, so the centring has
                        // something to centre: a bare `horizontal`
                        // claims everything and sits flush left.
                        ui.allocate_ui_with_layout(
                            egui::vec2(*row_width, row_height),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                if let Some(src) = &s.picture {
                                    ui.add(
                                        egui::Image::new(src.clone())
                                            .fit_to_exact_size(egui::Vec2::splat(ICON)),
                                    );
                                } else if !s.icon.is_empty() {
                                    ui.label(
                                        egui::RichText::new(s.icon)
                                            .size(ICON)
                                            .color(crate::palette8::by_index(i)),
                                    );
                                }
                                ui.label(
                                    egui::RichText::new(s.label)
                                        .size(LABEL)
                                        .color(theme.text_muted),
                                );
                            },
                        );
                    });
                });
            ui.add_space(10.0);
        }
    });
}

/// One entry in a dashboard's grid of things to open: the icon and the
/// name on top, what it is underneath.
///
/// `form::list_row` is the same idea a row at a time, but it takes
/// `ui.available_width()`, which inside a grid cell is whatever the
/// column was last frame and inside a `horizontal` is unbounded
/// (CLAUDE.md). This one is told its width, so a grid of them lines up.
/// Both lines are truncated to fit rather than wrapping, because a cell
/// that grows a line taller drags the whole row with it.
pub fn item_button(
    ui: &mut egui::Ui,
    theme: &Theme,
    icon: &str,
    title: &str,
    subtitle: &str,
    width: f32,
) -> egui::Response {
    item_button_image(ui, theme, None, icon, title, subtitle, width)
}

/// [`item_button`] whose icon may be a picture (an egui image URI),
/// drawn at the glyph's size; `icon` is the glyph when it is `None`.
pub fn item_button_image(
    ui: &mut egui::Ui,
    theme: &Theme,
    image: Option<&str>,
    icon: &str,
    title: &str,
    subtitle: &str,
    width: f32,
) -> egui::Response {
    item_button_art(ui, theme, image, icon, None, title, subtitle, None, width)
}

/// A tile led by a product's icon: its logo, or its glyph in the
/// product's colour (CR-0036).
pub fn item_button_icon(
    ui: &mut egui::Ui,
    theme: &Theme,
    icon: crate::icons::ConnIcon,
    title: &str,
    subtitle: &str,
    width: f32,
) -> egui::Response {
    item_button_art(
        ui,
        theme,
        icon.image,
        icon.glyph,
        icon.fixed_colour(theme),
        title,
        subtitle,
        None,
        width,
    )
}

/// A saved thing's status on its dashboard card (docs/tools/elk.md §8):
/// a dot in one of the theme's colours and one short line of text, drawn
/// under the card's detail line.
#[derive(Debug, Clone, PartialEq)]
pub struct CardStatus {
    pub colour: egui::Color32,
    pub text: String,
}

/// How much taller a card of a grid with statuses is: the status line.
const STATUS_LINE: f32 = 16.0;

/// [`item_button_image`] with the glyph in a colour of its own. `status`
/// is `None` for a card of a grid without statuses, drawn as it always
/// was; `Some(None)` is a card of a grid with statuses that has none of
/// its own - one line taller, so the grid's rows line up, and blank there.
#[allow(clippy::too_many_arguments)] // one tile's parts, all of them needed
fn item_button_art(
    ui: &mut egui::Ui,
    theme: &Theme,
    image: Option<&str>,
    icon: &str,
    tint: Option<egui::Color32>,
    title: &str,
    subtitle: &str,
    status: Option<Option<&CardStatus>>,
    width: f32,
) -> egui::Response {
    const HEIGHT: f32 = 50.0;
    const PAD: f32 = 12.0;
    const ICON: f32 = 18.0;
    let height = if status.is_some() {
        HEIGHT + STATUS_LINE
    } else {
        HEIGHT
    };
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::click());
    let hovered = resp.hovered();
    let painter = ui.painter_at(rect);
    painter.rect_filled(
        rect,
        egui::CornerRadius::same(6),
        if hovered {
            theme.surface_hover
        } else {
            theme.panel_bg
        },
    );
    painter.rect_stroke(
        rect,
        egui::CornerRadius::same(6),
        egui::Stroke::new(1.0, if hovered { theme.accent } else { theme.border }),
        egui::StrokeKind::Inside,
    );
    let mut x = rect.left() + PAD;
    // A card of a grid with statuses that has none of its own centres its
    // two lines in the taller card; one with a status fills it with its
    // three (ui.md: list cards are centred vertically).
    let shift = if matches!(status, Some(None)) {
        STATUS_LINE / 2.0
    } else {
        0.0
    };
    let top = rect.top() + 16.0 + shift;
    // The mark sits level with the middle of the text lines - the two, or
    // the three with a status - or with the one line when there is no
    // second (CR-0049).
    let mid = if subtitle.is_empty() {
        top
    } else if matches!(status, Some(Some(_))) {
        rect.center().y
    } else {
        rect.top() + HEIGHT / 2.0 + shift
    };
    if let Some(uri) = image {
        let size = egui::Vec2::splat(ICON + 2.0);
        let at = egui::Rect::from_center_size(egui::pos2(x + size.x / 2.0, mid), size);
        egui::Image::from_uri(uri.to_string())
            .fit_to_exact_size(size)
            .paint_at(ui, at);
        x += ICON + 8.0;
    } else if !icon.is_empty() {
        painter.text(
            egui::pos2(x, mid),
            egui::Align2::LEFT_CENTER,
            icon,
            egui::FontId::proportional(ICON),
            match tint {
                Some(c) => c,
                None if hovered => theme.accent,
                None => theme.text_muted,
            },
        );
        x += ICON + 8.0;
    }
    let text_width = (rect.right() - PAD - x).max(16.0);
    painter.galley(
        egui::pos2(x, top - 8.0),
        one_line(ui, &shown(title), 14.0, theme.text, text_width),
        theme.text,
    );
    if !subtitle.is_empty() {
        painter.galley(
            egui::pos2(x, rect.top() + 28.0 + shift),
            one_line(ui, &shown(subtitle), 11.5, theme.text_muted, text_width),
            theme.text_muted,
        );
    }
    if let Some(Some(status)) = status {
        const DOT: f32 = 4.0;
        let line = rect.top() + HEIGHT - 4.0;
        painter.circle_filled(
            egui::pos2(x + DOT, line + STATUS_LINE / 2.0),
            DOT,
            status.colour,
        );
        let text = one_line(
            ui,
            &shown(&status.text),
            11.5,
            theme.text_muted,
            (text_width - 3.0 * DOT).max(16.0),
        );
        let y = line + (STATUS_LINE - text.size().y) / 2.0;
        painter.galley(egui::pos2(x + 3.0 * DOT, y), text, theme.text_muted);
    }
    // A status is read out with the card's name: it is painted, not a
    // widget of its own.
    let label = match status {
        Some(Some(status)) => format!("{title} · {}", status.text),
        _ => title.to_string(),
    };
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &label));
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Lay `text` out on exactly one line, ending in an ellipsis when it
/// does not fit.
fn one_line(
    ui: &mut egui::Ui,
    text: &str,
    size: f32,
    colour: egui::Color32,
    width: f32,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::single_section(
        text.to_string(),
        egui::TextFormat::simple(egui::FontId::proportional(size), colour),
    );
    job.wrap = egui::text::TextWrapping {
        max_width: width,
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    ui.fonts_mut(|f| f.layout_job(job))
}

/// How wide a cell in a dashboard's grid of saved things is.
pub const CELL_WIDTH: f32 = 300.0;

/// Lay `count` cells out in a grid sized to the pane, calling `cell`
/// for each with its index and the width it may use.
///
/// Every activity's dashboard asks the same question - how many of
/// these fit across? - and `horizontal_wrapped` cannot answer it,
/// because a frame reports its size only after it is drawn (CLAUDE.md).
/// Working it out in one place keeps ten dashboards from each doing the
/// arithmetic slightly differently.
pub fn grid(
    ui: &mut egui::Ui,
    theme: &Theme,
    salt: &str,
    count: usize,
    empty: &str,
    mut cell: impl FnMut(&mut egui::Ui, usize, f32),
) {
    if count == 0 {
        ui.horizontal(|ui| {
            ui.add_space(HEAD_MARGIN);
            crate::form::note(ui, theme, crate::icons::ph::LIGHTBULB, empty);
        });
        return;
    }
    let spacing = ui.spacing().item_spacing.x;
    // Leave room for a scrollbar, as the Open Here grid does, or the
    // last cell in a row is clipped by the pane's edge.
    let avail = (ui.available_width() - 32.0).max(CELL_WIDTH);
    let columns = (((avail + spacing) / (CELL_WIDTH + spacing)).floor() as usize).max(1);
    ui.horizontal(|ui| {
        ui.add_space(HEAD_MARGIN);
        egui::Grid::new(salt)
            .num_columns(columns)
            .spacing([spacing, spacing])
            .show(ui, |ui| {
                for i in 0..count {
                    cell(ui, i, CELL_WIDTH);
                    if (i + 1) % columns == 0 {
                        ui.end_row();
                    }
                }
            });
    });
}

/// A row of buttons under a **Start Here** heading, each the same size
/// so the row reads as a set of choices rather than a sentence.
///
/// The first is the primary one and wears the accent; the rest are
/// ordinary. Returns the index of the one pressed.
pub fn actions(ui: &mut egui::Ui, theme: &Theme, labels: &[String]) -> Option<usize> {
    const MIN: f32 = 190.0;
    let mut hit = None;
    ui.horizontal_wrapped(|ui| {
        ui.add_space(HEAD_MARGIN);
        for (i, label) in labels.iter().enumerate() {
            let text = egui::RichText::new(label).size(14.0);
            // The primary button's icon and label are white on the accent,
            // as `form::primary_button`'s are: the theme's text colour is
            // dark on the light theme and sank into the fill (CR-0045).
            let b = if i == 0 {
                egui::Button::new(text.color(egui::Color32::WHITE)).fill(theme.accent)
            } else {
                egui::Button::new(text)
            }
            .min_size(egui::vec2(MIN, 32.0));
            if ui.add(b).clicked() {
                hit = Some(i);
            }
            ui.add_space(8.0);
        }
    });
    hit
}

/// One saved thing on a dashboard's grid.
pub struct Entry {
    pub id: String,
    pub name: String,
    /// The line under the name: a session, a path, a category.
    pub detail: String,
    pub icon: String,
    /// An image URI drawn in place of the glyph, when the thing has one.
    pub image: Option<String>,
    /// The glyph's colour, when it is a product's (CR-0036).
    pub tint: Option<egui::Color32>,
}

/// The words a [`saved_dashboard`] needs. Nothing here reaches for
/// Fluent itself, so the tool stays the only place strings are chosen.
pub struct Page<'a> {
    pub icon: &'a str,
    pub title: &'a str,
    pub subtitle: &'a str,
    /// Heading over the grid of saved things ("Saved Hosts").
    pub saved: &'a str,
    /// Shown in place of the grid when there is nothing saved.
    pub empty: &'a str,
    /// Heading over the action buttons; `None` leaves the section out,
    /// which is what Devtools wants.
    pub start_here: Option<&'a str>,
    pub salt: &'a str,
    /// What this activity has open, for the Open Here grid.
    pub tabs: &'a [TabInfo],
    pub labels: &'a DashboardLabels<'a>,
    /// A second grid of saved things under the first, with its own
    /// heading (Git's Saved Hosts under Saved Repositories, CR-0056).
    pub extra: Option<Extra<'a>>,
    /// The label of a right-click menu item on each saved thing in the
    /// first grid; choosing it returns [`Pick::Menu`]. `None` gives the
    /// cards no menu (Git's Remove From List).
    pub entry_menu: Option<&'a str>,
}

/// A second grid of saved things on a [`saved_dashboard`].
pub struct Extra<'a> {
    pub heading: &'a str,
    pub empty: &'a str,
    pub entries: &'a [Entry],
}

/// What the reader asked for.
pub enum Pick {
    /// The nth button under Start Here.
    Action(usize),
    /// The saved thing with this id.
    Open(String),
    /// The thing with this id in the second grid ([`Page::extra`]).
    OpenExtra(String),
    /// [`Page::entry_menu`] was chosen on the saved thing with this id.
    Menu(String),
    /// Go back to this open tab.
    Focus(u64),
}

/// A whole dashboard in the shape every activity now shares: a band,
/// the figures, Start Here, the grid of saved things, and Open Here.
///
/// Ten activities ask the same five questions in the same order, and
/// writing that out ten times is how they drift apart - a rule missing
/// here, a heading a point smaller there (owner's rule on one UI
/// language). The parts that genuinely differ are the figures, the
/// buttons and what a saved thing's second line says, so those are
/// arguments and the rest is not.
pub fn saved_dashboard(
    ui: &mut egui::Ui,
    theme: &Theme,
    page: &Page<'_>,
    figures: &[Stat<'_>],
    buttons: &[String],
    entries: &[Entry],
) -> Option<Pick> {
    saved_dashboard_with_status(ui, theme, page, figures, buttons, entries, None)
}

/// [`saved_dashboard`] whose saved things may each show a status under
/// their detail line, by entry id (docs/tools/elk.md §8: a cluster's
/// health). With `Some`, every card of the first grid is one line taller,
/// so its rows line up, and a card with no status of its own leaves that
/// line blank; with `None` the page is exactly [`saved_dashboard`]'s.
pub fn saved_dashboard_with_status(
    ui: &mut egui::Ui,
    theme: &Theme,
    page: &Page<'_>,
    figures: &[Stat<'_>],
    buttons: &[String],
    entries: &[Entry],
    statuses: Option<&std::collections::HashMap<String, CardStatus>>,
) -> Option<Pick> {
    let mut pick = None;
    egui::ScrollArea::vertical()
        .id_salt(page.salt)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            head(ui, theme, page.icon, page.title, page.subtitle);
            rule(ui, theme);

            stats(ui, theme, figures);
            rule(ui, theme);

            if let Some(heading) = page.start_here {
                section(ui, theme, heading);
                if let Some(i) = actions(ui, theme, buttons) {
                    pick = Some(Pick::Action(i));
                }
                rule(ui, theme);
            }

            section(ui, theme, page.saved);
            grid(
                ui,
                theme,
                page.salt,
                entries.len(),
                page.empty,
                |ui, i, w| {
                    let e = &entries[i];
                    let card = item_button_art(
                        ui,
                        theme,
                        e.image.as_deref(),
                        &e.icon,
                        e.tint,
                        &e.name,
                        &e.detail,
                        statuses.map(|s| s.get(&e.id)),
                        w,
                    );
                    // A status line cut to the card's width is read whole
                    // on hover.
                    let card = match statuses.and_then(|s| s.get(&e.id)) {
                        Some(status) => card.on_hover_text(&status.text),
                        None => card,
                    };
                    if card.clicked() {
                        pick = Some(Pick::Open(e.id.clone()));
                    }
                    if let Some(label) = page.entry_menu {
                        card.context_menu(|ui| {
                            if ui.button(label).clicked() {
                                pick = Some(Pick::Menu(e.id.clone()));
                                ui.close();
                            }
                        });
                    }
                },
            );
            rule(ui, theme);
            if let Some(extra) = &page.extra {
                section(ui, theme, extra.heading);
                grid(
                    ui,
                    theme,
                    &format!("{}-extra", page.salt),
                    extra.entries.len(),
                    extra.empty,
                    |ui, i, w| {
                        let e = &extra.entries[i];
                        if item_button_art(
                            ui,
                            theme,
                            e.image.as_deref(),
                            &e.icon,
                            e.tint,
                            &e.name,
                            &e.detail,
                            None,
                            w,
                        )
                        .clicked()
                        {
                            pick = Some(Pick::OpenExtra(e.id.clone()));
                        }
                    },
                );
                rule(ui, theme);
            }

            if let Some(id) = open_tabs_section(ui, theme, page.tabs, page.labels) {
                pick = Some(Pick::Focus(id));
            }
            ui.add_space(8.0);
        });
    pick
}

/// The Open Here grid under its own section heading, for a dashboard
/// built from the pieces above. Returns the tab the user asked to go to.
pub fn open_tabs_section(
    ui: &mut egui::Ui,
    theme: &Theme,
    tabs: &[TabInfo],
    labels: &DashboardLabels<'_>,
) -> Option<u64> {
    section(ui, theme, labels.open_heading);
    tab_grid(ui, theme, tabs, labels)
}

/// Draw the grid. Returns the tab the user asked to go to.
pub fn open_tabs(
    ui: &mut egui::Ui,
    theme: &Theme,
    tabs: &[TabInfo],
    labels: &DashboardLabels<'_>,
) -> Option<u64> {
    ui.add_space(8.0);
    ui.label(
        egui::RichText::new(labels.open_heading)
            .strong()
            .color(theme.text_muted)
            .size(12.0),
    );
    ui.add_space(6.0);
    tab_grid(ui, theme, tabs, labels)
}

/// The cards themselves, with no heading of their own.
fn tab_grid(
    ui: &mut egui::Ui,
    theme: &Theme,
    tabs: &[TabInfo],
    labels: &DashboardLabels<'_>,
) -> Option<u64> {
    let mut go = None;
    if tabs.is_empty() {
        crate::form::note(ui, theme, crate::icons::INFO, labels.nothing_open);
        return None;
    }
    // Work the columns out rather than letting `horizontal_wrapped` try:
    // a frame reports its size only after it is drawn, so wrapping on it
    // never happens (see the CLAUDE.md gotcha).
    let spacing = ui.spacing().item_spacing.x;
    // Leave a little room for a scrollbar or panel edge: the last card used to
    // be clipped by the right edge on a 1400 px window.
    let avail = (ui.available_width() - 32.0).max(CARD_WIDTH);
    let columns = (((avail + spacing) / (CARD_WIDTH + spacing)).floor() as usize).max(1);
    egui::Grid::new("hs-dashboard-tabs")
        .num_columns(columns)
        .spacing([spacing, spacing])
        .show(ui, |ui| {
            for (i, t) in tabs.iter().enumerate() {
                if card(ui, theme, t, labels) {
                    go = Some(t.id);
                }
                if (i + 1) % columns == 0 {
                    ui.end_row();
                }
            }
        });
    go
}

/// The size of the mark beside an Open Here card's title.
const CARD_ICON: f32 = 20.0;

/// One tab: its last picture, its name, and what it is bound to.
fn card(ui: &mut egui::Ui, theme: &Theme, t: &TabInfo, labels: &DashboardLabels<'_>) -> bool {
    let mut clicked = false;
    let height = THUMB_HEIGHT + 46.0;
    let (rect, resp) =
        ui.allocate_exact_size(egui::Vec2::new(CARD_WIDTH, height), egui::Sense::click());
    let hovered = resp.hovered();
    let stroke = if t.active {
        egui::Stroke::new(1.5, theme.accent)
    } else if hovered {
        egui::Stroke::new(1.0, theme.accent.gamma_multiply(0.6))
    } else {
        egui::Stroke::new(1.0, theme.border)
    };
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 6.0, theme.panel_bg);
    painter.rect_stroke(
        rect,
        egui::CornerRadius::same(6),
        stroke,
        egui::StrokeKind::Inside,
    );
    let thumb = egui::Rect::from_min_size(
        rect.left_top() + egui::vec2(1.0, 1.0),
        egui::Vec2::new(rect.width() - 2.0, THUMB_HEIGHT),
    );
    match &t.thumbnail {
        Some(uri) => {
            egui::Image::from_uri(uri.clone())
                .maintain_aspect_ratio(true)
                .fit_to_exact_size(thumb.size())
                .paint_at(ui, thumb);
        }
        None => {
            // Never looked at this session, so there is no picture to show.
            // Saying so is better than an empty frame that reads as broken.
            painter.rect_filled(thumb, 6.0, theme.surface_hover);
            painter.text(
                thumb.center(),
                egui::Align2::CENTER_CENTER,
                labels.no_preview,
                egui::TextStyle::Small.resolve(ui.style()),
                theme.text_muted,
            );
        }
    }
    let font = egui::TextStyle::Body.resolve(ui.style());
    let small = egui::TextStyle::Small.resolve(ui.style());
    // The tab's own coloured mark leads the title and subtitle, on the
    // middle line of the two (owner, 2026-11-07).
    let mid = (thumb.bottom() + rect.bottom()) / 2.0;
    let mut text_left = rect.left() + 8.0;
    let mark = egui::Rect::from_center_size(
        egui::pos2(text_left + CARD_ICON / 2.0, mid),
        egui::Vec2::splat(CARD_ICON),
    );
    if let Some(uri) = &t.icon_uri {
        egui::Image::from_uri(uri.clone())
            .fit_to_exact_size(mark.size())
            .paint_at(ui, mark);
        text_left = mark.right() + 8.0;
    } else if !t.icon.is_empty() {
        painter.text(
            mark.center(),
            egui::Align2::CENTER_CENTER,
            &t.icon,
            egui::FontId::proportional(CARD_ICON),
            t.icon_colour.unwrap_or(theme.text_muted),
        );
        text_left = mark.right() + 8.0;
    }
    let room = rect.right() - 8.0 - text_left;
    let (title_y, sub_y) = if t.subtitle.is_empty() {
        (mid, mid)
    } else {
        (mid - 9.0, mid + 9.0)
    };
    // A coloured piece first, as the tab draws it: an API request's
    // method (owner, 2026-11-07). Only the piece is coloured.
    let mut title_left = text_left;
    if let Some((prefix, colour)) = &t.prefix {
        let r = painter.text(
            egui::pos2(title_left, title_y),
            egui::Align2::LEFT_CENTER,
            prefix,
            font.clone(),
            *colour,
        );
        title_left = r.right() + 6.0;
    }
    painter.text(
        egui::pos2(title_left, title_y),
        egui::Align2::LEFT_CENTER,
        elide(
            ui,
            &shown(&t.title),
            &font,
            (rect.right() - 8.0 - title_left).max(0.0),
        ),
        font,
        theme.text,
    );
    if !t.subtitle.is_empty() {
        painter.text(
            egui::pos2(text_left, sub_y),
            egui::Align2::LEFT_CENTER,
            elide(ui, &shown(&t.subtitle), &small, room),
            small,
            theme.text_muted,
        );
    }
    if resp.clicked() {
        clicked = true;
    }
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &t.title));
    clicked
}

/// Cut a label to the width it has. A painter lays nothing out itself.
fn elide(ui: &egui::Ui, text: &str, font: &egui::FontId, width: f32) -> String {
    let full = ui
        .painter()
        .layout_no_wrap(text.to_string(), font.clone(), egui::Color32::WHITE);
    if full.size().x <= width || text.is_empty() {
        return text.to_string();
    }
    let keep = ((width / full.size().x) * text.chars().count() as f32).floor() as usize;
    let mut s: String = text.chars().take(keep.saturating_sub(1).max(1)).collect();
    s.push('…');
    s
}

/// A line of the summary above the grid: a count and what it counts.
pub fn stat(ui: &mut egui::Ui, theme: &Theme, value: &str, label: &str) {
    ui.vertical(|ui| {
        ui.label(egui::RichText::new(value).size(22.0).strong());
        ui.label(
            egui::RichText::new(label)
                .size(11.0)
                .color(theme.text_muted),
        );
    });
    ui.add_space(18.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(shapes: &[egui::epaint::ClippedShape]) -> Vec<(String, egui::Rect, egui::Color32)> {
        fn walk(shape: &egui::Shape, out: &mut Vec<(String, egui::Rect, egui::Color32)>) {
            match shape {
                egui::Shape::Text(t) => out.push((
                    t.galley.text().to_string(),
                    egui::Rect::from_min_size(t.pos, t.galley.size()),
                    t.override_text_color.unwrap_or(t.fallback_color),
                )),
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                _ => {}
            }
        }
        let mut out = Vec::new();
        shapes.iter().for_each(|c| walk(&c.shape, &mut out));
        out
    }

    /// An Open Here card leads with its tab's coloured mark, on the
    /// middle line of the title and subtitle (owner, 2026-11-07).
    #[test]
    fn an_open_here_card_wears_its_tabs_mark_between_its_two_lines() {
        let theme = Theme::dark();
        let red = egui::Color32::from_rgb(220, 40, 40);
        let tabs = [TabInfo {
            id: 1,
            title: "Orders".into(),
            subtitle: "MySQL".into(),
            icon: "M".into(),
            icon_colour: Some(red),
            ..Default::default()
        }];
        let labels = DashboardLabels {
            open_heading: "Open Here",
            nothing_open: "",
            no_preview: "Not opened yet",
        };
        let ctx = egui::Context::default();
        let out = ctx.run_ui(egui::RawInput::default(), |ui| {
            open_tabs(ui, &theme, &tabs, &labels);
        });
        let t = texts(&out.shapes);
        let find = |s: &str| t.iter().find(|(x, _, _)| x == s).cloned().expect(s);
        let (_, mark, colour) = find("M");
        let (_, title, _) = find("Orders");
        let (_, sub, _) = find("MySQL");
        assert_eq!(colour, red);
        assert!(mark.right() < title.left(), "the mark leads the title");
        let mid = (title.center().y + sub.center().y) / 2.0;
        assert!(
            (mark.center().y - mid).abs() < 3.0,
            "mark at {} vs {mid}",
            mark.center().y
        );
    }

    /// A request's coloured method leads its card's title, as on its tab;
    /// the title keeps the normal text colour (owner, 2026-11-07).
    #[test]
    fn an_open_here_card_shows_the_tabs_coloured_method() {
        let theme = Theme::dark();
        let green = egui::Color32::from_rgb(40, 200, 90);
        let tabs = [TabInfo {
            id: 1,
            title: "New Request".into(),
            icon: "M".into(),
            prefix: Some(("GET".into(), green)),
            ..Default::default()
        }];
        let labels = DashboardLabels {
            open_heading: "Open Here",
            nothing_open: "",
            no_preview: "Not opened yet",
        };
        let ctx = egui::Context::default();
        let out = ctx.run_ui(egui::RawInput::default(), |ui| {
            open_tabs(ui, &theme, &tabs, &labels);
        });
        let t = texts(&out.shapes);
        let find = |s: &str| t.iter().find(|(x, _, _)| x == s).cloned().expect(s);
        let (_, method, colour) = find("GET");
        let (_, title, title_colour) = find("New Request");
        assert_eq!(colour, green);
        assert_eq!(title_colour, theme.text);
        assert!(method.right() < title.left());
        assert!((method.center().y - title.center().y).abs() < 1.0);
    }

    /// The filled circles a frame drew, with their centre and colour.
    fn dots(shapes: &[egui::epaint::ClippedShape]) -> Vec<(egui::Pos2, egui::Color32)> {
        fn walk(shape: &egui::Shape, out: &mut Vec<(egui::Pos2, egui::Color32)>) {
            match shape {
                egui::Shape::Circle(c) => out.push((c.center, c.fill)),
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                _ => {}
            }
        }
        let mut out = Vec::new();
        shapes.iter().for_each(|c| walk(&c.shape, &mut out));
        out
    }

    /// A saved card's status (elk.md §8): a dot in its colour and a line
    /// under the detail, on the card that has one; the card beside it has
    /// none, and a dashboard without statuses is drawn as before.
    #[test]
    fn a_card_shows_its_status_under_its_detail() {
        let theme = Theme::dark();
        let labels = DashboardLabels {
            open_heading: "Open Here",
            nothing_open: "Nothing open",
            no_preview: "",
        };
        let page = Page {
            icon: "N",
            title: "NoSQL",
            subtitle: "",
            saved: "Saved Connections",
            empty: "",
            start_here: None,
            salt: "t",
            tabs: &[],
            labels: &labels,
            extra: None,
            entry_menu: None,
        };
        let entries = [
            Entry {
                id: "es".into(),
                name: "Bench Search".into(),
                detail: "127.0.0.1:9200".into(),
                icon: "E".into(),
                image: None,
                tint: None,
            },
            Entry {
                id: "mongo".into(),
                name: "Orders".into(),
                detail: "127.0.0.1:27017".into(),
                icon: "M".into(),
                image: None,
                tint: None,
            },
        ];
        let statuses = std::collections::HashMap::from([(
            "es".to_string(),
            CardStatus {
                colour: theme.warning,
                text: "Yellow · 1 node · 3 unassigned".into(),
            },
        )]);
        let draw = |statuses: Option<&std::collections::HashMap<String, CardStatus>>| {
            let ctx = egui::Context::default();
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200.0, 800.0),
                )),
                ..Default::default()
            };
            let out = ctx.run_ui(input, |ui| {
                saved_dashboard_with_status(ui, &theme, &page, &[], &[], &entries, statuses);
            });
            (texts(&out.shapes), dots(&out.shapes))
        };
        let (t, d) = draw(Some(&statuses));
        let find = |s: &str| t.iter().find(|(x, _, _)| x == s).cloned().expect(s);
        let (_, detail, _) = find("127.0.0.1:9200");
        let (_, line, colour) = find("Yellow · 1 node · 3 unassigned");
        assert_eq!(colour, theme.text_muted);
        assert!(
            line.top() >= detail.bottom(),
            "the status is under the detail"
        );
        let dot = d
            .iter()
            .find(|(_, c)| *c == theme.warning)
            .expect("the status's dot");
        assert!(dot.0.x < line.left() && (dot.0.y - line.center().y).abs() < 2.0);
        // The other card has no status of its own.
        assert_eq!(
            t.iter()
                .filter(|(x, _, _)| x.contains("unassigned"))
                .count(),
            1
        );
        assert_eq!(d.iter().filter(|(_, c)| *c == theme.warning).count(), 1);

        // Fixed expectations of where everything is (review of 2026-12-04:
        // the first test compared the page with itself). Cards are the
        // grid's cell-wide rects stroked in the border colour, in order.
        let cards = |shapes: &[egui::epaint::ClippedShape]| {
            fn walk(shape: &egui::Shape, border: egui::Color32, out: &mut Vec<egui::Rect>) {
                match shape {
                    egui::Shape::Rect(r)
                        if r.stroke.color == border
                            && r.stroke.width == 1.0
                            && (r.rect.width() - CELL_WIDTH).abs() < 0.5 =>
                    {
                        out.push(r.rect)
                    }
                    egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, border, out)),
                    _ => {}
                }
            }
            let mut out = Vec::new();
            shapes
                .iter()
                .for_each(|c| walk(&c.shape, theme.border, &mut out));
            out
        };
        let run = |with: Option<&std::collections::HashMap<String, CardStatus>>| {
            let ctx = egui::Context::default();
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200.0, 800.0),
                )),
                ..Default::default()
            };
            let out = ctx.run_ui(input, |ui| match with {
                Some(st) => {
                    saved_dashboard_with_status(ui, &theme, &page, &[], &[], &entries, Some(st));
                }
                None => {
                    saved_dashboard(ui, &theme, &page, &[], &[], &entries);
                }
            });
            (texts(&out.shapes), cards(&out.shapes))
        };
        let at = |t: &[(String, egui::Rect, egui::Color32)], s: &str| {
            t.iter().find(|(x, _, _)| x == s).expect(s).1
        };

        // With statuses: every card 66 px, the status card's three lines
        // and its mark on their middle, the other card's two lines centred.
        let (t, rects) = run(Some(&statuses));
        assert_eq!(rects.len(), 2);
        let (es, mongo) = (rects[0], rects[1]);
        assert_eq!((es.height(), mongo.height()), (66.0, 66.0));
        assert!(
            (at(&t, "Bench Search").top() - es.top() - 8.0).abs() < 0.5,
            "{}",
            at(&t, "Bench Search").top() - es.top()
        );
        assert!(
            (at(&t, "127.0.0.1:9200").top() - es.top() - 28.0).abs() < 0.5,
            "{}",
            at(&t, "127.0.0.1:9200").top() - es.top()
        );
        let line = at(&t, "Yellow · 1 node · 3 unassigned");
        assert!(line.top() - es.top() >= 46.0 && line.bottom() <= es.bottom() - 2.0);
        assert!((at(&t, "E").center().y - es.center().y).abs() < 1.0);
        assert!(
            (at(&t, "Orders").top() - mongo.top() - 16.0).abs() < 0.5,
            "{}",
            at(&t, "Orders").top() - mongo.top()
        );
        assert!(
            (at(&t, "127.0.0.1:27017").top() - mongo.top() - 36.0).abs() < 0.5,
            "{}",
            at(&t, "127.0.0.1:27017").top() - mongo.top()
        );
        assert!((at(&t, "M").center().y - mongo.center().y).abs() < 1.0);

        // Without: 50 px cards, the lines where they always were.
        let (plain, rects) = run(None);
        assert_eq!(rects.len(), 2);
        assert_eq!((rects[0].height(), rects[1].height()), (50.0, 50.0));
        assert!(
            (at(&plain, "Bench Search").top() - rects[0].top() - 8.0).abs() < 0.5,
            "{}",
            at(&plain, "Bench Search").top() - rects[0].top()
        );
        assert!(
            (at(&plain, "127.0.0.1:9200").top() - rects[0].top() - 28.0).abs() < 0.5,
            "{}",
            at(&plain, "127.0.0.1:9200").top() - rects[0].top()
        );
        assert!((at(&plain, "E").center().y - rects[0].center().y).abs() < 1.0);
        assert!(!plain.iter().any(|(x, _, _)| x.contains("unassigned")));
    }

    /// What a figures row drew: each text with its rect and the colour it
    /// was laid out in, and the rounded boxes in order.
    #[allow(clippy::type_complexity)] // a test's own view of one frame
    fn figures_row(
        theme: &Theme,
        figures: &[Stat<'_>],
    ) -> (Vec<(String, egui::Rect, egui::Color32)>, Vec<egui::Rect>) {
        fn walk(
            shape: &egui::Shape,
            border: egui::Color32,
            texts: &mut Vec<(String, egui::Rect, egui::Color32)>,
            boxes: &mut Vec<egui::Rect>,
        ) {
            match shape {
                egui::Shape::Text(t) => texts.push((
                    t.galley.text().to_string(),
                    egui::Rect::from_min_size(t.pos, t.galley.size()),
                    t.galley.job.sections[0].format.color,
                )),
                egui::Shape::Rect(r)
                    if r.stroke.color == border
                        && r.corner_radius == egui::CornerRadius::same(10) =>
                {
                    boxes.push(r.rect)
                }
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, border, texts, boxes)),
                _ => {}
            }
        }
        let ctx = egui::Context::default();
        crate::icons::install_image_loaders(&ctx);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 800.0),
            )),
            ..Default::default()
        };
        let out = ctx.run_ui(input, |ui| stats(ui, theme, figures));
        let (mut texts, mut boxes) = (Vec::new(), Vec::new());
        out.shapes
            .iter()
            .for_each(|c| walk(&c.shape, theme.border, &mut texts, &mut boxes));
        (texts, boxes)
    }

    /// A figure without a picture wears its glyph in the palette colour of
    /// its place in the row, not the one accent, so the row is
    /// multi-coloured and two neighbours never match (CR-0106).
    #[test]
    fn a_figure_without_a_picture_wears_its_positions_palette_colour() {
        let theme = Theme::dark();
        let figure = |icon, label| Stat {
            icon,
            value: "7",
            label,
            picture: None,
        };
        let (texts, boxes) = figures_row(
            &theme,
            &[
                figure("A", "Servers"),
                figure("B", "Running"),
                figure("C", "Open Tabs"),
            ],
        );
        assert_eq!(boxes.len(), 3);
        let colour = |s: &str| texts.iter().find(|(x, _, _)| x == s).expect(s).2;
        for (i, glyph) in ["A", "B", "C"].into_iter().enumerate() {
            assert_eq!(colour(glyph), crate::palette8::by_index(i), "{glyph}");
            assert_ne!(colour(glyph), theme.accent, "{glyph} is not the accent");
        }
        assert_ne!(colour("A"), colour("B"));
        assert_ne!(colour("B"), colour("C"));
        // The label keeps the muted text colour: only the mark is coloured.
        assert_eq!(colour("Servers"), theme.text_muted);
    }

    /// With pictures the boxes stay equals and each label stays inside its
    /// own box - the measured width is the drawn one - and a glyph between
    /// two pictures still takes the colour of its place in the row (CR-0106).
    #[test]
    fn a_pictured_row_keeps_its_boxes_equal() {
        let theme = Theme::dark();
        let note = picture(true, "note");
        assert!(note.is_some(), "note is bundled");
        assert!(picture(false, "note").is_none(), "Material off: the glyph");
        assert!(picture(true, "no-such-picture").is_none());
        let figure = |icon, value, label, picture| Stat {
            icon,
            value,
            label,
            picture,
        };
        let (texts, boxes) = figures_row(
            &theme,
            &[
                figure("A", "3", "Folders", picture(true, "folder-base")),
                figure("B", "1204", "Notes Waiting To Be Read", None),
                figure("C", "7", "Open Tabs", note),
            ],
        );
        assert_eq!(boxes.len(), 3);
        for b in &boxes[1..] {
            assert!(
                (b.width() - boxes[0].width()).abs() < 0.5,
                "{} vs {}",
                b.width(),
                boxes[0].width()
            );
        }
        let find = |s: &str| texts.iter().find(|(x, _, _)| x == s).cloned();
        // A picture is drawn in place of its glyph.
        assert!(find("A").is_none() && find("C").is_none());
        assert_eq!(find("B").expect("B").2, crate::palette8::by_index(1));
        for (label, b) in ["Folders", "Notes Waiting To Be Read", "Open Tabs"]
            .into_iter()
            .zip(&boxes)
        {
            let rect = find(label).expect(label).1;
            assert!(
                rect.left() >= b.left() + 16.0 - 0.5 && rect.right() <= b.right() - 16.0 + 0.5,
                "{label}: {rect:?} in {b:?}"
            );
        }
    }
}
