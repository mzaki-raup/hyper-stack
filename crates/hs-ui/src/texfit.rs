//! Pictures larger than the graphics card's largest texture (BUG-0127).
//!
//! A texture has a longest side the card takes (`max_texture_side`, 8192
//! with the limits egui asks wgpu for). A picture over it is refused when
//! it is handed over: a panic in a debug build, a fatal wgpu error in a
//! release one. So nothing hands a picture of unknown size to
//! `Context::load_texture` whole: a tool that decodes its own picture
//! calls [`fit`] where it decodes, and every `egui::Image` goes through
//! [`FitLoader`], which [`crate::icons::install_image_loaders`] installs.

use std::collections::HashMap;
use std::sync::Arc;

use egui::load::{
    ImagePoll, LoadError, SizeHint, SizedTexture, TextureLoadResult, TextureLoader, TexturePoll,
};
use egui::{ColorImage, TextureHandle, TextureOptions};
use parking_lot::Mutex;

/// The longest side of a texture the graphics card takes.
pub fn max_side(ctx: &egui::Context) -> usize {
    ctx.input(|i| i.max_texture_side)
}

/// The size a picture of `size` is shown at so no side is over `max`,
/// its shape kept; `None` when it fits as it is.
pub fn fit_size([w, h]: [usize; 2], max: usize) -> Option<[usize; 2]> {
    let long = w.max(h);
    if long <= max || max == 0 {
        return None;
    }
    let side = |s: usize| ((s as f64 * max as f64 / long as f64).round() as usize).clamp(1, max);
    Some([side(w), side(h)])
}

/// `img` scaled down for a texture when a side is over `max`; `None` when
/// it fits. For the screen only: what is edited or saved stays `img`.
/// This reads every pixel, so call it where the picture was decoded, off
/// the UI thread.
pub fn fit(img: &image::DynamicImage, max: usize) -> Option<image::DynamicImage> {
    let [w, h] = fit_size([img.width() as usize, img.height() as usize], max)?;
    Some(img.thumbnail_exact(w as u32, h as u32))
}

/// [`fit`] for a picture egui has decoded already. Its `source_size`
/// stays the picture's own, so it is laid out as before.
fn fit_colour(image: &ColorImage, max: usize) -> Option<ColorImage> {
    let [w, h] = fit_size(image.size, max)?;
    let whole = image::ImageBuffer::<image::Rgba<u8>, &[u8]>::from_raw(
        image.size[0] as u32,
        image.size[1] as u32,
        image.as_raw(),
    )?;
    let small = image::imageops::thumbnail(&whole, w as u32, h as u32);
    Some(
        ColorImage::from_rgba_premultiplied([w, h], small.as_raw())
            .with_source_size(image.source_size),
    )
}

/// Where one picture over the limit has got to.
enum Slot {
    /// Inside the limit: egui's own loader shows it.
    Fits,
    /// Being scaled on a thread of its own; the number tells this run
    /// from one started before the picture was forgotten.
    Scaling(egui::Vec2, u64),
    /// Scaled, not yet a texture.
    Scaled(ColorImage),
    /// On screen, with the size it is laid out at.
    Shown(TextureHandle, egui::Vec2),
}

type Slots = HashMap<String, HashMap<TextureOptions, Slot>>;

/// The texture loader for every `egui::Image`: a decoded picture with a
/// side over the texture limit becomes a texture scaled to fit it, drawn
/// at the picture's own size. Anything inside the limit is left to egui's
/// loader. An SVG is rendered at the size it is drawn at, far under the
/// limit, so what is known of a URI holds for every size of it.
#[derive(Default)]
pub struct FitLoader {
    slots: Arc<Mutex<Slots>>,
    runs: std::sync::atomic::AtomicU64,
}

impl FitLoader {
    pub const ID: &'static str = concat!(module_path!(), "::FitLoader");
}

impl TextureLoader for FitLoader {
    fn id(&self) -> &str {
        Self::ID
    }

    fn load(
        &self,
        ctx: &egui::Context,
        uri: &str,
        options: TextureOptions,
        size_hint: SizeHint,
    ) -> TextureLoadResult {
        {
            let mut slots = self.slots.lock();
            if let Some(slot) = slots.get_mut(uri).and_then(|of| of.get_mut(&options)) {
                match slot {
                    Slot::Fits => return Err(LoadError::NotSupported),
                    Slot::Scaling(size, _) => {
                        return Ok(TexturePoll::Pending { size: Some(*size) });
                    }
                    Slot::Shown(texture, size) => {
                        let texture = SizedTexture::new(texture.id(), *size);
                        return Ok(TexturePoll::Ready { texture });
                    }
                    Slot::Scaled(image) => {
                        let image = std::mem::take(image);
                        let size = image.source_size;
                        let texture = ctx.load_texture(uri, image, options);
                        let sized = SizedTexture::new(texture.id(), size);
                        *slot = Slot::Shown(texture, size);
                        return Ok(TexturePoll::Ready { texture: sized });
                    }
                }
            }
        }
        // Not seen yet. No lock is held while egui's loaders are asked.
        let image = match ctx.try_load_image(uri, size_hint)? {
            ImagePoll::Pending { size } => return Ok(TexturePoll::Pending { size }),
            ImagePoll::Ready { image } => image,
        };
        let max = max_side(ctx);
        let fits = fit_size(image.size, max).is_none();
        let (size, run) = (
            image.source_size,
            self.runs.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        );
        // The slot is there before the thread starts, so a quick one
        // finds it to fill.
        self.slots.lock().entry(uri.to_owned()).or_default().insert(
            options,
            if fits {
                Slot::Fits
            } else {
                Slot::Scaling(size, run)
            },
        );
        if fits {
            return Err(LoadError::NotSupported);
        }
        let (slots, repaint, key) = (self.slots.clone(), ctx.clone(), uri.to_owned());
        let started = std::thread::Builder::new()
            .name("hs-texfit".into())
            .spawn(move || {
                let Some(small) = fit_colour(&image, max) else {
                    return;
                };
                // A picture forgotten meanwhile has no slot to fill.
                let filled = {
                    let mut slots = slots.lock();
                    let slot = slots.get_mut(&key).and_then(|of| of.get_mut(&options));
                    let mine = matches!(&slot, Some(Slot::Scaling(_, mine)) if *mine == run);
                    if let (true, Some(slot)) = (mine, slot) {
                        *slot = Slot::Scaled(small);
                    }
                    mine
                };
                if filled {
                    repaint.request_repaint();
                }
            });
        if let Err(e) = started {
            self.forget(uri);
            return Err(LoadError::Loading(e.to_string()));
        }
        Ok(TexturePoll::Pending { size: Some(size) })
    }

    fn forget(&self, uri: &str) {
        self.slots.lock().remove(uri);
    }

    fn forget_all(&self) {
        self.slots.lock().clear();
    }

    fn byte_size(&self) -> usize {
        self.slots
            .lock()
            .values()
            .flat_map(|of| of.values())
            .map(|slot| match slot {
                Slot::Fits | Slot::Scaling(..) => 0,
                Slot::Scaled(image) => image.pixels.len() * 4,
                Slot::Shown(texture, _) => texture.byte_size(),
            })
            .sum()
    }
}

#[cfg(test)]
mod tests {
    use egui::load::{SizeHint, SizedTexture, TexturePoll};

    fn png(w: u32, h: u32) -> Vec<u8> {
        let img =
            image::RgbaImage::from_fn(w, h, |x, _| image::Rgba([(x % 251) as u8, 90, 30, 255]));
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png)
            .expect("a PNG in memory");
        out.into_inner()
    }

    /// The texture `egui::Image` ends up with for `uri`, waited for.
    fn shown(ctx: &egui::Context, uri: &str) -> SizedTexture {
        for _ in 0..500 {
            match ctx.try_load_texture(uri, egui::TextureOptions::default(), SizeHint::default()) {
                Ok(TexturePoll::Ready { texture }) => return texture,
                Ok(TexturePoll::Pending { .. }) => {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Err(e) => panic!("the picture did not load: {e}"),
            }
        }
        panic!("the picture never arrived");
    }

    /// BUG-0127: a picture `egui::Image` is given - an S3 object, an API
    /// response, a file in the Editor - with a side over the texture limit
    /// is drawn from a texture scaled to fit it, and still laid out at its
    /// own size. Handed over whole it ended the app.
    #[test]
    fn a_picture_over_the_texture_limit_is_shown_scaled() {
        let ctx = egui::Context::default();
        crate::icons::install_image_loaders(&ctx);
        let max = ctx.input(|i| i.max_texture_side);
        let wide = max + 952;
        ctx.include_bytes("bytes://texfit-wide.png", png(wide as u32, 4));
        let texture = shown(&ctx, "bytes://texfit-wide.png");
        assert_eq!(texture.size, egui::vec2(wide as f32, 4.0));
        let made = ctx
            .tex_manager()
            .read()
            .meta(texture.id)
            .expect("a texture")
            .size;
        assert_eq!(made, [max, 3], "scaled to the limit, its shape kept");
    }

    #[test]
    fn the_fitted_size_keeps_the_shape_and_no_side_is_lost() {
        use super::fit_size;
        assert_eq!(fit_size([8192, 8192], 8192), None);
        assert_eq!(fit_size([9000, 6000], 8192), Some([8192, 5461]));
        assert_eq!(fit_size([6000, 9000], 8192), Some([5461, 8192]));
        // A sliver keeps one pixel of its short side.
        assert_eq!(fit_size([100_000, 3], 2048), Some([2048, 1]));
    }

    /// What a tool decodes itself is fitted the same way, and left alone
    /// when it fits.
    #[test]
    fn a_decoded_picture_is_fitted_only_when_it_is_over_the_limit() {
        let img = image::DynamicImage::new_rgba8(300, 150);
        assert!(super::fit(&img, 300).is_none());
        let small = super::fit(&img, 100).expect("scaled");
        assert_eq!((small.width(), small.height()), (100, 50));
    }

    /// Forgetting a picture drops what was kept of it, so the same URI
    /// with other bytes is measured again.
    #[test]
    fn a_forgotten_picture_is_measured_again() {
        let ctx = egui::Context::default();
        crate::icons::install_image_loaders(&ctx);
        let max = ctx.input(|i| i.max_texture_side);
        ctx.include_bytes("bytes://texfit-again.png", png(max as u32 + 2, 2));
        let first = shown(&ctx, "bytes://texfit-again.png");
        assert_eq!(first.size.x, max as f32 + 2.0);
        ctx.forget_image("bytes://texfit-again.png");
        ctx.include_bytes("bytes://texfit-again.png", png(20, 10));
        let second = shown(&ctx, "bytes://texfit-again.png");
        assert_eq!(second.size, egui::vec2(20.0, 10.0));
    }

    /// A picture inside the limit is left to egui's own loader, whole.
    #[test]
    fn a_picture_inside_the_texture_limit_is_shown_whole() {
        let ctx = egui::Context::default();
        crate::icons::install_image_loaders(&ctx);
        ctx.include_bytes("bytes://texfit-small.png", png(40, 30));
        let texture = shown(&ctx, "bytes://texfit-small.png");
        assert_eq!(texture.size, egui::vec2(40.0, 30.0));
        let made = ctx
            .tex_manager()
            .read()
            .meta(texture.id)
            .expect("a texture")
            .size;
        assert_eq!(made, [40, 30]);
    }
}
