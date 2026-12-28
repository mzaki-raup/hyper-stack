//! Command palette and quick-open (docs/04 §4): one overlay, fuzzy-ranked
//! items from any provider, keyboard-driven.

use egui::{Align2, Color32, CornerRadius, Key, Vec2};
use hs_core::presentation::shown;

use crate::theme::Theme;

#[derive(Debug, Clone)]
pub struct PaletteItem {
    pub id: String,
    pub title: String,
    pub subtitle: Option<String>,
    pub icon: Option<String>,
    pub shortcut: Option<String>,
    /// A picture drawn instead of [`PaletteItem::icon`]: the Material
    /// icon of a file or kind, or a product's logo, when Material icons
    /// are on (CR-0066).
    pub image: Option<egui::ImageSource<'static>>,
    /// The glyph's colour: an activity's rail colour while Coloured
    /// Activity Icons is on, a product's colour for a connection. `None`
    /// draws it muted (CR-0066).
    pub colour: Option<egui::Color32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaletteMode {
    Commands,
    QuickOpen,
    /// Search Everywhere: files and actions in one list, narrowed by the
    /// tabs above the field ([`PaletteState::tab`]) (FEAT-0182).
    Everywhere,
}

#[derive(Debug, Clone)]
pub struct PaletteState {
    pub open: bool,
    pub mode: PaletteMode,
    pub query: String,
    pub selected: usize,
    /// The tab of [`PaletteMode::Everywhere`] in front: the caller hands
    /// [`show`] the items of this tab.
    pub tab: usize,
    /// The overlay's own id. A second list that can be open while the
    /// app's palette is (the Editor's Recent Files) takes another, or the
    /// two are drawn as one area.
    pub area: &'static str,
    just_opened: bool,
    /// Suppress the outside-click handler on the same frame that opened the
    /// popup (for example, a click on the Quick Open toolbar button).
    opened_this_frame: bool,
    /// The rows shown, best first, with their matched characters, and the
    /// hash of the query and list they were ranked for.
    ranked: Option<(u64, Ranked)>,
}

type Ranked = std::sync::Arc<Vec<(usize, Vec<usize>)>>;

impl Default for PaletteState {
    fn default() -> Self {
        Self {
            open: false,
            mode: PaletteMode::Commands,
            query: String::new(),
            selected: 0,
            tab: 0,
            area: "hs-palette",
            just_opened: false,
            opened_this_frame: false,
            ranked: None,
        }
    }
}

impl PaletteState {
    pub fn open(&mut self, mode: PaletteMode) {
        self.open = true;
        self.mode = mode;
        self.query.clear();
        self.selected = 0;
        self.tab = 0;
        self.just_opened = true;
        self.opened_this_frame = true;
    }
    pub fn close(&mut self) {
        self.open = false;
    }
    pub fn toggle(&mut self, mode: PaletteMode) {
        if self.open && self.mode == mode {
            self.close()
        } else {
            self.open(mode)
        }
    }
}

pub struct PaletteLabels {
    pub placeholder_commands: String,
    pub placeholder_quick_open: String,
    pub placeholder_everywhere: String,
    /// The tabs of Search Everywhere, in order (All, Files, Saved, Actions).
    pub everywhere_tabs: Vec<String>,
    pub no_results: String,
}

/// Draw the palette. Returns the id of the chosen item, if any, this frame.
pub fn show(
    ctx: &egui::Context,
    theme: &Theme,
    state: &mut PaletteState,
    items: &[PaletteItem],
    labels: &PaletteLabels,
) -> Option<String> {
    if !state.open {
        return None;
    }
    let mut chosen = None;
    // Ranked again only when the query or the list changes: the list can
    // hold thousands of saved items (FEAT-0224).
    let key = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        state.query.hash(&mut h);
        for i in items {
            (&i.title, &i.subtitle).hash(&mut h);
        }
        h.finish()
    };
    let ranked = match state.ranked.take() {
        Some((k, ranked)) if k == key => ranked,
        _ => {
            let refs: Vec<(&str, Option<&str>)> = items
                .iter()
                .map(|i| (i.title.as_str(), i.subtitle.as_deref()))
                .collect();
            let best: Vec<(usize, Vec<usize>)> = hs_core::fuzzy::rank(&state.query, &refs)
                .into_iter()
                .take(60)
                .map(|m| (m.index, m.positions))
                .collect();
            std::sync::Arc::new(best)
        }
    };
    state.ranked = Some((key, ranked.clone()));
    if state.selected >= ranked.len() {
        state.selected = ranked.len().saturating_sub(1);
    }

    // Keyboard handling before drawing so the selection moves this frame.
    let (esc, enter, down, up) = ctx.input_mut(|i| {
        (
            i.consume_key(egui::Modifiers::NONE, Key::Escape),
            i.consume_key(egui::Modifiers::NONE, Key::Enter),
            i.consume_key(egui::Modifiers::NONE, Key::ArrowDown),
            i.consume_key(egui::Modifiers::NONE, Key::ArrowUp),
        )
    });
    if esc {
        state.close();
        return None;
    }
    if state.mode == PaletteMode::Everywhere && !labels.everywhere_tabs.is_empty() {
        // Tab turns the tabs; left to the field it would move the focus.
        let n = labels.everywhere_tabs.len();
        // Shift+Tab is asked for first: a pattern with no modifiers takes
        // a shifted key too.
        let (prev, next) = ctx.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::SHIFT, Key::Tab),
                i.consume_key(egui::Modifiers::NONE, Key::Tab),
            )
        });
        if next {
            state.tab = (state.tab + 1) % n;
        } else if prev {
            state.tab = (state.tab + n - 1) % n;
        }
        if next || prev {
            state.selected = 0;
        }
    }
    if down && !ranked.is_empty() {
        state.selected = (state.selected + 1) % ranked.len();
    }
    if up && !ranked.is_empty() {
        state.selected = (state.selected + ranked.len() - 1) % ranked.len();
    }
    if enter {
        if let Some((idx, _)) = ranked.get(state.selected) {
            chosen = Some(items[*idx].id.clone());
        }
        state.close();
        return chosen;
    }

    let screen = ctx.content_rect();
    let width = (screen.width() * 0.6)
        .clamp(360.0, 720.0)
        .min(screen.width() - 24.0);
    let area = egui::Area::new(egui::Id::new(state.area))
        .order(egui::Order::Foreground)
        .anchor(Align2::CENTER_TOP, Vec2::new(0.0, 80.0))
        .interactable(true);
    let response = area.show(ctx, |ui| {
        egui::Frame::new()
            .fill(theme.panel_bg)
            .stroke(egui::Stroke::new(1.0, theme.border))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(egui::Margin::same(8))
            .shadow(egui::epaint::Shadow {
                offset: [0, 4],
                blur: 16,
                spread: 0,
                color: Color32::from_black_alpha(90),
            })
            .show(ui, |ui| {
                ui.set_width(width);
                if state.mode == PaletteMode::Everywhere && !labels.everywhere_tabs.is_empty() {
                    let tabs: Vec<&str> =
                        labels.everywhere_tabs.iter().map(String::as_str).collect();
                    if let Some(i) = crate::tabs::segmented(ui, theme, &tabs, &[], &[], state.tab) {
                        state.tab = i;
                        state.selected = 0;
                        // The click took the focus from the field.
                        state.just_opened = true;
                    }
                    ui.add_space(6.0);
                }
                let placeholder = match state.mode {
                    PaletteMode::Commands => &labels.placeholder_commands,
                    PaletteMode::QuickOpen => &labels.placeholder_quick_open,
                    PaletteMode::Everywhere => &labels.placeholder_everywhere,
                };
                let edit = egui::TextEdit::singleline(&mut state.query)
                    .hint_text(placeholder.as_str())
                    .desired_width(f32::INFINITY)
                    .font(egui::TextStyle::Heading);
                let r = ui.add(edit);
                if state.just_opened {
                    r.request_focus();
                    state.just_opened = false;
                }
                if r.has_focus() {
                    // Tab turns the tabs; it does not take the keyboard
                    // out of the field.
                    ui.memory_mut(|m| {
                        m.set_focus_lock_filter(
                            r.id,
                            egui::EventFilter {
                                tab: true,
                                ..Default::default()
                            },
                        );
                    });
                }
                if r.changed() {
                    state.selected = 0;
                }
                ui.add_space(6.0);
                if ranked.is_empty() {
                    ui.colored_label(theme.text_muted, &labels.no_results);
                    return;
                }
                // As tall as its rows, to 400: left to the room the popup
                // had last frame it never grows back from a narrow query
                // (BUG-0173).
                egui::ScrollArea::vertical()
                    .max_height(400.0)
                    .min_scrolled_height(400.0)
                    .show(ui, |ui| {
                        for (row, (idx, positions)) in ranked.iter().enumerate() {
                            let item = &items[*idx];
                            let selected = row == state.selected;
                            let (rect, resp) = ui.allocate_exact_size(
                                Vec2::new(ui.available_width(), 30.0),
                                egui::Sense::click(),
                            );
                            if selected {
                                ui.painter().rect_filled(
                                    rect,
                                    CornerRadius::same(4),
                                    theme.accent.linear_multiply(0.3),
                                );
                                ui.scroll_to_rect(rect, None);
                            } else if resp.hovered() {
                                ui.painter().rect_filled(
                                    rect,
                                    CornerRadius::same(4),
                                    theme.surface_hover,
                                );
                            }
                            let mut x = rect.left() + 8.0;
                            let font = egui::FontId::proportional(14.0);
                            if let Some(src) = &item.image {
                                let r = egui::Rect::from_center_size(
                                    egui::pos2(x + 8.0, rect.center().y),
                                    egui::vec2(16.0, 16.0),
                                );
                                egui::Image::new(src.clone()).paint_at(ui, r);
                            } else if let Some(icon) = &item.icon {
                                ui.painter().text(
                                    egui::pos2(x, rect.center().y),
                                    Align2::LEFT_CENTER,
                                    icon,
                                    font.clone(),
                                    item.colour.unwrap_or(theme.text_muted),
                                );
                            }
                            // The glyph's slot is kept on every row, so a row
                            // with neither icon nor image still lines up.
                            x += 24.0;
                            // Title with matched characters highlighted.
                            let mut job = egui::text::LayoutJob::default();
                            let title = shown(&item.title);
                            for (byte, ch) in title.char_indices() {
                                // The matched places are those of the title
                                // as it is, not as it is masked.
                                let hit = title == item.title && positions.contains(&byte);
                                job.append(
                                    &ch.to_string(),
                                    0.0,
                                    egui::TextFormat {
                                        font_id: font.clone(),
                                        color: if hit { theme.accent } else { theme.text },
                                        ..Default::default()
                                    },
                                );
                            }
                            let galley = ui.painter().layout_job(job);
                            let text_y = rect.center().y - galley.size().y / 2.0;
                            ui.painter()
                                .galley(egui::pos2(x, text_y), galley.clone(), theme.text);
                            x += galley.size().x + 10.0;
                            if let Some(sub) = &item.subtitle {
                                ui.painter().text(
                                    egui::pos2(x, rect.center().y),
                                    Align2::LEFT_CENTER,
                                    shown(sub),
                                    egui::FontId::proportional(12.0),
                                    theme.text_muted,
                                );
                            }
                            if let Some(sc) = &item.shortcut {
                                ui.painter().text(
                                    egui::pos2(rect.right() - 8.0, rect.center().y),
                                    Align2::RIGHT_CENTER,
                                    sc,
                                    egui::FontId::monospace(12.0),
                                    theme.text_muted,
                                );
                            }
                            if resp.clicked() {
                                chosen = Some(item.id.clone());
                            }
                        }
                    });
            });
    });
    let just_opened = std::mem::take(&mut state.opened_this_frame);
    if !just_opened
        && response.response.clicked_elsewhere()
        && !ctx.input(|i| {
            i.pointer.any_pressed()
                && response
                    .response
                    .rect
                    .contains(i.pointer.interact_pos().unwrap_or_default())
        })
    {
        state.close();
    }
    if chosen.is_some() {
        state.close();
    }
    chosen
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    #[derive(Default)]
    struct State {
        palette: PaletteState,
    }

    #[test]
    fn opening_quick_open_from_a_button_does_not_close_on_the_same_click() {
        let theme = Theme::dark();
        let labels = PaletteLabels {
            placeholder_commands: "Type a command…".into(),
            placeholder_quick_open: "Quick Open".into(),
            placeholder_everywhere: "Search everywhere".into(),
            everywhere_tabs: vec!["All".into(), "Files".into(), "Actions".into()],
            no_results: "Nothing matches.".into(),
        };
        let items = [PaletteItem {
            id: "open:editor".into(),
            title: "Editor".into(),
            subtitle: None,
            icon: None,
            shortcut: None,
            image: None,
            colour: None,
        }];
        let mut harness = Harness::new_ui_state(
            |ui, state: &mut State| {
                if ui.button("Quick Open").clicked() {
                    state.palette.open(PaletteMode::QuickOpen);
                }
                show(ui.ctx(), &theme, &mut state.palette, &items, &labels);
            },
            State::default(),
        );
        harness.run();
        harness.get_by_label("Quick Open").click();
        harness.run();
        assert!(harness.state().palette.open);
    }

    /// FEAT-0182: Search Everywhere has tabs, and Tab turns them.
    #[test]
    fn search_everywhere_shows_its_tabs_and_tab_turns_them() {
        let theme = Theme::dark();
        let labels = PaletteLabels {
            placeholder_commands: String::new(),
            placeholder_quick_open: String::new(),
            placeholder_everywhere: "Search everywhere".into(),
            everywhere_tabs: vec!["All".into(), "Files".into(), "Actions".into()],
            no_results: "Nothing matches.".into(),
        };
        let mut state = State::default();
        state.palette.open(PaletteMode::Everywhere);
        let mut harness = Harness::new_ui_state(
            |ui, state: &mut State| {
                show(ui.ctx(), &theme, &mut state.palette, &[], &labels);
            },
            state,
        );
        harness.run();
        harness.get_by_label("Files");
        harness.get_by_label("Actions");
        harness.key_press(Key::Tab);
        harness.run();
        assert_eq!(harness.state().palette.tab, 1);
        // Typing still reaches the field after Tab.
        harness.event(egui::Event::Text("po".into()));
        harness.run();
        assert_eq!(harness.state().palette.query, "po");
        harness.key_press_modifiers(egui::Modifiers::SHIFT, Key::Tab);
        harness.run();
        assert_eq!(harness.state().palette.tab, 0);
        // The other modes have no tabs.
        harness.state_mut().palette.open(PaletteMode::Commands);
        harness.run();
        assert!(harness.query_by_label("Files").is_none());
    }

    /// BUG-0173: a list that a query narrowed grows again with the next,
    /// wider one; it kept the height of the narrowest.
    #[test]
    fn the_list_grows_again_after_a_narrow_query() {
        let theme = Theme::dark();
        let labels = PaletteLabels {
            placeholder_commands: String::new(),
            placeholder_quick_open: String::new(),
            placeholder_everywhere: String::new(),
            everywhere_tabs: Vec::new(),
            no_results: "Nothing matches.".into(),
        };
        let items: Vec<PaletteItem> = (0..8)
            .map(|i| PaletteItem {
                id: format!("f{i}"),
                title: if i == 0 {
                    "unique.rs".into()
                } else {
                    "pom.xml".into()
                },
                subtitle: None,
                icon: None,
                shortcut: None,
                image: None,
                colour: None,
            })
            .collect();
        let mut state = State::default();
        state.palette.open(PaletteMode::QuickOpen);
        state.palette.query = "unique".into();
        let mut harness = Harness::builder()
            .with_size(egui::vec2(1200.0, 800.0))
            .build_ui_state(
                |ui, state: &mut State| {
                    show(ui.ctx(), &theme, &mut state.palette, &items, &labels);
                },
                state,
            );
        harness.run();
        let height = |h: &Harness<'_, State>| {
            h.ctx
                .memory(|m| m.area_rect(egui::Id::new("hs-palette")))
                .expect("the list is drawn")
                .height()
        };
        let narrow = height(&harness);
        harness.state_mut().palette.query = "pom".into();
        harness.run();
        let wide = height(&harness);
        // Seven rows where there was one.
        assert!(
            wide >= narrow + 6.0 * 30.0 - 1.0,
            "one row: {narrow}, seven rows: {wide}"
        );
    }
}
