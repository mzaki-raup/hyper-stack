//! The minimap (editor.md §4.5): the file in small at the editor's right
//! edge. It is one picture, made again when what it shows has changed.

use std::time::{Duration, Instant};

use egui::{Color32, ColorImage, Pos2, Rect, Sense, TextureHandle, TextureOptions, Vec2};

use crate::buffer::Buffer;
use crate::highlight::Colours;
use crate::view::EditorTheme;

/// How wide it is, a character a point.
pub(crate) const WIDTH: f32 = 100.0;
/// A narrower editor has none.
pub(crate) const MIN_EDITOR_WIDTH: f32 = 520.0;
/// A row's height, the last point of it left free.
const ROW: usize = 3;
/// What asking for colours may take of a frame; the rest comes with the next.
const FRAME_BUDGET: Duration = Duration::from_millis(3);

/// What is in sight, in rows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Sight {
    pub rows: f32,
    /// The first row in the editor, and how many it shows.
    pub first: f32,
    pub shown: f32,
    /// How many fit in the minimap.
    pub fit: f32,
}

impl Sight {
    /// The last place the editor can scroll to. It can go one row past the
    /// end of the text.
    fn end(self) -> f32 {
        (self.rows + 1.0 - self.shown).max(0.0)
    }

    /// How much of the minimap's own scrolling goes with a row of the
    /// editor's: it reaches its end together with the text.
    fn along(self) -> f32 {
        if self.end() <= 0.0 {
            return 0.0;
        }
        (self.rows - self.fit).max(0.0) / self.end()
    }

    /// The first row in the minimap.
    fn top(self) -> f32 {
        (self.first * self.along()).round()
    }

    /// Where to scroll so that the row under `y` is in the middle.
    fn centred_at(self, y: f32) -> f32 {
        let row = (self.top() + y / ROW as f32).min(self.rows);
        (row - self.shown / 2.0).clamp(0.0, self.end())
    }

    /// Where to scroll so that the frame moves by `dy`.
    fn dragged(self, dy: f32) -> f32 {
        let pace = ROW as f32 * (1.0 - self.along());
        if pace <= 0.0 {
            return self.first;
        }
        (self.first + dy / pace).clamp(0.0, self.end())
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Key {
    text: u64,
    folds: u64,
    colours: u64,
    dark: bool,
    top: usize,
    fit: usize,
}

pub(crate) struct Minimap {
    id: egui::Id,
    picture: Option<TextureHandle>,
    key: Option<Key>,
    /// Lines still wait for their colours.
    unfinished: bool,
    #[cfg(test)]
    pub(crate) made: usize,
    #[cfg(test)]
    pub(crate) first: f32,
}

impl Minimap {
    pub(crate) fn new(id: egui::Id) -> Self {
        Self {
            id,
            picture: None,
            key: None,
            unfinished: false,
            #[cfg(test)]
            made: 0,
            #[cfg(test)]
            first: 0.0,
        }
    }

    /// Draw it in `rect`; the row to scroll the editor to when it was
    /// clicked or dragged.
    pub(crate) fn show(
        &mut self,
        ui: &egui::Ui,
        rect: Rect,
        sight: Sight,
        buf: &Buffer,
        colours: &mut dyn Colours,
        theme: &EditorTheme,
    ) -> Option<f32> {
        #[cfg(test)]
        {
            self.first = sight.first;
        }
        let key = Key {
            text: buf.version(),
            folds: buf.folds_stamp(),
            colours: colours.stamp(),
            dark: theme.dark,
            top: sight.top() as usize,
            fit: sight.fit as usize,
        };
        if self.unfinished || self.key.as_ref() != Some(&key) {
            let (image, done) = picture(buf, colours, theme, key.top, key.fit);
            match &mut self.picture {
                Some(t) => t.set(image, TextureOptions::LINEAR),
                None => {
                    let made = ui
                        .ctx()
                        .load_texture("minimap", image, TextureOptions::LINEAR);
                    self.picture = Some(made);
                }
            }
            self.unfinished = !done;
            self.key = Some(key);
            #[cfg(test)]
            {
                self.made += 1;
            }
        }
        if self.unfinished {
            ui.ctx().request_repaint();
        }
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, theme.background);
        if let Some(t) = &self.picture {
            let at = Rect::from_min_size(rect.min, t.size_vec2());
            let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
            painter.image(t.id(), at, uv, Color32::WHITE);
        }
        let answer = ui.interact(rect, self.id, Sense::click_and_drag());
        let y = (sight.first - sight.top()) * ROW as f32;
        let frame = Rect::from_min_size(
            rect.min + Vec2::new(0.0, y),
            Vec2::new(rect.width(), sight.shown.min(sight.rows) * ROW as f32),
        );
        let strength = if answer.hovered() || answer.dragged() {
            0.30
        } else {
            0.18
        };
        painter.rect_filled(frame, 0.0, theme.gutter_fg.gamma_multiply(strength));
        painter.vline(
            rect.left(),
            rect.y_range(),
            egui::Stroke::new(1.0, theme.gutter_bg),
        );
        let at = answer.interact_pointer_pos()?;
        if answer.dragged() && frame.expand(ROW as f32).contains(at - answer.drag_delta()) {
            Some(sight.dragged(answer.drag_delta().y))
        } else if answer.clicked() || answer.drag_started() {
            Some(sight.centred_at(at.y - rect.top()))
        } else {
            None
        }
    }
}

/// The rows from `top` on, a character a point, and whether every line had
/// its colours asked for in time.
fn picture(
    buf: &Buffer,
    colours: &mut dyn Colours,
    theme: &EditorTheme,
    top: usize,
    fit: usize,
) -> (ColorImage, bool) {
    let wide = WIDTH as usize;
    let mut image = ColorImage::filled([wide, (fit * ROW).max(1)], Color32::TRANSPARENT);
    let until = Instant::now() + FRAME_BUDGET;
    let mut done = true;
    for i in 0..fit.min(buf.rows().saturating_sub(top)) {
        let line = buf.line_at(top + i);
        let spans = if Instant::now() < until {
            colours.spans(buf, line)
        } else {
            done = false;
            Vec::new()
        };
        let mut spans = spans.iter().peekable();
        for (col, c) in buf.rope().line(line).chars().take(wide).enumerate() {
            if c.is_whitespace() {
                continue;
            }
            while spans.peek().is_some_and(|s| s.end <= col) {
                spans.next();
            }
            let ink = match spans.peek() {
                Some(s) if s.start <= col => s.fg,
                _ => theme.text,
            };
            for y in 0..ROW - 1 {
                image[(col, i * ROW + y)] = ink.gamma_multiply(0.6);
            }
        }
    }
    (image, done)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cursor::Cursors;
    use crate::languages;
    use crate::view::EditorView;

    #[test]
    fn a_click_brings_the_row_under_it_to_the_middle() {
        // All of it in sight of the minimap.
        let short = Sight {
            rows: 100.0,
            first: 0.0,
            shown: 20.0,
            fit: 200.0,
        };
        assert_eq!(short.top(), 0.0);
        assert_eq!(short.centred_at(150.0), 40.0);
        assert_eq!(short.centred_at(0.0), 0.0);
        assert_eq!(short.centred_at(599.0), 81.0, "below the text: its end");
        // A long one goes along with the text, and ends with it.
        let long = Sight {
            rows: 10_000.0,
            ..short
        };
        assert_eq!(long.top(), 0.0);
        assert_eq!(long.centred_at(300.0), 90.0);
        let at_end = Sight {
            first: long.end(),
            ..long
        };
        assert_eq!(at_end.top(), 9_800.0);
    }

    #[test]
    fn the_frame_follows_the_mouse() {
        for rows in [100.0, 10_000.0] {
            let s = Sight {
                rows,
                first: 30.0,
                shown: 20.0,
                fit: 200.0,
            };
            let y = |s: &Sight| (s.first - s.first * s.along()) * ROW as f32;
            let to = Sight {
                first: s.dragged(24.0),
                ..s
            };
            assert!((y(&to) - y(&s) - 24.0).abs() < 0.01, "{rows} rows");
            assert_eq!(s.dragged(-10_000.0), 0.0);
            assert_eq!(s.dragged(10_000.0), s.end());
        }
        let all_in_sight = Sight {
            rows: 5.0,
            first: 0.0,
            shown: 20.0,
            fit: 200.0,
        };
        assert_eq!(all_in_sight.dragged(9.0), 0.0);
        assert_eq!(all_in_sight.centred_at(9.0), 0.0);
    }

    struct Shown {
        ctx: egui::Context,
        view: EditorView,
        cursors: Cursors,
    }

    impl Shown {
        fn new() -> Self {
            let ctx = egui::Context::default();
            hs_ui::icons::install_fonts(&ctx);
            let language = languages::detect("a.txt");
            let mut view = EditorView::new(egui::Id::new("t"), language, true, 13.0);
            view.minimap = true;
            Self {
                ctx,
                view,
                cursors: Cursors::default(),
            }
        }

        fn frame(&mut self, buf: &mut Buffer, width: f32) {
            self.frame_with(buf, width, Vec::new());
        }

        fn frame_with(&mut self, buf: &mut Buffer, width: f32, events: Vec<egui::Event>) {
            let size = egui::vec2(width, 600.0);
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                events,
                ..Default::default()
            };
            let _ = self.ctx.run_ui(input, |ui| {
                self.view
                    .show(ui, buf, &mut self.cursors, &EditorTheme::dark());
            });
        }
    }

    #[test]
    fn the_picture_is_made_again_for_a_change_and_not_for_a_frame() {
        let mut s = Shown::new();
        let mut buf = Buffer::from_text(&"some text\n".repeat(100_000));
        // The fonts and the scroll area settle first.
        for _ in 0..5 {
            s.frame(&mut buf, 1_000.0);
        }
        let made = s.view.minimap_made();
        assert!(made > 0);
        for _ in 0..5 {
            s.frame(&mut buf, 1_000.0);
        }
        assert_eq!(s.view.minimap_made(), made);
        let edits = [(0, 4, "other".to_string())];
        s.view.apply_edits(&mut buf, &mut s.cursors, &edits, None);
        s.frame(&mut buf, 1_000.0);
        assert_eq!(s.view.minimap_made(), made + 1);
        buf.fold(&[(1, 5)]);
        s.frame(&mut buf, 1_000.0);
        assert_eq!(s.view.minimap_made(), made + 2);
        // In a narrow editor there is none.
        buf.unfold_all();
        s.frame(&mut buf, 400.0);
        assert_eq!(s.view.minimap_made(), made + 2);
    }

    /// As a mouse does it: the text goes along while the button is down.
    #[test]
    fn a_drag_of_the_frame_scrolls_the_text() {
        use egui::{Event, Modifiers, PointerButton};
        let mut s = Shown::new();
        let mut buf = Buffer::from_text(&"some text\n".repeat(10_000));
        for _ in 0..5 {
            s.frame(&mut buf, 1_000.0);
        }
        let press = |y: f32, pressed: bool| Event::PointerButton {
            pos: Pos2::new(950.0, y),
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let to = |y: f32| Event::PointerMoved(Pos2::new(950.0, y));
        assert_eq!(s.view.minimap_first(), 0.0);
        s.frame_with(&mut buf, 1_000.0, vec![to(20.0), press(20.0, true)]);
        for y in [38.0, 56.0, 74.0, 92.0, 110.0, 200.0, 290.0] {
            s.frame_with(&mut buf, 1_000.0, vec![to(y)]);
        }
        s.frame_with(&mut buf, 1_000.0, vec![press(290.0, false)]);
        s.frame(&mut buf, 1_000.0);
        // 270 of the 600 or so points there are, of 10,000 rows.
        let first = s.view.minimap_first();
        assert!((4_400.0..5_400.0).contains(&first), "{first}");
    }

    /// What a picture costs goes by the rows in it, not by the file's.
    #[test]
    fn a_long_files_picture_costs_what_a_short_ones_does() {
        let theme = EditorTheme::dark();
        let cost = |lines: usize| {
            let line = "let total = price * count; // sum\n";
            let buf = Buffer::from_text(&line.repeat(lines));
            let mut colours = crate::highlight::colours(&languages::plain(), true);
            (0..20)
                .map(|_| {
                    let start = Instant::now();
                    picture(&buf, colours.as_mut(), &theme, lines / 2, 200);
                    start.elapsed()
                })
                .min()
                .unwrap_or_default()
        };
        let (short, long) = (cost(1_000), cost(100_000));
        println!("a picture: {short:?} and {long:?}");
        assert!(long < short * 3, "{short:?} and {long:?}");
    }

    #[test]
    fn a_row_is_drawn_as_its_text_is_laid_out() {
        let buf = Buffer::from_text("ab  c\n\n  d\nhidden\nlast");
        let mut colours = crate::highlight::colours(&languages::plain(), true);
        let theme = EditorTheme::dark();
        let inked = |buf: &Buffer, colours: &mut dyn Colours| -> Vec<(usize, usize)> {
            let (image, done) = picture(buf, colours, &theme, 0, 5);
            assert!(done);
            (0..5)
                .flat_map(|row| (0..6).map(move |col| (row, col)))
                .filter(|&(row, col)| image[(col, row * ROW)] != Color32::TRANSPARENT)
                .collect()
        };
        let mut buf = buf;
        let all = inked(&buf, colours.as_mut());
        assert_eq!(all[..4], [(0, 0), (0, 1), (0, 4), (2, 2)]);
        buf.fold(&[(2, 3)]);
        let folded = inked(&buf, colours.as_mut());
        assert_eq!(folded[4..], [(3, 0), (3, 1), (3, 2), (3, 3)]);
    }
}
