//! From an emoji to a picture, out of the two bundled emoji fonts (ADR-037).
//!
//! The font's own tables say which sequence is which glyph (the shaper
//! applies them), and the picture is that glyph's bitmap strike (Noto
//! Color Emoji) or its colour layers filled one over the other (Twemoji).

use std::sync::OnceLock;

use egui::{Color32, ColorImage};
use skrifa::{
    FontRef, GlyphId,
    bitmap::{BitmapData, BitmapStrikes},
    color::{Brush, ColorGlyphCollection, ColorPainter, ColorPalettes, CompositeMode, Transform},
    instance::{LocationRef, Size},
    outline::{DrawSettings, OutlineGlyphCollection, OutlinePen},
    raw::{TableProvider as _, types::BoundingBox},
};
use tiny_skia::{FillRule, Paint, Path, PathBuilder, Pixmap};

use super::Style;

static NOTO: &[u8] = include_bytes!("../../../../assets/fonts/NotoColorEmoji.ttf");
static TWEMOJI: &[u8] = include_bytes!("../../../../assets/fonts/TwemojiMozilla.ttf");

/// A full-canvas picture (the large red square), measured once to learn
/// where Twemoji's 36 x 36 drawing sits in the font's units.
const CANVAS_PROBE: &str = "\u{1F7E5}";

/// The air left around a layered font's picture, as a part of its side.
const LAYERED_MARGIN: f32 = 0.04;

/// The square, in font units, a layered font's pictures are drawn in:
/// its left edge, its top edge (y grows upwards in a font) and its side.
#[derive(Clone, Copy, Debug)]
struct Canvas {
    left: f32,
    top: f32,
    side: f32,
}

enum Pictures {
    /// PNG strikes (CBDT): Noto Color Emoji.
    Bitmap,
    /// Solid colour layers (COLR version 0): Twemoji.
    Layers {
        palette: Vec<[u8; 4]>,
        canvas: Canvas,
    },
}

pub struct Face {
    font: FontRef<'static>,
    shaper: harfrust::ShaperData,
    pictures: Pictures,
}

impl Face {
    fn load(bytes: &'static [u8]) -> Option<Face> {
        let font = FontRef::new(bytes).ok()?;
        let shaper = harfrust::ShaperData::new(&font);
        let mut face = Face {
            font,
            shaper,
            pictures: Pictures::Bitmap,
        };
        if BitmapStrikes::new(&face.font).is_empty() {
            let palette = ColorPalettes::new(&face.font)
                .get(0)?
                .colors()
                .iter()
                .map(|c| [c.red, c.green, c.blue, c.alpha])
                .collect();
            // Until the probe is measured, the em square on the baseline.
            let side = face.font.head().ok()?.units_per_em() as f32;
            let canvas = Canvas {
                left: 0.0,
                top: side,
                side,
            };
            face.pictures = Pictures::Layers { palette, canvas };
            if let Some(measured) = face.glyph(CANVAS_PROBE).and_then(|g| face.bounds(g))
                && let Pictures::Layers { canvas, .. } = &mut face.pictures
            {
                *canvas = measured;
            }
        }
        Some(face)
    }

    /// The one glyph the font has a picture of for this emoji, sequence or
    /// not. `None` when the font lacks it, draws it as several glyphs, or
    /// has the glyph but no picture for it (a space, a digit).
    pub fn glyph(&self, emoji: &str) -> Option<u32> {
        let shaper = self.shaper.shaper(&self.font).build();
        let mut buffer = harfrust::UnicodeBuffer::new();
        // U+FE0F only asks for the emoji form: it is no glyph of its own.
        buffer.set_flags(harfrust::BufferFlags::REMOVE_DEFAULT_IGNORABLES);
        buffer.push_str(emoji);
        buffer.guess_segment_properties();
        let shaped = shaper.shape(buffer, &[]);
        match shaped.glyph_infos() {
            [one] if one.glyph_id != 0 && self.has_picture(one.glyph_id) => Some(one.glyph_id),
            _ => None,
        }
    }

    /// Whether the glyph has a picture, asked of the font's tables without
    /// making it.
    fn has_picture(&self, glyph: u32) -> bool {
        let glyph = GlyphId::new(glyph);
        match &self.pictures {
            Pictures::Bitmap => BitmapStrikes::new(&self.font)
                .glyph_for_size(Size::unscaled(), glyph)
                .is_some(),
            Pictures::Layers { .. } => ColorGlyphCollection::new(&self.font).get(glyph).is_some(),
        }
    }

    /// The glyph as a `px` by `px` picture, premultiplied. `None` when the
    /// font has no picture for it.
    pub fn picture(&self, glyph: u32, px: u32) -> Option<ColorImage> {
        if px == 0 {
            return None;
        }
        match &self.pictures {
            Pictures::Bitmap => self.strike(glyph, px),
            Pictures::Layers { canvas, .. } => {
                let layers = self.layers(glyph)?;
                let mut pixmap = Pixmap::new(px, px)?;
                // Twemoji draws to the very edge of its canvas; a little
                // air keeps two emoji side by side from touching, as the
                // bitmap font's own pictures have.
                let margin = px as f32 * LAYERED_MARGIN;
                let scale = (px as f32 - 2.0 * margin) / canvas.side;
                // Font units, y up, to pixels, y down.
                let to_pixels = tiny_skia::Transform::from_row(
                    scale,
                    0.0,
                    0.0,
                    -scale,
                    margin - canvas.left * scale,
                    margin + canvas.top * scale,
                );
                for (path, [r, g, b, a]) in &layers {
                    let mut paint = Paint::default();
                    paint.set_color_rgba8(*r, *g, *b, *a);
                    paint.anti_alias = true;
                    pixmap.fill_path(path, &paint, FillRule::Winding, to_pixels, None);
                }
                Some(ColorImage::from_rgba_premultiplied(
                    [px as usize, px as usize],
                    pixmap.data(),
                ))
            }
        }
    }

    /// A bitmap font's strike nearest the size, scaled into the square.
    fn strike(&self, glyph: u32, px: u32) -> Option<ColorImage> {
        let found = BitmapStrikes::new(&self.font)
            .glyph_for_size(Size::new(px as f32), GlyphId::new(glyph))?;
        let BitmapData::Png(bytes) = found.data else {
            return None;
        };
        let mut image = image::load_from_memory_with_format(bytes, image::ImageFormat::Png)
            .ok()?
            .into_rgba8();
        // Premultiplied before it is scaled, or a transparent pixel's
        // colour bleeds into the edge as a dark fringe.
        for p in image.pixels_mut() {
            let a = p[3] as u32;
            for c in &mut p.0[..3] {
                *c = ((*c as u32 * a + 127) / 255) as u8;
            }
        }
        let (w, h) = image.dimensions();
        let fit = px as f32 / w.max(h).max(1) as f32;
        let (sw, sh) = (
            ((w as f32 * fit).round() as u32).clamp(1, px),
            ((h as f32 * fit).round() as u32).clamp(1, px),
        );
        let small =
            image::imageops::resize(&image, sw, sh, image::imageops::FilterType::CatmullRom);
        let mut out = ColorImage::filled([px as usize, px as usize], Color32::TRANSPARENT);
        let (ox, oy) = ((px - sw) / 2, (px - sh) / 2);
        for (x, y, p) in small.enumerate_pixels() {
            // The filter can overshoot a colour past its alpha.
            let a = p[3];
            out.pixels[((y + oy) * px + x + ox) as usize] =
                Color32::from_rgba_premultiplied(p[0].min(a), p[1].min(a), p[2].min(a), a);
        }
        Some(out)
    }

    /// A layered glyph's layers, bottom first, in font units.
    fn layers(&self, glyph: u32) -> Option<Vec<(Path, [u8; 4])>> {
        let Pictures::Layers { palette, .. } = &self.pictures else {
            return None;
        };
        let colour = ColorGlyphCollection::new(&self.font).get(GlyphId::new(glyph))?;
        let mut painter = LayerPainter {
            outlines: OutlineGlyphCollection::new(&self.font),
            palette,
            clips: Vec::new(),
            layers: Vec::new(),
        };
        colour.paint(LocationRef::default(), &mut painter).ok()?;
        (!painter.layers.is_empty()).then_some(painter.layers)
    }

    /// The square around a layered glyph's layers.
    fn bounds(&self, glyph: u32) -> Option<Canvas> {
        let layers = self.layers(glyph)?;
        let mut all = layers.first()?.0.bounds();
        for (path, _) in &layers[1..] {
            let b = path.bounds();
            all = tiny_skia::Rect::from_ltrb(
                all.left().min(b.left()),
                all.top().min(b.top()),
                all.right().max(b.right()),
                all.bottom().max(b.bottom()),
            )?;
        }
        let side = all.width().max(all.height());
        (side > 0.0).then_some(Canvas {
            left: all.left(),
            // y grows upwards in font units: the top edge is the largest y.
            top: all.bottom(),
            side,
        })
    }
}

/// Collects a COLR version 0 glyph's layers: each is one outline filled
/// with one palette colour. Transforms, gradients and blended layers belong
/// to version 1, which neither bundled font uses; a gradient falls back to
/// its first colour so such a glyph still shows.
struct LayerPainter<'a> {
    outlines: OutlineGlyphCollection<'a>,
    palette: &'a [[u8; 4]],
    clips: Vec<Option<Path>>,
    layers: Vec<(Path, [u8; 4])>,
}

impl LayerPainter<'_> {
    fn outline(&self, glyph: GlyphId) -> Option<Path> {
        let mut pen = PathPen(PathBuilder::new());
        self.outlines
            .get(glyph)?
            .draw(
                DrawSettings::unhinted(Size::unscaled(), LocationRef::default()),
                &mut pen,
            )
            .ok()?;
        pen.0.finish()
    }

    fn colour(&self, palette_index: u16, alpha: f32) -> [u8; 4] {
        // 0xFFFF is "the text colour"; an emoji keeps its own, so black.
        let [r, g, b, a] = self
            .palette
            .get(palette_index as usize)
            .copied()
            .unwrap_or([0, 0, 0, 255]);
        [r, g, b, (a as f32 * alpha.clamp(0.0, 1.0)).round() as u8]
    }
}

impl ColorPainter for LayerPainter<'_> {
    fn push_transform(&mut self, _transform: Transform) {}

    fn pop_transform(&mut self) {}

    fn push_clip_glyph(&mut self, glyph_id: GlyphId) {
        let path = self.outline(glyph_id);
        self.clips.push(path);
    }

    fn push_clip_box(&mut self, _clip_box: BoundingBox<f32>) {
        self.clips.push(None);
    }

    fn pop_clip(&mut self) {
        self.clips.pop();
    }

    fn fill(&mut self, brush: Brush<'_>) {
        let Some(Some(path)) = self.clips.last() else {
            return;
        };
        let colour = match brush {
            Brush::Solid {
                palette_index,
                alpha,
            } => self.colour(palette_index, alpha),
            Brush::LinearGradient { color_stops, .. }
            | Brush::RadialGradient { color_stops, .. }
            | Brush::SweepGradient { color_stops, .. } => match color_stops.first() {
                Some(stop) => self.colour(stop.palette_index, stop.alpha),
                None => return,
            },
        };
        self.layers.push((path.clone(), colour));
    }

    fn push_layer(&mut self, _composite_mode: CompositeMode) {}
}

struct PathPen(PathBuilder);

impl OutlinePen for PathPen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to(x, y);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to(x, y);
    }

    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        self.0.quad_to(cx0, cy0, x, y);
    }

    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        self.0.cubic_to(cx0, cy0, cx1, cy1, x, y);
    }

    fn close(&mut self) {
        self.0.close();
    }
}

/// The bundled font for a style; `None` for the single-colour style, which
/// has no pictures.
pub fn face(style: Style) -> Option<&'static Face> {
    static NOTO_FACE: OnceLock<Option<Face>> = OnceLock::new();
    static TWEMOJI_FACE: OnceLock<Option<Face>> = OnceLock::new();
    match style {
        Style::NotoColor => NOTO_FACE.get_or_init(|| Face::load(NOTO)).as_ref(),
        Style::Twemoji => TWEMOJI_FACE.get_or_init(|| Face::load(TWEMOJI)).as_ref(),
        Style::SingleColour => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How many clearly different colours the picture holds, and how much
    /// of it is drawn at all.
    fn look(image: &ColorImage) -> (usize, f32) {
        let mut colours = std::collections::HashSet::new();
        let mut drawn = 0;
        for p in &image.pixels {
            if p.a() == 255 {
                colours.insert((p.r() / 32, p.g() / 32, p.b() / 32));
            }
            if p.a() > 0 {
                drawn += 1;
            }
        }
        (colours.len(), drawn as f32 / image.pixels.len() as f32)
    }

    #[test]
    fn both_fonts_draw_an_emoji_in_colour() {
        for style in [Style::NotoColor, Style::Twemoji] {
            let face = face(style).expect("the font loads");
            // The grinning face: yellow skin, dark eyes and mouth.
            let glyph = face.glyph("\u{1F600}").expect("the font has it");
            for px in [16, 20, 40] {
                let image = face.picture(glyph, px).expect("a picture");
                assert_eq!(image.size, [px as usize, px as usize]);
                let (colours, drawn) = look(&image);
                assert!(colours >= 2, "{style:?} at {px}: {colours} colours");
                assert!(drawn > 0.5, "{style:?} at {px}: {drawn} drawn");
                // Yellow somewhere: red and green high, blue low.
                assert!(
                    image
                        .pixels
                        .iter()
                        .any(|p| p.a() == 255 && p.r() > 200 && p.g() > 150 && p.b() < 120),
                    "{style:?} at {px}: no yellow"
                );
            }
        }
    }

    #[test]
    fn a_sequence_is_one_glyph_and_a_stranger_is_none() {
        for style in [Style::NotoColor, Style::Twemoji] {
            let face = face(style).expect("the font loads");
            let plain = face.glyph("\u{1F44D}").expect("thumbs up");
            let toned = face.glyph("\u{1F44D}\u{1F3FD}").expect("with a skin tone");
            assert_ne!(plain, toned, "{style:?}");
            assert!(
                face.glyph("\u{1F1F2}\u{1F1FE}").is_some(),
                "{style:?}: a flag"
            );
            assert!(
                face.glyph("\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}")
                    .is_some(),
                "{style:?}: a joined family"
            );
            assert!(
                face.glyph("1\u{FE0F}\u{20E3}").is_some(),
                "{style:?}: a keycap"
            );
            // U+FE0F is not a glyph of its own.
            assert_eq!(
                face.glyph("\u{2764}\u{FE0F}"),
                face.glyph("\u{2764}"),
                "{style:?}"
            );
            // Not an emoji: no glyph, so the caller keeps the outline.
            assert_eq!(face.glyph("\u{0416}"), None, "{style:?}: a Cyrillic letter");
            // A glyph the font has, but no picture of: a space.
            assert_eq!(face.glyph(" "), None, "{style:?}: a space");
            assert_eq!(
                face.glyph("\u{1F600}\u{1F600}"),
                None,
                "{style:?}: two emoji"
            );
        }
        assert!(face(Style::SingleColour).is_none());
    }

    #[test]
    fn the_layered_fonts_canvas_is_measured_square() {
        let face = face(Style::Twemoji).expect("the font loads");
        let Pictures::Layers { canvas, palette } = &face.pictures else {
            panic!("Twemoji is the layered font");
        };
        assert!(!palette.is_empty());
        let em = face.font.head().expect("head").units_per_em() as f32;
        // The drawing fills about one em, and the probe gave a real square.
        assert!(
            (canvas.side - em).abs() < em * 0.15,
            "{canvas:?} for an em of {em}"
        );
        // A full-canvas picture reaches every edge of its square, less
        // the margin: solid two pixels in, clear at the very edge.
        let glyph = face.glyph(CANVAS_PROBE).expect("the probe");
        let image = face.picture(glyph, 32).expect("a picture");
        let alpha = |x: usize, y: usize| image.pixels[y * 32 + x].a();
        for (x, y) in [(16, 2), (16, 29), (2, 16), (29, 16)] {
            assert!(alpha(x, y) > 200, "({x}, {y}) is {}", alpha(x, y));
        }
        for (x, y) in [(16, 0), (16, 31), (0, 16), (31, 16)] {
            assert_eq!(alpha(x, y), 0, "({x}, {y})");
        }
    }
}
