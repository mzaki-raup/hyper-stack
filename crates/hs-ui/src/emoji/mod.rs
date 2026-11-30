//! Colour emoji wherever text is drawn (FEAT-0147, ADR-037).
//!
//! egui cannot draw a colour glyph: a glyph's outline is filled white into
//! the font atlas and tinted with the text colour. So the emoji are painted
//! *over* the text instead, in one place: an egui plugin whose
//! [`egui::plugin::Plugin::output_hook`] is handed every shape of the frame
//! before the backend sees it. It finds the emoji in each text shape, hides
//! the outline glyph under each and adds the colour picture at the same
//! place and clip. Nothing is written per surface - the editor, the
//! terminal, tables, fields, labels and rendered Markdown all draw text
//! through these shapes - and the text, its layout, the caret, selection
//! and copying stay egui's own.

mod raster;
mod segment;

use std::collections::HashMap;
use std::sync::{Arc, Weak};

use egui::{
    Color32, Context, FullOutput, Galley, Mesh, Pos2, Rect, Shape, TextureHandle, TextureOptions,
    Vec2,
    emath::{GuiRounding as _, Rot2},
    epaint::{TextShape, Vertex},
    pos2,
};

/// How emoji are drawn: Settings → Appearance → Emoji.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Style {
    /// Google's Noto Color Emoji (the default; owner, 2026-11-30).
    #[default]
    NotoColor,
    /// Twemoji, in Mozilla's layered build.
    Twemoji,
    /// The outlines egui draws, in the text colour: how it was before.
    SingleColour,
}

impl Style {
    pub const ALL: [Style; 3] = [Style::NotoColor, Style::Twemoji, Style::SingleColour];

    /// The value kept in `settings.appearance.emoji`.
    pub fn id(self) -> &'static str {
        match self {
            Style::NotoColor => "noto-color",
            Style::Twemoji => "twemoji",
            Style::SingleColour => "single-colour",
        }
    }

    /// The style a settings value names; anything unknown is the default.
    pub fn from_id(id: &str) -> Style {
        Style::ALL
            .into_iter()
            .find(|s| s.id() == id)
            .unwrap_or_default()
    }
}

/// Draw emoji in `style` from now on. The first call registers the plugin.
pub fn install(ctx: &Context, style: Style) {
    if ctx
        .with_plugin(|plugin: &mut ColourEmoji| plugin.set_style(style))
        .is_none()
    {
        ctx.add_plugin(ColourEmoji::new(style));
    }
    ctx.request_repaint();
}

/// The side of the atlas texture, in pixels: room for about two thousand
/// pictures at text size. When it fills it is emptied and built again.
const ATLAS_SIDE: usize = 1024;
/// The largest picture kept; a bigger emoji is this one scaled up.
const MAX_PICTURE: u32 = 160;
/// The smallest emoji worth a picture.
const MIN_PICTURE: u32 = 6;
/// A picture is at least this much of its line's height, even over a
/// narrower outline.
const SMALLEST_OF_LINE: f32 = 0.72;
/// A galley nobody drew for this many frames is forgotten.
const FORGET_AFTER: u64 = 2;
/// A full atlas is emptied at most this often, in frames. Text that needs
/// more pictures at once than the atlas holds keeps its outlines for the
/// rest; emptying it every frame would redraw for ever.
const EMPTY_AT_MOST_EVERY: u64 = 120;
/// How many emoji the "which glyph is this" answers are kept for.
const GLYPHS_KEPT: usize = 8192;

/// One colour picture to draw: where, relative to its galley's position,
/// which glyph of the emoji font, and how many pixels a side.
#[derive(Clone, Copy, Debug)]
struct Quad {
    rect: Rect,
    glyph: u32,
    px: u32,
}

/// A galley with emoji: the same galley with their outlines hidden, and
/// the pictures that take their place.
struct Painted {
    galley: Arc<Galley>,
    quads: Vec<Quad>,
}

/// What is remembered about a galley, by its address. The weak handle
/// keeps that address from being reused while the entry lives.
struct Seen {
    galley: Weak<Galley>,
    /// `None`: nothing to paint in it.
    painted: Option<Painted>,
    /// The frame it was last drawn in.
    used: u64,
}

/// The pictures, packed in rows into one texture so that every emoji of a
/// frame shares it and the meshes batch. Only pictures that are on screen
/// are ever made.
struct Atlas {
    texture: TextureHandle,
    /// (glyph, pixel size) to its place, as UV; `None` when the picture
    /// could not be made.
    slots: HashMap<(u32, u32), Option<Rect>>,
    x: usize,
    y: usize,
    row_height: usize,
    /// A picture did not fit.
    full: bool,
    /// The frame the atlas was last emptied in.
    emptied_at: Option<u64>,
}

impl Atlas {
    fn new(ctx: &Context) -> Atlas {
        let blank = egui::ColorImage::filled([ATLAS_SIDE, ATLAS_SIDE], Color32::TRANSPARENT);
        Atlas {
            texture: ctx.load_texture("hs-emoji-atlas", blank, TextureOptions::LINEAR),
            slots: HashMap::new(),
            x: 0,
            y: 0,
            row_height: 0,
            full: false,
            emptied_at: None,
        }
    }

    fn clear(&mut self) {
        let blank = egui::ColorImage::filled([ATLAS_SIDE, ATLAS_SIDE], Color32::TRANSPARENT);
        self.texture.set(blank, TextureOptions::LINEAR);
        self.slots.clear();
        (self.x, self.y, self.row_height, self.full) = (0, 0, 0, false);
    }

    /// Whether a full atlas may be emptied in `frame`.
    fn may_empty(&self, frame: u64) -> bool {
        self.emptied_at
            .is_none_or(|at| frame >= at + EMPTY_AT_MOST_EVERY)
    }

    /// Where the next `side` by `side` picture goes, a transparent pixel
    /// apart from its neighbours so linear sampling never bleeds.
    fn place(&mut self, side: usize) -> Option<[usize; 2]> {
        let cell = side + 1;
        if self.x + cell > ATLAS_SIDE {
            self.x = 0;
            self.y += self.row_height;
            self.row_height = 0;
        }
        if cell > ATLAS_SIDE || self.y + cell > ATLAS_SIDE {
            return None;
        }
        let at = [self.x, self.y];
        self.x += cell;
        self.row_height = self.row_height.max(cell);
        Some(at)
    }

    /// The glyph's picture at `px`, rasterised on first use. `None` while
    /// there is no room for it (or it cannot be made at all).
    fn picture(&mut self, face: &raster::Face, glyph: u32, px: u32) -> Option<Rect> {
        if let Some(known) = self.slots.get(&(glyph, px)) {
            return *known;
        }
        // No room: nothing is rasterised that could not be kept.
        if self.full {
            return None;
        }
        let Some(image) = face.picture(glyph, px) else {
            self.slots.insert((glyph, px), None);
            return None;
        };
        let Some([x, y]) = self.place(px as usize) else {
            self.full = true;
            return None;
        };
        self.texture
            .set_partial([x, y], image, TextureOptions::LINEAR);
        let side = ATLAS_SIDE as f32;
        let uv = Rect::from_min_size(
            pos2(x as f32 / side, y as f32 / side),
            Vec2::splat(px as f32 / side),
        );
        self.slots.insert((glyph, px), Some(uv));
        Some(uv)
    }
}

/// Which glyph of the emoji font each emoji is, asked of the shaper once.
#[derive(Default)]
struct Glyphs {
    known: HashMap<String, Option<u32>>,
    key: String,
}

impl Glyphs {
    fn get(&mut self, face: &raster::Face, emoji: &[char]) -> Option<u32> {
        self.key.clear();
        self.key.extend(emoji);
        if let Some(known) = self.known.get(self.key.as_str()) {
            return *known;
        }
        if self.known.len() >= GLYPHS_KEPT {
            self.known.clear();
        }
        let glyph = face.glyph(&self.key);
        self.known.insert(self.key.clone(), glyph);
        glyph
    }
}

/// The plugin: see the module's documentation.
pub struct ColourEmoji {
    style: Style,
    atlas: Option<Atlas>,
    seen: HashMap<usize, Seen>,
    glyphs: Glyphs,
    frame: u64,
}

impl ColourEmoji {
    fn new(style: Style) -> Self {
        Self {
            style,
            atlas: None,
            seen: HashMap::new(),
            glyphs: Glyphs::default(),
            frame: 0,
        }
    }

    fn set_style(&mut self, style: Style) {
        if self.style != style {
            self.style = style;
            // Glyph numbers belong to a font.
            self.seen.clear();
            self.glyphs.known.clear();
            if let Some(atlas) = &mut self.atlas {
                atlas.clear();
                atlas.emptied_at = None;
            }
        }
    }

    /// Where the picture for the glyphs of `piece` goes.
    fn quad(
        glyphs: &[egui::epaint::text::Glyph],
        piece: std::ops::Range<usize>,
        row: Pos2,
        ppp: f32,
        glyph: u32,
    ) -> Option<Quad> {
        let first = glyphs.get(piece.start)?;
        let left = first.pos.x;
        let right = glyphs
            .get(piece)?
            .iter()
            .map(|g| g.max_x())
            .fold(left, f32::max);
        // As wide as the outline it replaces, never taller than the font's
        // own line - and never much smaller: a monospace font that has the
        // symbol itself gives it one narrow cell, where a picture would be
        // a speck.
        let line = first.font_height;
        if line.is_nan() || line <= 0.0 {
            return None;
        }
        let side = (right - left).clamp(line * SMALLEST_OF_LINE, line);
        let px = (side * ppp).round() as u32;
        if px < MIN_PICTURE {
            return None;
        }
        let side = px as f32 / ppp;
        let top = first.pos.y - first.font_ascent;
        let centre = pos2((left + right) / 2.0, top + line / 2.0) + row.to_vec2();
        let min = (centre - Vec2::splat(side / 2.0)).round_to_pixels(ppp);
        Some(Quad {
            rect: Rect::from_min_size(min, Vec2::splat(side)),
            glyph,
            px: px.min(MAX_PICTURE),
        })
    }

    /// The galley's emoji: where each picture goes, and the galley with
    /// their outlines hidden. `None` when it has none (or the font has none
    /// of them). No picture is made here: only what is on screen is.
    fn layout(known: &mut Glyphs, face: &raster::Face, galley: &Arc<Galley>) -> Option<Painted> {
        // Plain ASCII - nearly all text - stops here.
        let text = galley.job.text.as_str();
        if text.is_ascii() {
            return None;
        }
        let ppp = galley.pixels_per_point;
        let mut quads = Vec::new();
        let mut changed: Option<Galley> = None;
        // A row has one glyph per character, but a glyph's own `chr` is
        // the first character of its cluster: the three people of a joined
        // family all say "man", and a heart's U+FE0F says "heart". The
        // characters come from the text itself, row by row. A galley cut
        // short still starts with its text; only the overflow character
        // that ends it is not in it. A row that does not match its text is
        // left alone, outlines and all, and so is everything after it.
        let laid_out: usize = galley
            .rows
            .iter()
            .map(|r| r.row.glyphs.len() + r.ends_with_newline as usize)
            .sum();
        if !galley.elided && laid_out != text.chars().count() {
            return None;
        }
        let overflow = galley.job.wrap.overflow_character;
        let last_row = galley.rows.len().saturating_sub(1);
        let mut rest = text.chars();
        let mut chars: Vec<char> = Vec::new();
        let mut hidden: Vec<usize> = Vec::new();
        for (row_index, placed) in galley.rows.iter().enumerate() {
            let glyphs = &placed.row.glyphs;
            let cut = galley.elided
                && row_index == last_row
                && overflow.is_some()
                && glyphs.last().map(|g| g.chr) == overflow;
            chars.clear();
            chars.extend(rest.by_ref().take(glyphs.len() - cut as usize));
            if cut {
                chars.extend(overflow);
            }
            if placed.ends_with_newline {
                rest.next();
            }
            if chars.len() != glyphs.len()
                || glyphs
                    .first()
                    .is_some_and(|g| Some(&g.chr) != chars.first())
            {
                break;
            }
            if !chars.iter().any(|c| *c >= '\u{00A9}') {
                continue;
            }
            hidden.clear();
            for span in segment::spans(&chars) {
                // The whole sequence as one picture; failing that, each
                // joined part by itself.
                if let Some(glyph) = known.get(face, &chars[span.clone()]) {
                    if let Some(quad) = Self::quad(glyphs, span.clone(), placed.pos, ppp, glyph) {
                        quads.push(quad);
                        hidden.extend(span);
                    }
                    continue;
                }
                for piece in segment::parts(&chars, span) {
                    if let Some(glyph) = known.get(face, &chars[piece.clone()])
                        && let Some(quad) =
                            Self::quad(glyphs, piece.clone(), placed.pos, ppp, glyph)
                    {
                        quads.push(quad);
                        hidden.extend(piece);
                    }
                }
            }
            if hidden.is_empty() {
                continue;
            }
            let copy = changed.get_or_insert_with(|| (**galley).clone());
            let row = Arc::make_mut(&mut copy.rows[row_index].row);
            for &index in &hidden {
                let Some(glyph) = row.glyphs.get(index) else {
                    continue;
                };
                // A glyph with no picture of its own has no vertices, and
                // its `first_vertex` is its neighbour's.
                if glyph.uv_rect.is_nothing() {
                    continue;
                }
                let first = glyph.first_vertex as usize;
                if let Some(corners) = row.visuals.mesh.vertices.get_mut(first..first + 4) {
                    // All four corners on one point: nothing is drawn,
                    // whatever colour the text is given later.
                    let point = corners[0].pos;
                    for corner in corners {
                        corner.pos = point;
                    }
                }
            }
        }
        changed.map(|galley| Painted {
            galley: Arc::new(galley),
            quads,
        })
    }

    /// One text shape: its galley swapped for the one with the outlines
    /// hidden, and the pictures on screen as a mesh to draw after it. When
    /// a picture it needs cannot be had this frame the text is left exactly
    /// as it came, so an emoji is never a hole.
    fn text(&mut self, ctx: &Context, text: &mut TextShape, clip: Rect) -> Option<Mesh> {
        let face = raster::face(self.style)?;
        let key = Arc::as_ptr(&text.galley) as usize;
        let frame = self.frame;
        let known = match self.seen.get_mut(&key) {
            Some(seen) if seen.galley.strong_count() > 0 => {
                seen.used = frame;
                true
            }
            _ => false,
        };
        if !known {
            let painted = Self::layout(&mut self.glyphs, face, &text.galley);
            self.seen.insert(
                key,
                Seen {
                    galley: Arc::downgrade(&text.galley),
                    painted,
                    used: frame,
                },
            );
        }
        let painted = self.seen.get(&key)?.painted.as_ref()?;
        let atlas = self.atlas.get_or_insert_with(|| Atlas::new(ctx));
        let origin = text.pos.round_to_pixels(text.galley.pixels_per_point);
        let colour = if text.opacity_factor < 1.0 {
            Color32::WHITE.gamma_multiply(text.opacity_factor.max(0.0))
        } else {
            Color32::WHITE
        };
        let mut mesh = Mesh::with_texture(atlas.texture.id());
        let turn = (text.angle != 0.0).then(|| Rot2::from_angle(text.angle));
        for quad in &painted.quads {
            let Some(turn) = turn else {
                let rect = quad.rect.translate(origin.to_vec2());
                if clip.intersects(rect) {
                    let uv = atlas.picture(face, quad.glyph, quad.px)?;
                    mesh.add_rect_with_uv(rect, uv, colour);
                }
                continue;
            };
            // Turned text is rare and short: every picture, unculled.
            let uv = atlas.picture(face, quad.glyph, quad.px)?;
            let corner = |p: Pos2, uv: Pos2| Vertex {
                pos: origin + turn * p.to_vec2(),
                uv,
                color: colour,
            };
            let first = mesh.vertices.len() as u32;
            mesh.vertices.extend([
                corner(quad.rect.left_top(), uv.left_top()),
                corner(quad.rect.right_top(), uv.right_top()),
                corner(quad.rect.left_bottom(), uv.left_bottom()),
                corner(quad.rect.right_bottom(), uv.right_bottom()),
            ]);
            mesh.add_triangle(first, first + 1, first + 2);
            mesh.add_triangle(first + 2, first + 1, first + 3);
        }
        text.galley = Arc::clone(&painted.galley);
        (!mesh.is_empty()).then_some(mesh)
    }

    fn shape(&mut self, ctx: &Context, shape: &mut Shape, clip: Rect) {
        match shape {
            Shape::Vec(shapes) => {
                for inner in shapes {
                    self.shape(ctx, inner, clip);
                }
            }
            Shape::Text(text) => {
                if let Some(mesh) = self.text(ctx, text, clip) {
                    let text = std::mem::replace(shape, Shape::Noop);
                    *shape = Shape::Vec(vec![text, Shape::mesh(mesh)]);
                }
            }
            _ => {}
        }
    }
}

impl egui::plugin::Plugin for ColourEmoji {
    fn debug_name(&self) -> &'static str {
        "hs-colour-emoji"
    }

    fn output_hook(&mut self, ctx: &Context, output: &mut FullOutput) {
        if self.style == Style::SingleColour {
            return;
        }
        self.frame += 1;
        let frame = self.frame;
        // The atlas filled: start it again, but not every frame. What is
        // remembered about galleys names glyphs, not places in the atlas,
        // so it stays.
        if let Some(atlas) = &mut self.atlas
            && atlas.full
            && atlas.may_empty(frame)
        {
            atlas.clear();
            atlas.emptied_at = Some(frame);
        }
        for clipped in &mut output.shapes {
            self.shape(ctx, &mut clipped.shape, clipped.clip_rect);
        }
        self.seen.retain(|_, seen| seen.used + FORGET_AFTER > frame);
        // This frame's texture changes were collected before the hook ran;
        // a picture rasterised just now has to travel with the shapes that
        // use it, not with the next frame's.
        let late = ctx.tex_manager().write().take_delta();
        if !late.is_empty() {
            output.textures_delta.append(late);
        }
        // Pictures were left out for want of room and the next frame may
        // make it: ask for that frame. When it may not, nothing is asked,
        // or the window would redraw for ever.
        if let Some(atlas) = &self.atlas
            && atlas.full
            && atlas.may_empty(frame + 1)
        {
            ctx.request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One frame of `text` in a label, through the plugin.
    fn frame(ctx: &Context, text: &str) -> FullOutput {
        ctx.run_ui(egui::RawInput::default(), |ui| {
            ui.label(text);
        })
    }

    fn texts_and_meshes(output: &FullOutput) -> (Vec<TextShape>, Vec<Arc<Mesh>>) {
        fn walk(shape: &Shape, texts: &mut Vec<TextShape>, meshes: &mut Vec<Arc<Mesh>>) {
            match shape {
                Shape::Vec(inner) => inner.iter().for_each(|s| walk(s, texts, meshes)),
                Shape::Text(t) => texts.push(t.clone()),
                Shape::Mesh(m) => meshes.push(Arc::clone(m)),
                _ => {}
            }
        }
        let (mut texts, mut meshes) = (Vec::new(), Vec::new());
        for clipped in &output.shapes {
            walk(&clipped.shape, &mut texts, &mut meshes);
        }
        (texts, meshes)
    }

    /// The area the glyph's four corners cover in its row's mesh.
    fn drawn_area(text: &TextShape, chr: char) -> f32 {
        let row = &text.galley.rows[0].row;
        let glyph = row.glyphs.iter().find(|g| g.chr == chr).expect("the glyph");
        let first = glyph.first_vertex as usize;
        let corners = &row.visuals.mesh.vertices[first..first + 4];
        let mut bounds = Rect::NOTHING;
        for corner in corners {
            bounds.extend_with(corner.pos);
        }
        bounds.area()
    }

    #[test]
    fn the_settings_value_round_trips_and_a_stranger_is_the_default() {
        for style in Style::ALL {
            assert_eq!(Style::from_id(style.id()), style);
        }
        assert_eq!(Style::from_id(""), Style::NotoColor);
        assert_eq!(Style::from_id("apple"), Style::NotoColor);
        assert_eq!(Style::default(), Style::NotoColor);
    }

    #[test]
    fn an_emoji_gets_a_picture_and_loses_its_outline() {
        for style in [Style::NotoColor, Style::Twemoji] {
            let ctx = Context::default();
            hs_fonts(&ctx);
            install(&ctx, style);
            // The first frame only loads the fonts.
            frame(&ctx, "a \u{1F600} b");
            let output = frame(&ctx, "a \u{1F600} b");
            let (texts, meshes) = texts_and_meshes(&output);
            let text = texts.first().expect("the label's text");
            assert_eq!(meshes.len(), 1, "{style:?}: one mesh of pictures");
            let mesh = &meshes[0];
            assert_eq!(mesh.vertices.len(), 4, "{style:?}: one emoji, one quad");
            assert_ne!(mesh.texture_id, egui::TextureId::default(), "{style:?}");
            // The outline under it is collapsed; the letters are untouched.
            assert_eq!(drawn_area(text, '\u{1F600}'), 0.0, "{style:?}");
            assert!(drawn_area(text, 'a') > 0.0, "{style:?}");
            // The picture sits where the outline's box is.
            let row = &text.galley.rows[0];
            let glyph = row
                .row
                .glyphs
                .iter()
                .find(|g| g.chr == '\u{1F600}')
                .unwrap();
            let middle = text.pos.x + row.pos.x + glyph.pos.x + glyph.advance_width / 2.0;
            let quad = mesh.calc_bounds();
            assert!(
                (quad.center().x - middle).abs() <= 1.0,
                "{style:?}: {quad:?} vs {middle}"
            );
            assert!(
                (quad.width() - quad.height()).abs() < 0.01,
                "{style:?}: square"
            );
        }
    }

    #[test]
    fn a_sequence_is_one_picture_whatever_the_glyphs_under_it_say() {
        // egui gives every glyph of a cluster its first character, so a
        // joined family reads "man, man, man" and U+FE0F reads "heart".
        // Each of these is one emoji, so one quad, on one line and on two.
        let family = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}";
        for sequence in [
            "\u{2764}\u{FE0F}",
            "1\u{FE0F}\u{20E3}",
            family,
            "\u{1F1F2}\u{1F1FE}",
            "\u{1F44D}\u{1F3FD}",
        ] {
            for text in [format!("a {sequence} b"), format!("line one\nb {sequence}")] {
                let ctx = Context::default();
                hs_fonts(&ctx);
                install(&ctx, Style::NotoColor);
                frame(&ctx, &text);
                let output = frame(&ctx, &text);
                let (_, meshes) = texts_and_meshes(&output);
                let quads: usize = meshes.iter().map(|m| m.vertices.len() / 4).sum();
                assert_eq!(quads, 1, "{text:?}");
            }
        }
        // A text symbol without U+FE0F stays text.
        let ctx = Context::default();
        hs_fonts(&ctx);
        install(&ctx, Style::NotoColor);
        frame(&ctx, "ok \u{2714} \u{2764}");
        let output = frame(&ctx, "ok \u{2714} \u{2764}");
        assert!(texts_and_meshes(&output).1.is_empty());
    }

    #[test]
    fn the_pictures_texture_arrives_with_the_frame_that_needs_it() {
        let ctx = Context::default();
        hs_fonts(&ctx);
        install(&ctx, Style::Twemoji);
        frame(&ctx, "plain");
        let output = frame(&ctx, "\u{1F525}");
        let (_, meshes) = texts_and_meshes(&output);
        let atlas = meshes.first().expect("a picture").texture_id;
        assert!(
            output.textures_delta.set.iter().any(|(id, _)| *id == atlas),
            "the atlas is in this frame's texture changes"
        );
    }

    #[test]
    fn plain_text_and_the_single_colour_style_are_left_alone() {
        let ctx = Context::default();
        hs_fonts(&ctx);
        install(&ctx, Style::NotoColor);
        frame(&ctx, "let x = 1; // ok");
        let output = frame(&ctx, "let x = 1; // ok");
        assert!(texts_and_meshes(&output).1.is_empty());

        install(&ctx, Style::SingleColour);
        frame(&ctx, "\u{1F600}");
        let output = frame(&ctx, "\u{1F600}");
        let (texts, meshes) = texts_and_meshes(&output);
        assert!(meshes.is_empty());
        assert!(
            drawn_area(&texts[0], '\u{1F600}') > 0.0,
            "the outline is drawn"
        );
    }

    #[test]
    fn the_atlas_starts_again_when_it_fills() {
        let ctx = Context::default();
        let mut atlas = Atlas::new(&ctx);
        let per_row = ATLAS_SIDE / 101;
        let rows = ATLAS_SIDE / 101;
        for _ in 0..per_row * rows {
            let [x, y] = atlas.place(100).expect("room");
            assert!(x + 100 <= ATLAS_SIDE && y + 100 <= ATLAS_SIDE);
        }
        assert!(atlas.place(100).is_none(), "full");
        atlas.clear();
        assert_eq!(atlas.place(100), Some([0, 0]));
        assert!(atlas.place(ATLAS_SIDE).is_none(), "too large for any atlas");
    }

    #[test]
    fn text_cut_short_still_reads_its_own_characters() {
        // A truncated label ends in "…", which is not in its text; the
        // rest still is, so a sequence in it is one picture, not one per
        // glyph of its cluster.
        let family = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}";
        for sequence in ["\u{2764}\u{FE0F}", family, "\u{1F44D}\u{1F3FD}"] {
            let text = format!("{sequence} and then a long tail of ordinary words to cut");
            let ctx = Context::default();
            hs_fonts(&ctx);
            install(&ctx, Style::NotoColor);
            let run = |ctx: &Context| {
                ctx.run_ui(egui::RawInput::default(), |ui| {
                    ui.set_max_width(120.0);
                    ui.add(egui::Label::new(&text).truncate());
                })
            };
            run(&ctx);
            let output = run(&ctx);
            let (texts, meshes) = texts_and_meshes(&output);
            assert!(texts[0].galley.elided, "{text:?} is cut");
            let quads: usize = meshes.iter().map(|m| m.vertices.len() / 4).sum();
            assert_eq!(quads, 1, "{text:?}");
        }
    }

    #[test]
    fn an_emoji_the_font_has_no_picture_for_keeps_its_outline() {
        // A squared letter sits in the pictographs' block and neither
        // emoji font draws it: the text must come out exactly as it does
        // with colour off, not with a hole where the outline was.
        let text = "x \u{1F130} y";
        let plain = Context::default();
        hs_fonts(&plain);
        install(&plain, Style::SingleColour);
        frame(&plain, text);
        let expected = texts_and_meshes(&frame(&plain, text)).0;
        for style in [Style::NotoColor, Style::Twemoji] {
            let ctx = Context::default();
            hs_fonts(&ctx);
            install(&ctx, style);
            frame(&ctx, text);
            let (texts, meshes) = texts_and_meshes(&frame(&ctx, text));
            assert!(meshes.is_empty(), "{style:?}");
            assert_eq!(*texts[0].galley, *expected[0].galley, "{style:?}");
        }
    }

    #[test]
    fn a_full_atlas_leaves_outlines_and_does_not_empty_itself_every_frame() {
        let ctx = Context::default();
        hs_fonts(&ctx);
        install(&ctx, Style::Twemoji);
        frame(&ctx, "\u{1F525}");
        frame(&ctx, "\u{1F525}");
        // As if it had just been emptied and filled straight away.
        ctx.with_plugin(|p: &mut ColourEmoji| {
            let frame = p.frame;
            let atlas = p.atlas.as_mut().expect("the atlas");
            atlas.full = true;
            atlas.emptied_at = Some(frame);
        });
        // A new emoji has no room: its text is drawn as it came.
        let output = frame(&ctx, "\u{1F680}");
        let (texts, meshes) = texts_and_meshes(&output);
        assert!(meshes.is_empty(), "no picture without room");
        assert!(
            drawn_area(&texts[0], '\u{1F680}') > 0.0,
            "the outline stays"
        );
        // One already in the atlas is still drawn from it.
        let (_, meshes) = texts_and_meshes(&frame(&ctx, "\u{1F525}"));
        assert_eq!(meshes.len(), 1);
        // It is not emptied again at once ...
        let still_full =
            ctx.with_plugin(|p: &mut ColourEmoji| p.atlas.as_ref().is_some_and(|a| a.full));
        assert_eq!(still_full, Some(true));
        // ... but after a while it is, and the new emoji gets its picture.
        for _ in 0..EMPTY_AT_MOST_EVERY {
            frame(&ctx, "\u{1F680}");
        }
        let (_, meshes) = texts_and_meshes(&frame(&ctx, "\u{1F680}"));
        assert_eq!(meshes.len(), 1, "room again after the atlas was emptied");
    }

    #[test]
    fn galleys_no_longer_drawn_are_forgotten() {
        let ctx = Context::default();
        hs_fonts(&ctx);
        install(&ctx, Style::NotoColor);
        for i in 0..80 {
            frame(&ctx, &format!("\u{1F600} number {i}"));
        }
        let remembered = ctx.with_plugin(|p: &mut ColourEmoji| p.seen.len());
        assert!(
            remembered.is_some_and(|n| n <= 4),
            "{remembered:?} galleys remembered"
        );
    }

    /// The app's own fonts, so the emoji come from the font the app uses.
    fn hs_fonts(ctx: &Context) {
        crate::fonts::install(ctx, &crate::fonts::FontChoice::default());
    }
}
