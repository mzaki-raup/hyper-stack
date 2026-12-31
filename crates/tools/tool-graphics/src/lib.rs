//! HyperStack graphics tool: open a picture (from the editor's project tree
//! or a file dialog), view it, stack operations on it — resize, scale,
//! extend the canvas, rotate, flip, crop, brightness, contrast, hue,
//! saturation, grayscale, invert, blur, sharpen — convert between formats,
//! extract the frames of an icon or build a multi-size ICO, and save. The
//! operations are re-applied to the original, so any step can be removed.
//! The review-only AI assistant sees the picture's metadata and the
//! operation list, never the pixels.

pub mod activity;
pub mod diagram;
pub mod generator;
pub mod meta;
pub mod ops;

use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub use activity::{Function, GraphicsHub, Kind, SharedGraphics};
use hs_core::Services;
use hs_core::tool::{
    Accept, Action, CloseDecision, CommandDescriptor, GRAPHICS_MIME, OpenRequest, Printable,
    Speakable, ToastLevel, Tool, ToolCategory, ToolContext, ToolDescriptor, ToolFactory,
};
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::theme::Theme;
use hs_ui::tip::TipExt;
use image::{DynamicImage, GenericImageView};

use ops::{Format, IMAGE_EXTS, Op};

pub static DESCRIPTOR: ToolDescriptor = ToolDescriptor {
    id: "graphics",
    title_key: "tool-graphics",
    icon: ph::IMAGE,
    category: ToolCategory::Utilities,
    accepts: &[Accept::LocalFile],
};

pub struct GraphicsFactory {
    pub hub: SharedGraphics,
}

impl ToolFactory for GraphicsFactory {
    fn descriptor(&self) -> &ToolDescriptor {
        &DESCRIPTOR
    }
    fn create(&self, services: &Services, restore: Option<serde_json::Value>) -> Box<dyn Tool> {
        let mut t = GraphicsTool {
            hub: self.hub.clone(),
            drafts: Some(services.paths.root().join("graphics").join("drafts")),
            ..Default::default()
        };
        if let Some(kind) = restore
            .as_ref()
            .and_then(|v| v.get("kind"))
            .and_then(|v| v.as_str())
            .and_then(Kind::parse)
        {
            t.kind = kind;
        }
        if let Some(p) = restore
            .as_ref()
            .and_then(|v| v.get("path"))
            .and_then(|v| v.as_str())
        {
            let path = Path::new(p);
            // An older saved tab carries no kind; the extension decides
            // whether it was an icon or a picture.
            if restore
                .as_ref()
                .and_then(|v| v.get("kind"))
                .and_then(|v| v.as_str())
                .is_none()
                && path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("ico"))
            {
                t.kind = Kind::Icon;
            }
            // A large picture is decoded off the UI thread, also when its
            // tab is restored: a photograph was decoded in the frame at
            // every start and every workspace switch.
            let _ = t.open_picture(path, services);
        }
        if t.kind == Kind::Diagram && t.diagram.is_none() {
            if let Some(doc) = restore
                .as_ref()
                .and_then(|v| v.get("doc"))
                .and_then(|v| serde_json::from_value::<hs_diagram::DiagramDoc>(v.clone()).ok())
            {
                t.diagram = Some(Box::new(diagram::DiagramState::from_doc(doc)));
            } else {
                t.diagram = Some(Box::new(diagram::DiagramState::blank()));
            }
        }
        if t.kind == Kind::Generator {
            let mut g = generator::GeneratorState::new();
            if let Some(v) = restore.as_ref() {
                if let Some(prompt) = v.get("prompt").and_then(|p| p.as_str()) {
                    g.prompt = prompt.to_string();
                }
                if let Some(kind) = v.get("diagram_kind").and_then(|k| k.as_str()) {
                    g.kind = if kind == "architecture" {
                        hs_diagram::DiagramKind::Architecture
                    } else {
                        hs_diagram::DiagramKind::Flow
                    };
                }
                if let Some(doc) = v
                    .get("doc")
                    .and_then(|d| serde_json::from_value::<hs_diagram::DiagramDoc>(d.clone()).ok())
                {
                    g.doc = Some(doc);
                }
            }
            t.generator = Some(Box::new(g));
        }
        if let Some(ops) = restore
            .as_ref()
            .and_then(|v| v.get("ops"))
            .and_then(|v| serde_json::from_value::<Vec<Op>>(v.clone()).ok())
        {
            t.ops = ops;
            t.dirty = true;
        }
        Box::new(t)
    }
}

pub use hs_core::sniff::is_image_path;

#[derive(Default)]
struct Controls {
    width: u32,
    height: u32,
    keep_aspect: bool,
    scale: f32,
    extend: [u32; 4],
    extend_colour: [u8; 4],
    crop: [u32; 4],
    brightness: i32,
    contrast: f32,
    hue: i32,
    saturation: f32,
    blur: f32,
    sharpen: f32,
    ico_sizes: [bool; 7],
    transparent_colour: [u8; 4],
    transparent_tolerance: u8,
}

/// Which part of the crop placeholder a drag took hold of.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum CropGrip {
    Move,
    N,
    S,
    E,
    W,
    Ne,
    Nw,
    Se,
    Sw,
    /// A drag that started outside the rectangle draws a new one.
    New,
}

/// A picture as work still to do: called where the render may take its
/// time.
type Picture = Box<dyn FnOnce() -> DynamicImage + Send>;

/// What a native file dialog was asked for.
enum GfxAsk {
    /// Where the picture goes, as it was when Save As was pressed.
    SaveAs {
        make: Picture,
        format: Format,
        quality: u8,
    },
    /// Where the icon file of these sizes goes.
    Ico { make: Picture, sizes: Vec<u32> },
    /// A picture to open; `icon` when asked from the Icon function.
    Open { icon: bool },
}

pub struct GraphicsTool {
    hub: SharedGraphics,
    /// The file dialog asked for and what it was for (BUG-0098).
    file_ask: hs_core::file_dialog::FileAsk<GfxAsk>,
    /// A picture or an icon being encoded and written off the UI thread,
    /// and the kind it is saved as; the status bar says Saving (BUG-0099).
    saving: Option<(Kind, Saving)>,
    /// Whether the Image / Icon editor's Properties column is shown; its
    /// toggle is the first item of the toolbar (owner, 2026-11-06).
    show_settings: bool,
    kind: Kind,
    path: Option<PathBuf>,
    /// Shared with the render on the blocking pool, never copied for it.
    original: Option<Arc<DynamicImage>>,
    original_bytes: Vec<u8>,
    /// A picture being read and decoded off the UI thread; the pane says
    /// Loading (BUG-0086).
    opening: Option<(PathBuf, hs_core::runtime::Offload<Result<Decoded, String>>)>,
    /// The picture being rendered off the UI thread. One at a time: a
    /// change made meanwhile leaves its flag set and is rendered next.
    rendering: Option<hs_core::runtime::Offload<Rendered>>,
    ops: Vec<Op>,
    /// Snapshots before each edit, capped by Settings → General → Behaviour.
    undo_stack: Vec<Vec<Op>>,
    redo_stack: Vec<Vec<Op>>,
    undo_limit: usize,
    current: Option<DynamicImage>,
    texture: Option<egui::TextureHandle>,
    dirty: bool,
    /// The picture after the committed operations; the Adjust sliders are
    /// previewed on top of it without re-running the whole list.
    base: Option<Arc<DynamicImage>>,
    /// A slider moved: re-render the preview layer (debounced a little so
    /// a blur does not run on every pointer event).
    preview_dirty: bool,
    preview_at: Option<std::time::Instant>,
    zoom: f32,
    format: Format,
    quality: u8,
    controls: Controls,
    frames: Vec<(u32, u32, DynamicImage)>,
    error: Option<String>,
    assistant: hs_ui::ai_assistant::AssistantPanel,
    /// The crop placeholder is shown on the canvas and can be dragged.
    crop_select: bool,
    /// The next click on the picture picks the colour to make transparent.
    pick_transparent: bool,
    /// The diagram editor, when this tab is a `.hdiag` document.
    diagram: Option<Box<diagram::DiagramState>>,
    /// The diagram generator, when this tab is a prompt/preview surface.
    generator: Option<Box<generator::GeneratorState>>,
    /// Where a diagram tab writes its close-time draft.
    drafts: Option<PathBuf>,
    /// The stable draft file this tab has been autosaving into.
    draft_path: Option<PathBuf>,
    draft_at: Option<std::time::Instant>,
    /// The revision of the document the draft file holds.
    draft_rev: u64,
    /// An active drag: the grip, the rectangle when it started and the
    /// press position in image pixels.
    crop_drag: Option<(CropGrip, [u32; 4], egui::Pos2)>,
    /// Bumped whenever the shown picture is re-rendered, so the assistant's
    /// attachment (a PNG of it) is encoded once per change, not per frame.
    render_version: u64,
    /// The `render_version` whose picture is already on the assistant, so
    /// the attachment is not rebuilt and re-cloned every frame.
    attach_sent: Option<u64>,
    /// The loaded file's own properties, read once when it is opened.
    /// Cleared with the picture, because they describe the file.
    properties: Option<Vec<meta::Property>>,
    attach_cache: Option<(u64, hs_core::ai::ImagePart)>,
    /// The Generate Picture form in the assistant column.
    generate: GenState,
    /// The New Image dialog, while it is open.
    new_image: Option<NewImage>,
    /// A Recent change waiting for its confirmation (CR-0067):
    /// `Some(None)` clears Recent, `Some(Some(path))` removes that entry.
    confirm_recent: Option<Option<String>>,
}

/// What a finished generation produced: a picture, a description, or
/// nothing because it was stopped.
enum GenOutcome {
    Picture(Vec<u8>),
    Text(String),
    Stopped,
}

/// Where a picture generation lands: the outcome, or why it failed.
type GenSlot = std::sync::Arc<parking_lot::Mutex<Option<Result<GenOutcome, String>>>>;

/// What the form asks for: one of the four picture jobs, or a description
/// of the picture (fal.ai only, through its Describe model).
#[derive(Clone, Copy, PartialEq, Eq)]
enum GenJob {
    Picture(hs_core::ai::ImageJob),
    Describe,
}

impl GenJob {
    const ALL: [GenJob; 5] = [
        GenJob::Picture(hs_core::ai::ImageJob::Generate),
        GenJob::Picture(hs_core::ai::ImageJob::Edit),
        GenJob::Picture(hs_core::ai::ImageJob::Enhance),
        GenJob::Picture(hs_core::ai::ImageJob::Upscale),
        GenJob::Describe,
    ];
    fn index(self) -> usize {
        match self {
            GenJob::Picture(hs_core::ai::ImageJob::Generate) => 0,
            GenJob::Picture(hs_core::ai::ImageJob::Edit) => 1,
            GenJob::Picture(hs_core::ai::ImageJob::Enhance) => 2,
            GenJob::Picture(hs_core::ai::ImageJob::Upscale) => 3,
            GenJob::Describe => 4,
        }
    }
    fn needs_source(self) -> bool {
        match self {
            GenJob::Picture(j) => j.needs_source(),
            GenJob::Describe => true,
        }
    }
    /// The purpose a fal.ai provider's model is chosen for.
    fn purpose(self) -> hs_core::ai_fal::FalPurpose {
        match self {
            GenJob::Picture(j) => hs_core::ai_fal::FalPurpose::of(j),
            GenJob::Describe => hs_core::ai_fal::FalPurpose::Describe,
        }
    }
    fn needs_prompt(self) -> bool {
        matches!(
            self,
            GenJob::Picture(hs_core::ai::ImageJob::Generate | hs_core::ai::ImageJob::Edit)
        )
    }
}

/// The Generate Picture form: what to ask for and the request in flight.
struct GenState {
    prompt: String,
    /// The image model name the provider takes, one per job (1min.AI: SDXL,
    /// Flux or GPT Image for generation; Dzine, Clipdrop, Ideogram… for an
    /// edit; Dzine for an enhancement; Stable Image, Recraft… for an
    /// upscale; a fal.ai endpoint id for any of the five). Empty means the
    /// job's default, or the fal.ai provider's choice for that purpose.
    models: [String; 5],
    /// The provider `models` were typed for.
    models_for: String,
    provider: String,
    job: GenJob,
    /// How far an edit may depart from the picture (0-1).
    strength: f32,
    /// The request in flight: where its outcome lands, and the Job that
    /// runs it (so Stop can cancel it).
    running: Option<(GenSlot, hs_core::jobs::JobHandle)>,
    /// What the Describe job last answered.
    description: Option<String>,
}

impl Default for GenState {
    fn default() -> Self {
        Self {
            prompt: String::new(),
            models: Default::default(),
            models_for: String::new(),
            provider: String::new(),
            job: GenJob::Picture(hs_core::ai::ImageJob::Generate),
            strength: 0.5,
            running: None,
            description: None,
        }
    }
}

impl GenState {
    /// The model for the selected job: what was typed, else (for 1min.AI)
    /// the job's default, or (for fal.ai) the provider's choice for the
    /// purpose; a self-hosted server's empty model means the provider's
    /// own checkpoint.
    fn model(&self, provider: &ImageProvider) -> String {
        let typed = self.models[self.job.index()].trim();
        if !typed.is_empty() {
            return typed.to_string();
        }
        match (provider.kind, self.job) {
            (hs_core::ai::Provider::Fal, job) => provider.fal.get(job.purpose()).to_string(),
            (hs_core::ai::Provider::OneMin, GenJob::Picture(job)) => {
                job.default_model().to_string()
            }
            _ => String::new(),
        }
    }
}

/// An image-capable provider as the Generate Picture form lists it.
#[derive(Clone)]
struct ImageProvider {
    id: String,
    name: String,
    kind: hs_core::ai::Provider,
    /// The endpoint, for the provider's mark (CR-0081).
    base_url: String,
    checkpoint: String,
    /// fal.ai's model per purpose (empty elsewhere).
    fal: hs_core::ai_fal::FalModels,
}

/// The New Image dialog's fields.
struct NewImage {
    width: u32,
    height: u32,
    background: [u8; 4],
    transparent: bool,
}

impl Default for NewImage {
    fn default() -> Self {
        Self {
            width: 1024,
            height: 1024,
            background: [255, 255, 255, 255],
            transparent: false,
        }
    }
}

impl Default for GraphicsTool {
    fn default() -> Self {
        Self {
            hub: GraphicsHub::memory(),
            file_ask: Default::default(),
            saving: None,
            kind: Kind::Image,
            path: None,
            original: None,
            original_bytes: Vec::new(),
            opening: None,
            rendering: None,
            ops: Vec::new(),
            undo_stack: Vec::new(),
            show_settings: true,
            redo_stack: Vec::new(),
            undo_limit: 20,
            current: None,
            texture: None,
            dirty: false,
            base: None,
            preview_dirty: false,
            preview_at: None,
            zoom: 0.0,
            format: Format::Png,
            quality: 90,
            controls: Controls {
                keep_aspect: true,
                scale: 2.0,
                extend_colour: [255, 255, 255, 255],
                blur: 0.0,
                sharpen: 0.0,
                ico_sizes: [true, false, true, true, false, false, true],
                transparent_colour: [255, 255, 255, 255],
                transparent_tolerance: 24,
                ..Default::default()
            },
            frames: Vec::new(),
            error: None,
            assistant: hs_ui::ai_assistant::AssistantPanel::default(),
            crop_select: false,
            pick_transparent: false,
            diagram: None,
            generator: None,
            drafts: None,
            draft_path: None,
            draft_at: None,
            draft_rev: 0,
            crop_drag: None,
            render_version: 0,
            attach_sent: None,
            properties: None,
            attach_cache: None,
            generate: GenState::default(),
            new_image: None,
            confirm_recent: None,
        }
    }
}

const ICO_SIZES: [u32; 7] = [16, 24, 32, 48, 64, 128, 256];

/// Shared instruction for the Graphics assistant quick actions: ask for a
/// complete document we can Replace or Append, with a concrete example.
const DIAGRAM_JSON_HINT: &str = r##"

When the answer changes the diagram, include the complete .hdiag document as a
```json fenced block so I can Replace or Append it. Example:
{"schema":2,"kind":"flow","title":"Checkout","subtitle":"","page":{"size":"fit","margin":24,"background":"#ffffff"},"nodes":[{"id":"start","label":"Start","kind":"start_end","x":0,"y":0,"w":0,"h":0}],"edges":[],"groups":[],"auto_layout":true}
Keep ids unique and endpoint ids valid.
"##;

/// From this size a picture file is read and decoded on the blocking
/// pool, with its tab saying Loading (BUG-0086). A smaller one - an icon,
/// a screenshot - is decoded where it is asked for: that is quick, it
/// keeps "this is not a picture" a toast with no tab left behind, and a
/// frame of Loading for every icon would be noise. What held the window
/// was the photograph: megabytes on disk, tens of megabytes once decoded.
const OFF_THREAD_BYTES: u64 = 256 * 1024;

/// A picture file read and decoded: its bytes, the picture, and the
/// frames inside it when it is an icon.
struct Decoded {
    bytes: Vec<u8>,
    img: DynamicImage,
    frames: Vec<(u32, u32, DynamicImage)>,
}

/// Read and decode the picture at `path`. Disk and CPU only, so it runs
/// on any thread.
fn decode_image(path: &Path) -> Result<Decoded, String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let img = image::load_from_memory(&bytes).map_err(|e| e.to_string())?;
    let frames = ops::ico_frames(&bytes);
    Ok(Decoded { bytes, img, frames })
}

/// A finished render: the picture after the committed operations (kept,
/// so the next slider move starts from it), the picture as shown, and its
/// pixels for the texture.
struct Rendered {
    base: Arc<DynamicImage>,
    img: DynamicImage,
    colour: egui::ColorImage,
}

/// Render `original`: the committed `ops` over it - or `base`, which is
/// that already - then the sliders' `pending` operations. The pixels for
/// the texture are scaled to fit `max_side`, the longest side a texture
/// can have, when the picture is over it: handed over whole it ended the
/// app (BUG-0127). `img` stays whole for what is edited and saved.
fn render(
    original: &DynamicImage,
    base: Option<Arc<DynamicImage>>,
    ops: &[Op],
    pending: &[Op],
    max_side: usize,
) -> Rendered {
    let base = base.unwrap_or_else(|| Arc::new(ops::apply_all(original, ops)));
    let img = ops::apply_all(&base, pending);
    let rgba = match hs_ui::texfit::fit(&img, max_side) {
        Some(small) => small.to_rgba8(),
        None => img.to_rgba8(),
    };
    let (w, h) = rgba.dimensions();
    let colour = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], rgba.as_raw());
    Rendered { base, img, colour }
}

/// `.hdiag` or the Release 2 alias `.diagram.json`.
fn is_diagram_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("hdiag"))
        || path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.to_ascii_lowercase().ends_with(".diagram.json"))
}

impl GraphicsTool {
    fn load(&mut self, path: &Path) -> Result<(), String> {
        if is_diagram_path(path) {
            let state = diagram::DiagramState::open_path(path)?;
            self.kind = Kind::Diagram;
            self.diagram = Some(Box::new(state));
            self.path = Some(path.to_path_buf());
            return Ok(());
        }
        let decoded = decode_image(path)?;
        self.apply_decoded(path, decoded);
        Ok(())
    }

    /// Open the file at `path`: here and now when it is a diagram or a
    /// small picture, on the blocking pool when it is a picture of
    /// [`OFF_THREAD_BYTES`] or more. An error is one found here; a large
    /// picture that cannot be decoded says so in its pane.
    fn open_picture(&mut self, path: &Path, services: &Services) -> Result<(), String> {
        let large = !is_diagram_path(path)
            && std::fs::metadata(path).is_ok_and(|m| m.len() >= OFF_THREAD_BYTES);
        if large {
            self.load_soon(path, services);
            return Ok(());
        }
        self.load(path)
    }

    /// Open the picture at `path` without reading it here: the file is
    /// read and decoded on the blocking pool - a photograph is tens of
    /// megabytes of pixels once decoded, and that was done in the frame of
    /// the click (BUG-0086). The pane says Loading until `poll_opening`
    /// has the picture; a failure is said there too.
    fn load_soon(&mut self, path: &Path, services: &Services) {
        let file = path.to_path_buf();
        self.error = None;
        // The tab is this file's from now, not from when it is decoded:
        // a layout saved meanwhile must still name it.
        self.path = Some(path.to_path_buf());
        self.opening = Some((
            path.to_path_buf(),
            services.runtime.offload(move || decode_image(&file)),
        ));
    }

    /// Take the picture `load_soon` asked for, once it is decoded.
    fn poll_opening(&mut self) {
        let Some((_, work)) = &self.opening else {
            return;
        };
        let Some(done) = work.take() else {
            return;
        };
        let Some((path, _)) = self.opening.take() else {
            return;
        };
        match done {
            Ok(decoded) => self.apply_decoded(&path, decoded),
            Err(e) => self.error = Some(e),
        }
    }

    /// Make a decoded picture the one this tab shows.
    fn apply_decoded(&mut self, path: &Path, decoded: Decoded) {
        let Decoded { bytes, img, frames } = decoded;
        self.frames = frames;
        let (w, h) = img.dimensions();
        self.controls.width = w;
        self.controls.height = h;
        self.controls.crop = [0, 0, w, h];
        self.format = path
            .extension()
            .and_then(|e| e.to_str())
            .and_then(Format::from_ext)
            .unwrap_or(Format::Png);
        self.path = Some(path.to_path_buf());
        self.original = Some(Arc::new(img));
        self.original_bytes = bytes;
        self.properties = None;
        self.ops.clear();
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.current = None;
        self.texture = None;
        // A render of the picture that was here is not this one's.
        self.rendering = None;
        self.base = None;
        self.dirty = true;
        self.error = None;
        let title = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| self.kind.as_str().to_string());
        self.hub
            .lock()
            .touch(self.kind, &title, Some(path.to_string_lossy().to_string()));
    }

    fn remember(&mut self) {
        self.undo_stack.push(self.ops.clone());
        let limit = self.undo_limit.clamp(1, 100);
        while self.undo_stack.len() > limit {
            self.undo_stack.remove(0);
        }
        self.redo_stack.clear();
    }

    fn undo_edit(&mut self) {
        if let Some(previous) = self.undo_stack.pop() {
            self.redo_stack
                .push(std::mem::replace(&mut self.ops, previous));
            self.dirty = true;
        }
    }

    fn redo_edit(&mut self) {
        if let Some(next) = self.redo_stack.pop() {
            self.undo_stack.push(std::mem::replace(&mut self.ops, next));
            self.dirty = true;
        }
    }

    fn push(&mut self, op: Op) {
        self.remember();
        self.ops.push(op);
        self.dirty = true;
    }

    /// The Adjust sliders that are not at their neutral value, as the
    /// operations they would commit, in panel order.
    fn pending_ops(&self) -> Vec<Op> {
        let c = &self.controls;
        let mut out = Vec::new();
        if c.brightness != 0 {
            out.push(Op::Brightness {
                value: c.brightness,
            });
        }
        if c.contrast != 0.0 {
            out.push(Op::Contrast { value: c.contrast });
        }
        if c.hue != 0 {
            out.push(Op::Hue { degrees: c.hue });
        }
        if c.saturation != 0.0 {
            out.push(Op::Saturation {
                value: c.saturation,
            });
        }
        if c.blur > 0.0 {
            out.push(Op::Blur { sigma: c.blur });
        }
        if c.sharpen > 0.0 {
            out.push(Op::Sharpen {
                sigma: c.sharpen,
                threshold: 2,
            });
        }
        out
    }

    /// Turn the live slider preview into committed operations.
    fn commit_pending(&mut self) {
        let pending = self.pending_ops();
        if pending.is_empty() {
            return;
        }
        self.remember();
        self.ops.extend(pending);
        let c = &mut self.controls;
        c.brightness = 0;
        c.contrast = 0.0;
        c.hue = 0;
        c.saturation = 0.0;
        c.blur = 0.0;
        c.sharpen = 0.0;
        self.dirty = true;
    }

    /// A slider moved: show it on the picture shortly.
    fn preview_changed(&mut self) {
        self.preview_dirty = true;
        self.preview_at = Some(std::time::Instant::now());
    }

    /// Keep the picture on screen in step with the operations and the
    /// sliders. The render itself - every committed operation over the
    /// original when one changed, the sliders' over that, and the copy to
    /// a texture's pixels - runs on the blocking pool: it ran here, on
    /// the whole picture, every 60 ms while a slider was dragged
    /// (BUG-0086). This only starts a render when one is due and none is
    /// running, and shows the one that has finished.
    fn refresh(&mut self, ctx: &egui::Context, services: &Services) {
        const SETTLE: std::time::Duration = std::time::Duration::from_millis(60);
        if let Some(done) = self.rendering.as_ref().and_then(|w| w.take()) {
            self.rendering = None;
            self.show_rendered(ctx, done);
        }
        if self.rendering.is_some() {
            // What changed meanwhile keeps its flag and is rendered next.
            return;
        }
        if self.dirty {
            self.preview_dirty = true;
            self.preview_at = None;
        }
        if !self.preview_dirty {
            return;
        }
        if let Some(at) = self.preview_at {
            let since = at.elapsed();
            if since < SETTLE {
                ctx.request_repaint_after(SETTLE - since);
                return;
            }
        }
        // The committed operations changed, or there is no picture of
        // them yet: the render starts from the original.
        let rebuild = self.dirty || self.base.is_none();
        self.dirty = false;
        self.preview_dirty = false;
        let Some(original) = self.original.clone() else {
            self.base = None;
            self.current = None;
            self.texture = None;
            return;
        };
        let base = self.base.clone().filter(|_| !rebuild);
        let (ops, pending) = (self.ops.clone(), self.pending_ops());
        let max_side = hs_ui::texfit::max_side(ctx);
        self.rendering = Some(
            services
                .runtime
                .offload(move || render(&original, base, &ops, &pending, max_side)),
        );
    }

    /// Put a finished render on screen.
    fn show_rendered(&mut self, ctx: &egui::Context, rendered: Rendered) {
        let Rendered { base, img, colour } = rendered;
        self.base = Some(base);
        // The picture's size, not the texture's: over the texture limit
        // the texture is the smaller of the two (BUG-0127).
        let (w, h) = (img.width(), img.height());
        self.texture = Some(ctx.load_texture(
            format!("hs-graphics-{}", hs_core::new_id()),
            colour,
            egui::TextureOptions::LINEAR,
        ));
        self.render_version += 1;
        self.controls.width = w;
        self.controls.height = h;
        // The crop placeholder follows the picture: a rectangle left over
        // from a bigger picture is clamped, an empty or out-of-range one
        // becomes the whole picture.
        let [x, y, cw, ch] = self.controls.crop;
        self.controls.crop = if cw == 0 || ch == 0 || x >= w || y >= h {
            [0, 0, w, h]
        } else {
            [x, y, cw.min(w - x), ch.min(h - y)]
        };
        self.current = Some(img);
    }

    /// The size the canvas lays the picture out at: its own, so the zoom
    /// figure, the crop rectangle and the colour picker count its pixels.
    /// Over the texture limit the texture is smaller and is stretched
    /// over it (BUG-0127).
    fn picture_size(&self, texture: &egui::TextureHandle) -> egui::Vec2 {
        self.current.as_ref().map_or(texture.size_vec2(), |p| {
            egui::vec2(p.width() as f32, p.height() as f32)
        })
    }

    /// The picture as the operations and the sliders make it right now,
    /// for what leaves the tab - a saved file, an icon. `current` is the
    /// last finished render, and a render takes time; while one is due or
    /// running this makes the picture here instead, so nothing is ever
    /// saved one step behind the screen.
    fn current_now(&self) -> Option<DynamicImage> {
        self.current_later().map(|make| make())
    }

    /// [`current_now`](Self::current_now) as work to do elsewhere: what
    /// the picture is made of is taken now, and the render - where one is
    /// due or running - happens where the answer is called for. A save
    /// calls it on the blocking pool (BUG-0099).
    fn current_later(&self) -> Option<Picture> {
        if !(self.dirty || self.preview_dirty || self.rendering.is_some()) {
            let img = self.current.clone()?;
            return Some(Box::new(move || img));
        }
        let original = self.original.clone()?;
        let (ops, pending) = (self.ops.clone(), self.pending_ops());
        Some(Box::new(move || {
            let base = ops::apply_all(&original, &ops);
            ops::apply_all(&base, &pending)
        }))
    }

    /// The shown picture as a PNG for the assistant, at most 1024 px on a
    /// side (enough to describe, small enough to send), cached per render.
    fn attachment_part(&mut self) -> Option<hs_core::ai::ImagePart> {
        if let Some((v, part)) = &self.attach_cache
            && *v == self.render_version
        {
            return Some(part.clone());
        }
        let img = self.current.as_ref()?;
        let small = if img.width() > 1024 || img.height() > 1024 {
            img.thumbnail(1024, 1024)
        } else {
            img.clone()
        };
        // PNG while it is small, JPEG once it is not. A 1024 px PNG of a
        // *photograph* is about 2 MB - 2.8 MB once base64'd into the
        // request body - and a service whose model cannot read pictures
        // may tokenise all of it as text, which is what hung the
        // assistant on LM Studio (owner's report, 2026-10-24). But a
        // screenshot, diagram or icon compresses to a couple of hundred
        // KB as PNG and is the one case where JPEG does visible harm: it
        // smears small text, which the model is often being asked to
        // read. So the format follows the measurement rather than a
        // guess, and transparency keeps PNG regardless - flattening it
        // onto a colour would change what is being asked about.
        let png = ops::encode(&small, Format::Png, 100).ok()?;
        let part = if png.len() <= PNG_BUDGET || has_transparency(&small) {
            hs_core::ai::ImagePart::png(png)
        } else {
            hs_core::ai::ImagePart::jpeg(ops::encode(&small, Format::Jpeg, 82).ok()?)
        };
        self.attach_cache = Some((self.render_version, part.clone()));
        Some(part)
    }

    /// Where a generated or new picture is kept: a draft under the Graphics
    /// folder, which the tab then opens like any file.
    fn image_draft_path(&self, stem: &str) -> Option<PathBuf> {
        let dir = self.drafts.as_ref()?.join("images");
        std::fs::create_dir_all(&dir).ok()?;
        let safe: String = stem
            .chars()
            .map(|c| {
                if c.is_alphanumeric() || c == '-' {
                    c
                } else {
                    '-'
                }
            })
            .take(40)
            .collect();
        Some(dir.join(format!("{safe}-{}.png", &hs_core::new_id()[..8])))
    }

    /// The providers that can make a picture: 1min.AI, fal.ai and the
    /// self-hosted image servers (`Provider::generates_images`).
    fn image_providers(s: &Services) -> Vec<ImageProvider> {
        s.settings
            .read()
            .ai
            .image_providers()
            .into_iter()
            .map(|p| ImageProvider {
                id: p.id,
                name: p.name,
                kind: p.kind,
                base_url: p.base_url,
                checkpoint: p.image.checkpoint,
                fal: p.fal,
            })
            .collect()
    }

    /// The Generate Picture form at the top of the assistant column.
    fn generate_section(&mut self, ui: &mut egui::Ui, s: &Services, theme: &Theme) {
        let providers = Self::image_providers(s);
        egui::CollapsingHeader::new(
            egui::RichText::new(format!(
                "{} {}",
                ph::MAGIC_WAND,
                s.t("gfx-ai-generate-title")
            ))
            .strong(),
        )
        .id_salt("gfx-generate")
        .default_open(false)
        .show(ui, |ui| {
            // The form never takes more than its share of the column: the
            // assistant below needs room for its conversation and its
            // input. Expanded, it used to push them off the bottom and
            // paint over them (owner's screenshot, 2026-10-23).
            let max_h = (ui.available_height() * 0.55).max(150.0);
            egui::ScrollArea::vertical()
                .id_salt("gfx-generate-scroll")
                .max_height(max_h)
                .auto_shrink([false, true])
                .show(ui, |ui| self.generate_form(ui, s, theme, &providers));
        });
        ui.separator();
    }

    /// The fields of the Generate Picture form, inside its scroll area.
    fn generate_form(
        &mut self,
        ui: &mut egui::Ui,
        s: &Services,
        theme: &Theme,
        providers: &[ImageProvider],
    ) {
        {
            form::hint(ui, theme, &s.t("gfx-ai-generate-hint"));
            if providers.is_empty() {
                form::note(
                    ui,
                    theme,
                    hs_ui::icons::INFO,
                    &s.t("gfx-ai-generate-no-provider"),
                );
                return;
            }
            if !providers.iter().any(|p| p.id == self.generate.provider) {
                self.generate.provider = providers[0].id.clone();
            }
            let provider = providers
                .iter()
                .find(|p| p.id == self.generate.provider)
                .cloned()
                .unwrap_or_else(|| providers[0].clone());
            // The model fields belong to one provider: a 1min.AI model id
            // means nothing to a WebUI, whose "model" is a checkpoint.
            if self.generate.models_for != provider.id {
                self.generate.models_for = provider.id.clone();
                self.generate.models = Default::default();
            }
            use hs_core::ai::ImageJob;
            let fal = provider.kind == hs_core::ai::Provider::Fal;
            // Without a picture only a new one can be asked for, and only
            // fal.ai describes one.
            if self.current.is_none() || (self.generate.job == GenJob::Describe && !fal) {
                self.generate.job = GenJob::Picture(ImageJob::Generate);
            }
            ui.add_enabled_ui(self.current.is_some(), |ui| {
                ui.horizontal_wrapped(|ui| {
                    for job in GenJob::ALL {
                        let key = match job {
                            GenJob::Picture(ImageJob::Generate) => "gfx-ai-job-generate",
                            GenJob::Picture(ImageJob::Edit) => "gfx-ai-job-edit",
                            GenJob::Picture(ImageJob::Enhance) => "gfx-ai-job-enhance",
                            GenJob::Picture(ImageJob::Upscale) => "gfx-ai-job-upscale",
                            GenJob::Describe if fal => "gfx-ai-job-describe",
                            GenJob::Describe => continue,
                        };
                        hs_ui::form::selectable_value(ui, &mut self.generate.job, job, s.t(key));
                    }
                });
            });
            let job = self.generate.job;
            form::hint(
                ui,
                theme,
                &s.t(match job {
                    GenJob::Picture(ImageJob::Generate) => "gfx-ai-job-generate-hint",
                    GenJob::Picture(ImageJob::Edit) => "gfx-ai-job-edit-hint",
                    GenJob::Picture(ImageJob::Enhance) => "gfx-ai-job-enhance-hint",
                    GenJob::Picture(ImageJob::Upscale) => "gfx-ai-job-upscale-hint",
                    GenJob::Describe => "gfx-ai-job-describe-hint",
                }),
            );
            let model_slot = job.index();
            let hosted = provider.kind == hs_core::ai::Provider::OneMin;
            if hosted && self.generate.models[model_slot].is_empty() {
                // SDXL 1.0 / Dzine / Stable Image (owner's choice, and the
                // documented 1min.AI models for each job). A self-hosted
                // server's empty field means its provider's checkpoint; a
                // fal.ai provider's means its choice for the purpose.
                self.generate.models[model_slot] = match job {
                    GenJob::Picture(j) => j.default_model().into(),
                    GenJob::Describe => String::new(),
                };
            }
            egui::Grid::new("gfx-generate-grid")
                .num_columns(2)
                .spacing([10.0, 6.0])
                .show(ui, |ui| {
                    ui.label(s.t("gfx-ai-generate-provider"));
                    hs_ui::form::match_field_height(ui);
                    // The provider's mark leads the closed box and every
                    // row (CR-0081).
                    let mark = |p: &ImageProvider| {
                        form::Mark::conn(hs_ui::icons::ai_provider_icon(p.kind, &p.base_url), theme)
                    };
                    let grown =
                        hs_ui::form::growing_combo(ui, egui::Id::new("gfx-generate-provider"))
                            .width(ui.available_width());
                    form::mark_combo(ui, grown, mark(&provider), provider.name.clone(), |ui| {
                        for p in providers {
                            form::mark_selectable_value(
                                ui,
                                &mut self.generate.provider,
                                p.id.clone(),
                                mark(p),
                                &p.name,
                            );
                        }
                    });
                    ui.end_row();
                    // A self-hosted Upscale runs the provider's upscale
                    // model, not a checkpoint, so the row would mislead.
                    // An Enhance does re-sample through the checkpoint.
                    if hosted || fal || job != GenJob::Picture(ImageJob::Upscale) {
                        ui.label(s.t(if hosted || fal {
                            "gfx-ai-generate-model"
                        } else {
                            "gfx-ai-checkpoint"
                        }));
                        let hint = if hosted {
                            String::new()
                        } else if fal {
                            let chosen = provider.fal.get(job.purpose());
                            if chosen.is_empty() {
                                s.t("gfx-ai-fal-model-unset")
                            } else {
                                chosen.to_string()
                            }
                        } else if provider.checkpoint.is_empty() {
                            s.t("gfx-ai-checkpoint-server")
                        } else {
                            provider.checkpoint.clone()
                        };
                        ui.add(
                            hs_ui::form::line_edit(&mut self.generate.models[model_slot])
                                .hint_text(hint)
                                .desired_width(f32::INFINITY),
                        );
                        ui.end_row();
                    }
                    if job == GenJob::Picture(ImageJob::Edit) {
                        ui.label(s.t("gfx-ai-edit-strength"));
                        ui.add(hs_ui::scroll::Wheel(
                            egui::Slider::new(&mut self.generate.strength, 0.0..=1.0)
                                .show_value(false)
                                .trailing_fill(true),
                        ))
                        .tip(s.t("gfx-ai-edit-strength-hint"));
                        ui.end_row();
                    }
                });
            ui.add(
                egui::TextEdit::multiline(&mut self.generate.prompt)
                    .hint_text(s.t(match job {
                        GenJob::Picture(ImageJob::Generate) => "gfx-ai-generate-prompt-hint",
                        GenJob::Picture(ImageJob::Edit) => "gfx-ai-edit-prompt-hint",
                        GenJob::Picture(ImageJob::Enhance) => "gfx-ai-enhance-prompt-hint",
                        GenJob::Picture(ImageJob::Upscale) => "gfx-ai-upscale-prompt-hint",
                        GenJob::Describe => "gfx-ai-describe-prompt-hint",
                    }))
                    .desired_rows(3)
                    .desired_width(f32::INFINITY),
            );
            ui.horizontal(|ui| {
                let busy = self.generate.running.is_some();
                if busy {
                    ui.spinner();
                    if let Some((_, handle)) = &self.generate.running
                        && ui
                            .button(format!("{} {}", ph::STOP, s.t("gfx-ai-stop")))
                            .clicked()
                    {
                        s.jobs.cancel(handle.id());
                    }
                }
                // Enhancing, upscaling and describing need no prompt; the
                // others do.
                let can = !busy && (!job.needs_prompt() || !self.generate.prompt.trim().is_empty());
                let label = s.t(match job {
                    GenJob::Picture(ImageJob::Generate) => "gfx-ai-generate",
                    GenJob::Picture(ImageJob::Edit) => "gfx-ai-edit",
                    GenJob::Picture(ImageJob::Enhance) => "gfx-ai-enhance",
                    GenJob::Picture(ImageJob::Upscale) => "gfx-ai-upscale",
                    GenJob::Describe => "gfx-ai-describe",
                });
                if ui
                    .add_enabled(can, egui::Button::new(format!("{} {label}", ph::SPARKLE)))
                    .clicked()
                {
                    self.start_generation(s);
                }
            });
            if let Some(text) = &self.generate.description {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(s.t("gfx-ai-description")).strong());
                    if ui
                        .small_button(format!("{} {}", ph::COPY, s.t("gfx-ai-copy")))
                        .clicked()
                    {
                        ui.ctx().copy_text(text.clone());
                    }
                });
                ui.add(egui::Label::new(text.as_str()).wrap());
            }
        }
    }

    fn start_generation(&mut self, s: &Services) {
        let provider = {
            let settings = s.settings.read();
            settings
                .ai
                .providers
                .iter()
                .find(|p| p.id == self.generate.provider)
                .cloned()
        };
        let Some(provider) = provider else {
            return;
        };
        let key = match s.ai_credentials(&provider) {
            Ok(k) => k,
            Err(e) => {
                self.error = Some(e);
                return;
            }
        };
        let cfg = provider.config("");
        let job = self.generate.job;
        let model = self.generate.model(&ImageProvider {
            id: provider.id.clone(),
            name: provider.name.clone(),
            kind: provider.kind,
            base_url: provider.base_url.clone(),
            checkpoint: provider.image.checkpoint.clone(),
            fal: provider.fal.clone(),
        });
        let prompt = self.generate.prompt.trim().to_string();
        let strength = self.generate.strength;
        let source = if job.needs_source() {
            self.attachment_part()
        } else {
            None
        };
        let size = self
            .current
            .as_ref()
            .map(|c| (c.width(), c.height()))
            .unwrap_or((1024, 1024));
        let slot: GenSlot = std::sync::Arc::new(parking_lot::Mutex::new(None));
        let out = slot.clone();
        let waker = s.runtime.waker();
        let fal = provider.kind == hs_core::ai::Provider::Fal;
        let title = s.t(match job {
            GenJob::Picture(hs_core::ai::ImageJob::Generate) => "gfx-ai-generate",
            GenJob::Picture(hs_core::ai::ImageJob::Edit) => "gfx-ai-edit",
            GenJob::Picture(hs_core::ai::ImageJob::Enhance) => "gfx-ai-enhance",
            GenJob::Picture(hs_core::ai::ImageJob::Upscale) => "gfx-ai-upscale",
            GenJob::Describe => "gfx-ai-describe",
        });
        // A Job, so it shows in the Jobs panel and Stop can cancel it. A
        // fal.ai request watches the token itself and cancels on the
        // server; any other service's request is simply dropped, which
        // closes its connection.
        let handle = s.jobs.spawn(title, "graphics", move |h| async move {
            let http = hs_core::ai::http_client();
            let token = h.cancel_token();
            let reporter = h.clone();
            let watch = hs_core::ai_fal::Watch {
                cancel: Some(token.clone()),
                on_status: Some(Box::new(move |m: &str| reporter.set_message(m))),
            };
            let work = async {
                match job {
                    GenJob::Describe => {
                        let src = source
                            .as_ref()
                            .ok_or_else(|| "no picture to describe".to_string())?;
                        hs_core::ai::describe_image(&http, &cfg, &key, &model, &prompt, src, watch)
                            .await
                            .map(GenOutcome::Text)
                            .map_err(|e| e.to_string())
                    }
                    GenJob::Picture(job) => hs_core::ai::generate_image_watched(
                        &http,
                        &cfg,
                        &key,
                        job,
                        &model,
                        &prompt,
                        size,
                        source.as_ref(),
                        strength,
                        watch,
                    )
                    .await
                    .map(GenOutcome::Picture)
                    .map_err(|e| e.to_string()),
                }
            };
            let result = if fal {
                work.await
            } else {
                tokio::select! {
                    r = work => r,
                    _ = token.cancelled() => Ok(GenOutcome::Stopped),
                }
            };
            let result = match result {
                Err(_) if h.is_cancelled() => Ok(GenOutcome::Stopped),
                other => other,
            };
            let status = match &result {
                Ok(_) => Ok(()),
                Err(e) => Err(e.clone()),
            };
            *out.lock() = Some(result);
            waker.request_repaint();
            status
        });
        self.generate.running = Some((slot, handle));
    }

    /// A finished generation becomes a draft file and the tab's picture;
    /// a description is shown in the form.
    fn poll_generation(&mut self, cx: &mut ToolContext) {
        let done = self
            .generate
            .running
            .as_ref()
            .and_then(|(r, _)| r.lock().take());
        let Some(result) = done else {
            return;
        };
        self.generate.running = None;
        match result {
            Ok(GenOutcome::Stopped) => {
                cx.toast(ToastLevel::Info, cx.services.t("gfx-ai-stopped"));
            }
            Ok(GenOutcome::Text(text)) => {
                self.generate.description = Some(text);
                cx.toast(ToastLevel::Success, cx.services.t("gfx-ai-described"));
            }
            Ok(GenOutcome::Picture(bytes)) => {
                let stem = self
                    .generate
                    .prompt
                    .split_whitespace()
                    .take(4)
                    .collect::<Vec<_>>()
                    .join("-");
                let stem = if stem.is_empty() { "generated" } else { &stem };
                match self.image_draft_path(stem) {
                    Some(path) => match std::fs::write(&path, &bytes).map_err(|e| e.to_string()) {
                        Ok(()) => match self.load(&path) {
                            Ok(()) => {
                                cx.toast(ToastLevel::Success, cx.services.t("gfx-ai-generated"))
                            }
                            Err(e) => cx.toast(ToastLevel::Error, e),
                        },
                        Err(e) => cx.toast(ToastLevel::Error, e),
                    },
                    None => cx.toast(ToastLevel::Error, "no draft folder".to_string()),
                }
            }
            Err(e) => cx.toast(ToastLevel::Error, e),
        }
    }

    /// The New Image dialog: size and background, then a blank picture
    /// saved as a draft and opened in a new tab.
    fn new_image_dialog(&mut self, ctx: &egui::Context, cx: &mut ToolContext, theme: &Theme) {
        let Some(mut form_state) = self.new_image.take() else {
            return;
        };
        let s = cx.services;
        let mut done: Option<bool> = None;
        let modal = egui::Modal::new(egui::Id::new("gfx-new-image")).show(ctx, |ui| {
            ui.set_width(400.0);
            ui.painter().rect_filled(ui.max_rect(), 8.0, theme.panel_bg);
            ui.heading(s.t("gfx-new-image-title"));
            form::hint(ui, theme, &s.t("gfx-new-image-hint"));
            ui.add_space(6.0);
            egui::Grid::new("gfx-new-image-grid")
                .num_columns(2)
                .spacing([12.0, 8.0])
                .show(ui, |ui| {
                    ui.label(s.t("gfx-new-image-width"));
                    ui.add(hs_ui::scroll::Wheel(
                        egui::DragValue::new(&mut form_state.width)
                            .range(1..=8192)
                            .suffix(" px"),
                    ));
                    ui.end_row();
                    ui.label(s.t("gfx-new-image-height"));
                    ui.add(hs_ui::scroll::Wheel(
                        egui::DragValue::new(&mut form_state.height)
                            .range(1..=8192)
                            .suffix(" px"),
                    ));
                    ui.end_row();
                    ui.label(s.t("gfx-new-image-background"));
                    ui.horizontal(|ui| {
                        ui.add_enabled_ui(!form_state.transparent, |ui| {
                            let mut c = egui::Color32::from_rgb(
                                form_state.background[0],
                                form_state.background[1],
                                form_state.background[2],
                            );
                            if ui.color_edit_button_srgba(&mut c).changed() {
                                form_state.background = [c.r(), c.g(), c.b(), 255];
                            }
                        });
                        ui.checkbox(
                            &mut form_state.transparent,
                            s.t("gfx-new-image-transparent"),
                        );
                    });
                    ui.end_row();
                });
            ui.add_space(10.0);
            hs_ui::dialog::button_row(ui, |ui| {
                if form::primary_button(
                    ui,
                    theme,
                    &format!("{} {}", ph::FILE_PLUS, s.t("gfx-new-image-create")),
                )
                .clicked()
                {
                    done = Some(true);
                }
                if form::button(ui, theme, ph::X, &s.t("cancel")).clicked() {
                    done = Some(false);
                }
            });
        });
        if modal.should_close() && done.is_none() {
            done = Some(false);
        }
        match done {
            Some(true) => {
                let bg = if form_state.transparent {
                    [0, 0, 0, 0]
                } else {
                    form_state.background
                };
                let img = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
                    form_state.width.max(1),
                    form_state.height.max(1),
                    image::Rgba(bg),
                ));
                let written = ops::encode(&img, Format::Png, 100).and_then(|png| {
                    let path = self
                        .image_draft_path("new-image")
                        .ok_or_else(|| "no draft folder".to_string())?;
                    std::fs::write(&path, png).map_err(|e| e.to_string())?;
                    Ok(path)
                });
                match written {
                    Ok(path) => {
                        open_image(cx, &path);
                        cx.toast(ToastLevel::Success, s.t("gfx-new-image-created"));
                    }
                    Err(e) => cx.toast(ToastLevel::Error, e),
                }
            }
            Some(false) => {}
            None => self.new_image = Some(form_state),
        }
    }

    fn info_line(&self) -> String {
        match (&self.original, &self.current) {
            (Some(o), Some(c)) => format!(
                "{}×{} → {}×{} · {} · {}",
                o.width(),
                o.height(),
                c.width(),
                c.height(),
                human_size(self.original_bytes.len()),
                self.path
                    .as_ref()
                    .and_then(|p| p.file_name())
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default()
            ),
            _ => String::new(),
        }
    }

    fn save_as(&mut self) {
        if self.saving.is_some() {
            // One file on its way to disk at a time.
            return;
        }
        self.commit_pending();
        let Some(make) = self.current_later() else {
            return;
        };
        let stem = self
            .path
            .as_ref()
            .and_then(|p| p.file_stem())
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "image".into());
        let (format, quality) = (self.format, self.quality);
        // The picture as it is now goes with the question: what is saved
        // is what was on screen when Save As was pressed.
        self.file_ask.ask(
            GfxAsk::SaveAs {
                make,
                format,
                quality,
            },
            || {
                hs_core::file_dialog::Dialog::new()
                    .set_file_name(format!("{stem}.{}", format.ext()))
                    .add_filter(format.label(), &[format.ext()])
                    .save_file()
            },
        );
    }

    /// What a native file dialog answered, with what it was asked for
    /// (BUG-0098): taken at the start of a frame.
    fn take_file_answer(&mut self, cx: &mut ToolContext) {
        let Some((ask, path)) = self.file_ask.take_one() else {
            return;
        };
        match ask {
            GfxAsk::SaveAs {
                make,
                format,
                quality,
            } => {
                let kind = self.kind;
                self.start_save(cx, kind, path, move || {
                    ops::encode(&make(), format, quality)
                });
            }
            GfxAsk::Ico { make, sizes } => {
                self.start_save(cx, Kind::Icon, path, move || {
                    ops::multi_ico(&make(), &sizes)
                });
            }
            GfxAsk::Open { icon } => {
                if icon {
                    // A file opened from the Icon function is an icon even when it
                    // is a PNG; the new tab is told so explicitly.
                    let body = serde_json::json!({
                        "open_icon": path.to_string_lossy().to_string()
                    })
                    .to_string();
                    cx.open_new_tab(
                        "graphics",
                        Some(OpenRequest::Text {
                            mime: GRAPHICS_MIME.into(),
                            body,
                        }),
                    );
                } else {
                    open_image(cx, &path);
                }
            }
        }
    }

    /// Encode and write on the blocking pool, the status bar saying
    /// Saving; `poll_saving` says how it ended (BUG-0099).
    fn start_save(
        &mut self,
        cx: &mut ToolContext,
        kind: Kind,
        path: PathBuf,
        encode: impl FnOnce() -> Result<Vec<u8>, String> + Send + 'static,
    ) {
        say_saving(cx, &path);
        self.saving = Some((kind, write_off_thread(&cx.services.runtime, path, encode)));
    }

    /// The file a save was writing is on disk, or could not be written.
    fn poll_saving(&mut self, cx: &mut ToolContext) {
        let Some((kind, work)) = &self.saving else {
            return;
        };
        let Some(done) = work.take() else {
            return;
        };
        let kind = *kind;
        self.saving = None;
        if let Some(path) = say_saved(cx, done) {
            let title = path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "image".into());
            self.hub
                .lock()
                .touch(kind, &title, Some(path.to_string_lossy().to_string()));
            self.path = Some(path);
        }
    }

    fn save_ico(&mut self, cx: &mut ToolContext) {
        if self.saving.is_some() {
            return;
        }
        self.commit_pending();
        let Some(make) = self.current_later() else {
            return;
        };
        let sizes: Vec<u32> = ICO_SIZES
            .iter()
            .zip(self.controls.ico_sizes.iter())
            .filter(|(_, on)| **on)
            .map(|(s, _)| *s)
            .collect();
        if sizes.is_empty() {
            cx.toast(ToastLevel::Warning, cx.services.t("gfx-ico-pick-size"));
            return;
        }
        self.file_ask.ask(GfxAsk::Ico { make, sizes }, || {
            hs_core::file_dialog::Dialog::new()
                .set_file_name("icon.ico")
                .add_filter("ICO", &["ico"])
                .save_file()
        });
    }

    /// Render the current picture and open it in a new Icon tab.
    fn convert_to_icon(&mut self, cx: &mut ToolContext) {
        let Some(img) = self.current_now() else {
            return;
        };
        self.hub.lock().set_pending_icon(img);
        cx.open_new_tab(
            "graphics",
            Some(OpenRequest::Text {
                mime: GRAPHICS_MIME.into(),
                body: "{\"new\":\"icon\"}".into(),
            }),
        );
    }

    fn adopt_icon(&mut self, img: image::DynamicImage) {
        let (w, h) = img.dimensions();
        self.kind = Kind::Icon;
        self.path = None;
        self.original_bytes.clear();
        self.original = Some(Arc::new(img.clone()));
        self.properties = None;
        self.current = Some(img);
        self.texture = None;
        self.rendering = None;
        self.base = None;
        self.ops.clear();
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.frames.clear();
        self.controls.width = w;
        self.controls.height = h;
        self.controls.crop = [0, 0, w, h];
        self.format = Format::Png;
        self.dirty = true;
        self.error = None;
    }

    fn transparency_section(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext, theme: &Theme) {
        let s = cx.services;
        let has = self.original.is_some();
        // Transparency: pick a colour on the canvas and clear every pixel
        // close to it. An icon-only tool; a picture tab keeps its ops list
        // unchanged.
        if self.kind == Kind::Icon {
            form::section(ui, theme, &s.t("gfx-transparency"), |ui| {
                ui.add_enabled_ui(has, |ui| {
                    Rows::show(ui, theme, "gfx-rows-transparency", |rows| {
                        rows.row(&s.t("gfx-transparent-colour"), None, |ui| {
                            let mut c = egui::Color32::from_rgba_unmultiplied(
                                self.controls.transparent_colour[0],
                                self.controls.transparent_colour[1],
                                self.controls.transparent_colour[2],
                                self.controls.transparent_colour[3],
                            );
                            if ui.color_edit_button_srgba(&mut c).changed() {
                                self.controls.transparent_colour = c.to_srgba_unmultiplied();
                            }
                            ui.label(
                                egui::RichText::new(format!(
                                    "#{:02X}{:02X}{:02X}",
                                    self.controls.transparent_colour[0],
                                    self.controls.transparent_colour[1],
                                    self.controls.transparent_colour[2]
                                ))
                                .small()
                                .monospace()
                                .color(theme.text_muted),
                            );
                        });
                        rows.row(&s.t("gfx-transparent-tolerance"), None, |ui| {
                            ui.spacing_mut().slider_width = 120.0;
                            let v = ui.visuals_mut();
                            v.widgets.inactive.bg_fill = theme.border;
                            v.widgets.hovered.bg_fill = theme.surface_hover;
                            ui.add(hs_ui::scroll::Wheel(
                                egui::Slider::new(
                                    &mut self.controls.transparent_tolerance,
                                    0..=100,
                                )
                                .suffix("%")
                                .trailing_fill(true),
                            ));
                        });
                    });
                    if ui
                        .checkbox(&mut self.pick_transparent, s.t("gfx-pick-on-canvas"))
                        .changed()
                        && self.pick_transparent
                    {
                        self.crop_select = false;
                    }
                    if self.pick_transparent {
                        form::hint(ui, theme, &s.t("gfx-pick-hint"));
                    }
                    ui.add_space(4.0);
                    if form::primary_button(
                        ui,
                        theme,
                        &format!("{} {}", ph::CHECK, s.t("gfx-transparent-apply")),
                    )
                    .clicked()
                    {
                        self.push(Op::TransparentColor {
                            colour: self.controls.transparent_colour,
                            tolerance: self.controls.transparent_tolerance,
                        });
                    }
                    form::hint(ui, theme, &s.t("gfx-transparent-hint"));
                });
            });
        }
    }

    /// Properties: everything the file says about itself (owner's
    /// request, 2026-10-24). The picture as loaded, not as edited, since
    /// these are facts about the file - the edited size is already in the
    /// Transform rows and in the title bar.
    ///
    /// Read once per loaded file: decoding the container and counting
    /// transparent pixels is far too much for a frame.
    fn properties_section(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext, theme: &Theme) {
        let s = cx.services;
        let Some(original) = &self.original else {
            return;
        };
        if self.properties.is_none() {
            let on_disk = self
                .path
                .as_ref()
                .and_then(|p| std::fs::metadata(p).ok())
                .map(|m| m.len());
            self.properties = Some(meta::describe(&self.original_bytes, original, on_disk));
        }
        let Some(props) = self.properties.clone() else {
            return;
        };
        form::section(ui, theme, &s.t("gfx-properties"), |ui| {
            form::field_grid(ui, "gfx-properties-grid", |ui| {
                for p in &props {
                    form::label(ui, &s.t(p.key));
                    // Truncated, not wrapped: a grid remembers the
                    // tallest each row has ever been, so a wrapped value
                    // would leave the row tall for ever.
                    ui.add(
                        egui::Label::new(egui::RichText::new(&p.value).monospace().size(11.5))
                            .selectable(true)
                            .truncate(),
                    )
                    .tip(&p.value);
                    ui.end_row();
                }
            });
            if let Some(path) = &self.path {
                form::hint(ui, theme, &path.display().to_string());
            }
        });
    }

    fn sidebar_sections(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext, theme: &Theme) {
        let s = cx.services;
        let has = self.original.is_some();
        let apply = s.t("gfx-apply");
        // Properties first: what the file *is* comes before what to do to
        // it, and an Icon tab had Transparency above it (owner's
        // requirement, 2026-10-26).
        self.properties_section(ui, cx, theme);
        if self.kind == Kind::Icon {
            self.transparency_section(ui, cx, theme);
        }
        // Transform
        form::section(ui, theme, &s.t("gfx-transform"), |ui| {
            ui.add_enabled_ui(has, |ui| {
                Rows::show(ui, theme, "gfx-rows-transform", |rows| {
                    rows.title(&s.t("gfx-resize"));
                    let (ow, oh) = self
                        .current
                        .as_ref()
                        .map(|i| i.dimensions())
                        .unwrap_or((1, 1));
                    let before = (self.controls.width, self.controls.height);
                    if rows.row(&s.t("gfx-size"), Some(&apply), |ui| {
                        ui.add(hs_ui::scroll::Wheel(
                            egui::DragValue::new(&mut self.controls.width)
                                .range(1..=20000)
                                .prefix(s.t("gfx-prefix-w")),
                        ));
                        ui.add(hs_ui::scroll::Wheel(
                            egui::DragValue::new(&mut self.controls.height)
                                .range(1..=20000)
                                .prefix(s.t("gfx-prefix-h")),
                        ));
                        ui.checkbox(&mut self.controls.keep_aspect, s.t("gfx-keep-aspect"));
                    }) {
                        self.push(Op::Resize {
                            width: self.controls.width,
                            height: self.controls.height,
                        });
                    }
                    if self.controls.keep_aspect {
                        if self.controls.width != before.0 {
                            self.controls.height = ((self.controls.width as f64) * (oh as f64)
                                / (ow as f64))
                                .round()
                                .max(1.0) as u32;
                        } else if self.controls.height != before.1 {
                            self.controls.width = ((self.controls.height as f64) * (ow as f64)
                                / (oh as f64))
                                .round()
                                .max(1.0) as u32;
                        }
                    }
                    if rows.row(&s.t("gfx-scale"), Some(&apply), |ui| {
                        ui.add(hs_ui::scroll::Wheel(
                            egui::DragValue::new(&mut self.controls.scale)
                                .range(0.05..=16.0)
                                .speed(0.05)
                                .suffix("×"),
                        ));
                        let (w, h) = (
                            ((ow as f32) * self.controls.scale).round() as u32,
                            ((oh as f32) * self.controls.scale).round() as u32,
                        );
                        ui.label(
                            egui::RichText::new(format!("→ {w}×{h}"))
                                .small()
                                .color(theme.text_muted),
                        );
                    }) {
                        self.push(Op::Scale {
                            factor: self.controls.scale,
                        });
                    }
                    rows.space(6.0);
                    rows.title(&s.t("gfx-extend"));
                    rows.row(&s.t("gfx-margins"), None, |ui| {
                        for (i, l) in ["L", "T", "R", "B"].iter().enumerate() {
                            ui.add(hs_ui::scroll::Wheel(
                                egui::DragValue::new(&mut self.controls.extend[i])
                                    .range(0..=4000)
                                    .prefix(format!("{l} ")),
                            ));
                        }
                    });
                    if rows.row(&s.t("gfx-extend-colour"), Some(&apply), |ui| {
                        let mut c = egui::Color32::from_rgba_unmultiplied(
                            self.controls.extend_colour[0],
                            self.controls.extend_colour[1],
                            self.controls.extend_colour[2],
                            self.controls.extend_colour[3],
                        );
                        if ui.color_edit_button_srgba(&mut c).changed() {
                            self.controls.extend_colour = c.to_srgba_unmultiplied();
                        }
                        ui.label(
                            egui::RichText::new(format!(
                                "#{:02X}{:02X}{:02X}",
                                self.controls.extend_colour[0],
                                self.controls.extend_colour[1],
                                self.controls.extend_colour[2]
                            ))
                            .small()
                            .monospace()
                            .color(theme.text_muted),
                        );
                    }) {
                        let [l, t, r, b] = self.controls.extend;
                        self.push(Op::Extend {
                            left: l,
                            top: t,
                            right: r,
                            bottom: b,
                            colour: self.controls.extend_colour,
                        });
                    }
                    rows.space(6.0);
                    rows.title(&s.t("gfx-crop"));
                    let (iw, ih) = (ow, oh);
                    rows.row(&s.t("gfx-crop-select"), None, |ui| {
                        if hs_ui::form::selectable_label(
                            ui,
                            self.crop_select,
                            format!("{} {}", ph::SELECTION, s.t("gfx-crop-on-canvas")),
                        )
                        .tip(s.t("gfx-crop-on-canvas-tip"))
                        .clicked()
                        {
                            self.crop_select = !self.crop_select;
                            let [_, _, w, h] = self.controls.crop;
                            if self.crop_select && (w == 0 || h == 0) {
                                // Start from the whole picture, inset a little.
                                let (mx, my) = (iw / 8, ih / 8);
                                self.controls.crop = [mx, my, iw - 2 * mx, ih - 2 * my];
                            }
                        }
                    });
                    if rows.row(&s.t("gfx-area"), Some(&apply), |ui| {
                        for (i, l) in ["X", "Y", "W", "H"].iter().enumerate() {
                            ui.add(hs_ui::scroll::Wheel(
                                egui::DragValue::new(&mut self.controls.crop[i])
                                    .range(0..=20000)
                                    .prefix(format!("{l} ")),
                            ));
                        }
                    }) {
                        let [x, y, w, h] = self.controls.crop;
                        self.push(Op::Crop {
                            x,
                            y,
                            width: w.max(1),
                            height: h.max(1),
                        });
                        self.crop_select = false;
                    }
                    rows.space(6.0);
                    rows.title(&s.t("gfx-orientation"));
                    let mut pushed = None;
                    rows.row(&s.t("gfx-rotate"), None, |ui| {
                        for (icon, tip, op) in [
                            (ph::ARROW_CLOCKWISE, "gfx-rotate-cw", Op::Rotate90),
                            (ph::ARROW_COUNTER_CLOCKWISE, "gfx-rotate-ccw", Op::Rotate270),
                            (ph::ARROWS_CLOCKWISE, "gfx-rotate-180", Op::Rotate180),
                        ] {
                            if ui.button(icon).tip(s.t(tip)).clicked() {
                                pushed = Some(op);
                            }
                        }
                    });
                    rows.row(&s.t("gfx-flip"), None, |ui| {
                        for (icon, tip, op) in [
                            (ph::ARROWS_HORIZONTAL, "gfx-flip-h", Op::FlipH),
                            (ph::ARROWS_VERTICAL, "gfx-flip-v", Op::FlipV),
                        ] {
                            if ui.button(icon).tip(s.t(tip)).clicked() {
                                pushed = Some(op);
                            }
                        }
                    });
                    if let Some(op) = pushed {
                        self.push(op);
                    }
                });
            });
        });
        // Adjust
        form::section(ui, theme, &s.t("gfx-adjust"), |ui| {
            ui.add_enabled_ui(has, |ui| {
                form::hint(ui, theme, &s.t("gfx-adjust-hint"));
                let mut changed = false;
                let mut commit: Option<usize> = None;
                let c = &mut self.controls;
                let rows: [(&str, String, egui::Slider<'_>); 6] = [
                    (
                        "gfx-brightness",
                        c.brightness.to_string(),
                        egui::Slider::new(&mut c.brightness, -100..=100),
                    ),
                    (
                        "gfx-contrast",
                        format!("{:.0}", c.contrast),
                        egui::Slider::new(&mut c.contrast, -100.0..=100.0),
                    ),
                    (
                        "gfx-hue",
                        format!("{}°", c.hue),
                        egui::Slider::new(&mut c.hue, 0..=360),
                    ),
                    (
                        "gfx-saturation",
                        format!("{:.0}", c.saturation),
                        egui::Slider::new(&mut c.saturation, -100.0..=100.0),
                    ),
                    (
                        "gfx-blur",
                        format!("{:.1}", c.blur),
                        egui::Slider::new(&mut c.blur, 0.0..=20.0),
                    ),
                    (
                        "gfx-sharpen",
                        format!("{:.1}", c.sharpen),
                        egui::Slider::new(&mut c.sharpen, 0.0..=10.0),
                    ),
                ];
                for (i, (key, value, slider)) in rows.into_iter().enumerate() {
                    let r = slider_block(ui, theme, &s.t(key), &value, &apply, slider);
                    changed |= r.changed;
                    if r.applied {
                        commit = Some(i);
                    }
                }
                if changed {
                    self.preview_changed();
                }
                if let Some(i) = commit {
                    // Commit this slider only: its operation joins the list
                    // and the slider returns to neutral.
                    let c = &mut self.controls;
                    let op = match i {
                        0 => (c.brightness != 0).then(|| {
                            let v = std::mem::take(&mut c.brightness);
                            Op::Brightness { value: v }
                        }),
                        1 => (c.contrast != 0.0).then(|| {
                            let v = std::mem::take(&mut c.contrast);
                            Op::Contrast { value: v }
                        }),
                        2 => (c.hue != 0).then(|| {
                            let v = std::mem::take(&mut c.hue);
                            Op::Hue { degrees: v }
                        }),
                        3 => (c.saturation != 0.0).then(|| {
                            let v = std::mem::take(&mut c.saturation);
                            Op::Saturation { value: v }
                        }),
                        4 => (c.blur > 0.0).then(|| {
                            let v = std::mem::take(&mut c.blur);
                            Op::Blur { sigma: v }
                        }),
                        _ => (c.sharpen > 0.0).then(|| {
                            let v = std::mem::take(&mut c.sharpen);
                            Op::Sharpen {
                                sigma: v,
                                threshold: 2,
                            }
                        }),
                    };
                    if let Some(op) = op {
                        self.push(op);
                    }
                }
                ui.add_space(2.0);
                // Grayscale and Invert are toggles: clicking again takes the
                // operation back off the list.
                let gray_on = self.ops.iter().any(|o| matches!(o, Op::Grayscale));
                let inv_on = self.ops.iter().filter(|o| matches!(o, Op::Invert)).count() % 2 == 1;
                let mut toggle: Option<Op> = None;
                ui.horizontal(|ui| {
                    ui.add_sized(
                        [LABEL_W, 22.0],
                        egui::Label::new(
                            egui::RichText::new(s.t("gfx-colour")).color(theme.text_muted),
                        ),
                    );
                    if hs_ui::form::selectable_label(ui, gray_on, s.t("gfx-grayscale")).clicked() {
                        toggle = Some(Op::Grayscale);
                    }
                    if hs_ui::form::selectable_label(ui, inv_on, s.t("gfx-invert")).clicked() {
                        toggle = Some(Op::Invert);
                    }
                });
                if let Some(op) = toggle {
                    let last_is_same = self.ops.last().is_some_and(|o| *o == op);
                    let on = match op {
                        Op::Grayscale => gray_on,
                        _ => inv_on,
                    };
                    if on && last_is_same {
                        self.remember();
                        self.ops.pop();
                        self.dirty = true;
                    } else if on {
                        // Switched on earlier in the list: take that one out.
                        if let Some(i) = self.ops.iter().rposition(|o| *o == op) {
                            self.remember();
                            self.ops.remove(i);
                            self.dirty = true;
                        }
                    } else {
                        self.push(op);
                    }
                }
            });
        });
        // Operations
        form::section(ui, theme, &s.t("gfx-operations"), |ui| {
            if self.ops.is_empty() {
                form::hint(ui, theme, &s.t("gfx-no-ops"));
            }
            let mut remove = None;
            for (i, op) in self.ops.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(format!("{}.", i + 1))
                            .monospace()
                            .color(theme.text_muted),
                    );
                    ui.label(op.label());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .small_button(hs_ui::icons::TRASH)
                            .tip(s.t("gfx-remove-op"))
                            .clicked()
                        {
                            remove = Some(i);
                        }
                    });
                });
            }
            if let Some(i) = remove {
                self.remember();
                self.ops.remove(i);
                self.dirty = true;
            }
            if !self.ops.is_empty() {
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(
                            !self.undo_stack.is_empty(),
                            egui::Button::new(format!(
                                "{} {}",
                                ph::ARROW_COUNTER_CLOCKWISE,
                                s.t("gfx-undo")
                            )),
                        )
                        .clicked()
                    {
                        self.undo_edit();
                    }
                    if ui
                        .add_enabled(
                            !self.redo_stack.is_empty(),
                            egui::Button::new(format!(
                                "{} {}",
                                ph::ARROW_CLOCKWISE,
                                s.t("gfx-redo")
                            )),
                        )
                        .clicked()
                    {
                        self.redo_edit();
                    }
                    if ui
                        .button(format!("{} {}", ph::BROOM, s.t("gfx-reset")))
                        .clicked()
                    {
                        self.remember();
                        self.ops.clear();
                        self.dirty = true;
                    }
                });
            }
        });
        // Icons: an icon tab edits frames and ICO sizes; a picture tab does
        // not carry icon controls (owner's request, 2026-10-19).
        if self.kind == Kind::Icon {
            form::section(ui, theme, &s.t("gfx-icons"), |ui| {
                ui.add_enabled_ui(has, |ui| {
                    Rows::show(ui, theme, "gfx-rows-icons", |rows| {
                        if self.frames.len() > 1 {
                            let mut pick = None;
                            rows.row(&s.t("gfx-frames-label"), None, |ui| {
                                for (i, (w, h, _)) in self.frames.iter().enumerate() {
                                    if ui.small_button(format!("{w}×{h}")).clicked() {
                                        pick = Some(i);
                                    }
                                }
                            });
                            rows.hint(&s.i18n.t_args(
                                "gfx-frames",
                                &[("count", &self.frames.len().to_string())],
                            ));
                            if let Some(i) = pick {
                                let img = self.frames[i].2.clone();
                                self.original = Some(Arc::new(img));
                                self.rendering = None;
                                self.base = None;
                                self.properties = None;
                                self.ops.clear();
                                self.undo_stack.clear();
                                self.redo_stack.clear();
                                self.dirty = true;
                            }
                            rows.space(4.0);
                        }
                        rows.title(&s.t("gfx-make-ico"));
                        rows.row(&s.t("gfx-sizes"), None, |ui| {
                            for (i, size) in ICO_SIZES.iter().enumerate() {
                                ui.checkbox(&mut self.controls.ico_sizes[i], size.to_string());
                            }
                        });
                    });
                    ui.add_space(4.0);
                    // One file on its way to disk at a time: the button
                    // says so by being disabled, not by doing nothing.
                    if ui
                        .add_enabled(
                            self.saving.is_none(),
                            egui::Button::new(format!(
                                "{} {}",
                                ph::FLOPPY_DISK,
                                s.t("gfx-save-ico")
                            )),
                        )
                        .clicked()
                    {
                        self.save_ico(cx);
                    }
                    form::hint(ui, theme, &s.t("gfx-ico-hint"));
                });
            });
        }
        // Export
        form::section(ui, theme, &s.t("gfx-export"), |ui| {
            ui.add_enabled_ui(has, |ui| {
                Rows::show(ui, theme, "gfx-rows-export", |rows| {
                    rows.row(&s.t("gfx-format"), None, |ui| {
                        egui::ComboBox::from_id_salt("gfx-format")
                            .width(120.0)
                            .selected_text(self.format.label())
                            .show_ui(ui, |ui| {
                                for f in Format::ALL {
                                    hs_ui::form::selectable_value(
                                        ui,
                                        &mut self.format,
                                        f,
                                        f.label(),
                                    );
                                }
                            });
                    });
                });
                if self.format == Format::Jpeg {
                    let q = self.quality.to_string();
                    let _ = slider_block(
                        ui,
                        theme,
                        &s.t("gfx-quality"),
                        &q,
                        "",
                        egui::Slider::new(&mut self.quality, 1..=100),
                    );
                }
                ui.add_space(4.0);
                let free = self.saving.is_none();
                let save = ui
                    .add_enabled_ui(free, |ui| {
                        form::primary_button(
                            ui,
                            theme,
                            &format!("{} {}", ph::FLOPPY_DISK, s.t("gfx-save-as")),
                        )
                    })
                    .inner;
                if free && save.clicked() {
                    self.save_as();
                }
            });
        });
    }
}

/// What a [`slider_block`] reported this frame.
#[derive(Default, Clone, Copy)]
struct SliderBlock {
    /// The Apply button was clicked.
    applied: bool,
    /// The value moved (live preview).
    changed: bool,
}

/// A slider that reads like a photo editor's: the label, the current
/// value and the Apply button on one line, the slider itself full width
/// underneath (`apply` empty = no button).
fn slider_block(
    ui: &mut egui::Ui,
    theme: &Theme,
    label: &str,
    value: &str,
    apply: &str,
    slider: egui::Slider<'_>,
) -> SliderBlock {
    let mut clicked = false;
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(label).color(theme.text_muted));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if !apply.is_empty() {
                clicked = ui.small_button(format!("{} {apply}", ph::CHECK)).clicked();
            }
            ui.label(egui::RichText::new(value).monospace());
        });
    });
    ui.spacing_mut().slider_width = (ui.available_width() - 6.0).max(60.0);
    // The theme's inactive fill matches the panel, which hides the rail;
    // give the rail and the handle a visible fill for this widget only.
    let v = ui.visuals_mut();
    v.widgets.inactive.bg_fill = theme.border;
    v.widgets.hovered.bg_fill = theme.surface_hover;
    let changed = ui
        .add(hs_ui::scroll::Wheel(
            slider.show_value(false).trailing_fill(true),
        ))
        .changed();
    ui.add_space(6.0);
    SliderBlock {
        applied: clicked,
        changed,
    }
}

/// Width of the label column in the sidebar rows.
const LABEL_W: f32 = 76.0;
/// Room kept for the Apply button column (a field-height `form::button`).
const APPLY_W: f32 = 80.0;

/// Aligned rows inside a section: a label column, a controls column and
/// a button column, laid out on one `egui::Grid` so every row lines up.
struct Rows<'a> {
    ui: &'a mut egui::Ui,
    theme: &'a Theme,
    width: f32,
}

impl Rows<'_> {
    fn show(ui: &mut egui::Ui, theme: &Theme, id: &str, add_rows: impl FnOnce(&mut Rows<'_>)) {
        let width = ui.available_width();
        egui::Grid::new(id)
            .num_columns(3)
            .spacing([8.0, 6.0])
            .show(ui, |ui| {
                let mut rows = Rows { ui, theme, width };
                add_rows(&mut rows);
            });
    }

    /// Width of the controls column.
    fn controls_width(&self) -> f32 {
        (self.width - LABEL_W - APPLY_W - 16.0).max(120.0)
    }

    /// A bold group heading on its own row.
    fn title(&mut self, text: &str) {
        self.ui
            .label(egui::RichText::new(text).strong().color(self.theme.text));
        self.ui.label("");
        self.ui.label("");
        self.ui.end_row();
    }

    fn hint(&mut self, text: &str) {
        self.ui.add(
            egui::Label::new(
                egui::RichText::new(text)
                    .small()
                    .color(self.theme.text_muted),
            )
            .wrap(),
        );
        self.ui.label("");
        self.ui.label("");
        self.ui.end_row();
    }

    /// An empty row of height `h` (`add_space` is not allowed in a grid).
    fn space(&mut self, h: f32) {
        self.ui
            .allocate_exact_size(egui::vec2(1.0, h), egui::Sense::hover());
        self.ui.label("");
        self.ui.label("");
        self.ui.end_row();
    }

    /// One row: label, controls, and (when `apply` is given) a button in
    /// the last column. Returns whether that button was clicked.
    fn row(
        &mut self,
        label: &str,
        apply: Option<&str>,
        controls: impl FnOnce(&mut egui::Ui),
    ) -> bool {
        let theme = self.theme;
        // The label and the button each get a field-height cell with a
        // centred layout: a grid cell starts at the row's top, so at their
        // own height they sat above the fields' middle line (BUG-0058).
        let h = hs_ui::form::field_height(self.ui);
        let centred = egui::Layout::left_to_right(egui::Align::Center);
        self.ui
            .allocate_ui_with_layout(egui::vec2(LABEL_W, h), centred, |ui| {
                ui.set_min_size(egui::vec2(LABEL_W, h));
                ui.add(
                    egui::Label::new(egui::RichText::new(label).color(theme.text_muted)).truncate(),
                )
                .tip(label);
            });
        let controls_w = self.controls_width();
        self.ui.scope(|ui| {
            ui.set_max_width(controls_w);
            hs_ui::form::centred_row_wrapped(ui, |ui| controls(ui));
        });
        let clicked = match apply {
            Some(text) => hs_ui::form::button(self.ui, theme, ph::CHECK, text).clicked(),
            None => {
                self.ui.label("");
                false
            }
        };
        self.ui.end_row();
        clicked
    }
}

impl GraphicsTool {
    /// The crop placeholder: a rectangle over the picture that can be
    /// moved by its inside and resized by its edges and corners; a drag
    /// outside it draws a new one. Every change lands in the X/Y/W/H
    /// inputs of the Crop group (image pixels).
    /// The eyedropper: one click on the picture becomes the colour to clear.
    fn pick_overlay(&mut self, ui: &mut egui::Ui, img_rect: egui::Rect, z: f32) {
        if ui.rect_contains_pointer(img_rect) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
        }
        // Read the click from the input rather than `ui.interact`: the
        // scroll area around the canvas owns the pointer for dragging, and
        // an interaction layered under it never sees the click.
        let (clicked, pos) = ui.input(|i| (i.pointer.primary_clicked(), i.pointer.interact_pos()));
        let Some(pos) = pos else { return };
        if !clicked || !img_rect.contains(pos) {
            return;
        }
        let Some(img) = &self.current else { return };
        let (w, h) = img.dimensions();
        if w == 0 || h == 0 || z <= 0.0 {
            return;
        }
        let x = (((pos.x - img_rect.left()) / z).floor() as i64).clamp(0, w as i64 - 1) as u32;
        let y = (((pos.y - img_rect.top()) / z).floor() as i64).clamp(0, h as i64 - 1) as u32;
        self.controls.transparent_colour = img.to_rgba8().get_pixel(x, y).0;
        self.pick_transparent = false;
    }

    fn crop_overlay(&mut self, ui: &mut egui::Ui, theme: &Theme, img_rect: egui::Rect, z: f32) {
        let Some((iw, ih)) = self.current.as_ref().map(|i| i.dimensions()) else {
            return;
        };
        let to_screen = |x: u32, y: u32| img_rect.min + egui::vec2(x as f32 * z, y as f32 * z);
        let to_image = |p: egui::Pos2| {
            let v = (p - img_rect.min) / z;
            egui::pos2(v.x.clamp(0.0, iw as f32), v.y.clamp(0.0, ih as f32))
        };
        let [cx, cy, cw, ch] = self.controls.crop;
        let rect = egui::Rect::from_min_max(to_screen(cx, cy), to_screen(cx + cw, cy + ch));
        let grip = 7.0;
        // A little outside the picture too, so an edge grip that sits on
        // the picture's own border can still be grabbed.
        let resp = ui.interact(
            img_rect.expand(grip),
            ui.id().with("gfx-crop-drag"),
            egui::Sense::click_and_drag(),
        );

        // Which grip is under the pointer (for the cursor and the drag).
        let zone_at = |p: egui::Pos2| -> CropGrip {
            let near = |a: f32, b: f32| (a - b).abs() <= grip;
            let inside_x = p.x >= rect.left() - grip && p.x <= rect.right() + grip;
            let inside_y = p.y >= rect.top() - grip && p.y <= rect.bottom() + grip;
            if !(inside_x && inside_y) {
                return CropGrip::New;
            }
            let (l, r, t, b) = (
                near(p.x, rect.left()),
                near(p.x, rect.right()),
                near(p.y, rect.top()),
                near(p.y, rect.bottom()),
            );
            match (l, r, t, b) {
                (true, _, true, _) => CropGrip::Nw,
                (_, true, true, _) => CropGrip::Ne,
                (true, _, _, true) => CropGrip::Sw,
                (_, true, _, true) => CropGrip::Se,
                (true, _, _, _) => CropGrip::W,
                (_, true, _, _) => CropGrip::E,
                (_, _, true, _) => CropGrip::N,
                (_, _, _, true) => CropGrip::S,
                _ => CropGrip::Move,
            }
        };
        if let Some(p) = resp.hover_pos() {
            let cursor = match self.crop_drag.map(|d| d.0).unwrap_or_else(|| zone_at(p)) {
                CropGrip::Move => egui::CursorIcon::Grab,
                CropGrip::N | CropGrip::S => egui::CursorIcon::ResizeVertical,
                CropGrip::E | CropGrip::W => egui::CursorIcon::ResizeHorizontal,
                CropGrip::Ne | CropGrip::Sw => egui::CursorIcon::ResizeNeSw,
                CropGrip::Nw | CropGrip::Se => egui::CursorIcon::ResizeNwSe,
                CropGrip::New => egui::CursorIcon::Crosshair,
            };
            ui.ctx().set_cursor_icon(cursor);
        }
        // egui reports a drag only once the pointer has moved past its
        // threshold, so the grip is judged from where the button went down,
        // not from where the pointer is by then (10 px off an edge reads as
        // "move the whole rectangle" otherwise).
        if resp.drag_started() {
            let origin = ui
                .input(|i| i.pointer.press_origin())
                .or_else(|| resp.interact_pointer_pos());
            if let Some(p) = origin {
                self.crop_drag = Some((zone_at(p), self.controls.crop, to_image(p)));
            }
        }
        if resp.dragged()
            && let Some((zone, start, from)) = self.crop_drag
            && let Some(p) = resp.interact_pointer_pos()
        {
            let now = to_image(p);
            let (dx, dy) = (
                (now.x - from.x).round() as i64,
                (now.y - from.y).round() as i64,
            );
            let [sx, sy, sw, sh] = start.map(|v| v as i64);
            let (iw, ih) = (iw as i64, ih as i64);
            let (mut x0, mut y0, mut x1, mut y1) = (sx, sy, sx + sw, sy + sh);
            match zone {
                CropGrip::Move => {
                    let dx = dx.clamp(-sx, iw - (sx + sw));
                    let dy = dy.clamp(-sy, ih - (sy + sh));
                    x0 += dx;
                    x1 += dx;
                    y0 += dy;
                    y1 += dy;
                }
                CropGrip::N => y0 += dy,
                CropGrip::S => y1 += dy,
                CropGrip::W => x0 += dx,
                CropGrip::E => x1 += dx,
                CropGrip::Nw => {
                    x0 += dx;
                    y0 += dy;
                }
                CropGrip::Ne => {
                    x1 += dx;
                    y0 += dy;
                }
                CropGrip::Sw => {
                    x0 += dx;
                    y1 += dy;
                }
                CropGrip::Se => {
                    x1 += dx;
                    y1 += dy;
                }
                CropGrip::New => {
                    x0 = from.x.round() as i64;
                    y0 = from.y.round() as i64;
                    x1 = now.x.round() as i64;
                    y1 = now.y.round() as i64;
                }
            }
            let (x0, x1) = (x0.min(x1).clamp(0, iw), x0.max(x1).clamp(0, iw));
            let (y0, y1) = (y0.min(y1).clamp(0, ih), y0.max(y1).clamp(0, ih));
            self.controls.crop = [
                x0 as u32,
                y0 as u32,
                (x1 - x0).max(1) as u32,
                (y1 - y0).max(1) as u32,
            ];
        }
        if resp.drag_stopped() {
            self.crop_drag = None;
        }

        // Paint: dim outside, outline, grips and the size.
        let [cx, cy, cw, ch] = self.controls.crop;
        let rect = egui::Rect::from_min_max(to_screen(cx, cy), to_screen(cx + cw, cy + ch));
        let p = ui.painter();
        let dim = egui::Color32::from_black_alpha(110);
        for r in [
            egui::Rect::from_min_max(img_rect.min, egui::pos2(img_rect.right(), rect.top())),
            egui::Rect::from_min_max(egui::pos2(img_rect.left(), rect.bottom()), img_rect.max),
            egui::Rect::from_min_max(egui::pos2(img_rect.left(), rect.top()), rect.left_bottom()),
            egui::Rect::from_min_max(
                rect.right_top(),
                egui::pos2(img_rect.right(), rect.bottom()),
            ),
        ] {
            p.rect_filled(r.intersect(img_rect), 0.0, dim);
        }
        p.rect_stroke(
            rect,
            0.0,
            egui::Stroke::new(1.5, theme.accent),
            egui::StrokeKind::Outside,
        );
        // Rule-of-thirds guides.
        for i in 1..3 {
            let f = i as f32 / 3.0;
            let x = rect.left() + rect.width() * f;
            let y = rect.top() + rect.height() * f;
            p.line_segment(
                [egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())],
                egui::Stroke::new(0.5, theme.accent.linear_multiply(0.5)),
            );
            p.line_segment(
                [egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)],
                egui::Stroke::new(0.5, theme.accent.linear_multiply(0.5)),
            );
        }
        for c in [
            rect.left_top(),
            rect.center_top(),
            rect.right_top(),
            rect.left_center(),
            rect.right_center(),
            rect.left_bottom(),
            rect.center_bottom(),
            rect.right_bottom(),
        ] {
            p.rect_filled(
                egui::Rect::from_center_size(c, egui::vec2(grip, grip)),
                1.0,
                theme.accent,
            );
        }
        p.text(
            rect.left_top() + egui::vec2(4.0, -4.0),
            egui::Align2::LEFT_BOTTOM,
            format!("{cw}×{ch} @ {cx},{cy}"),
            egui::FontId::proportional(11.0),
            theme.accent,
        );
    }
}

/// Hand a picture to the shell rather than loading it here: one tab per
/// image, and opening one that is already open focuses its tab instead of
/// making a second.
fn open_image(cx: &mut ToolContext, path: &Path) {
    cx.open(
        "graphics",
        Some(OpenRequest::File {
            uri: path.to_string_lossy().to_string(),
            line: None,
        }),
    );
}

/// Open a Recent row as the kind it was saved as: a picture goes through the
/// normal file route (which focuses an open tab), an icon keeps its intent
/// even when the file is a PNG.
fn open_recent(cx: &mut ToolContext, path: &str, kind: Kind) {
    if kind == Kind::Icon {
        let body = serde_json::json!({ "open_icon": path }).to_string();
        cx.open(
            "graphics",
            Some(OpenRequest::Text {
                mime: GRAPHICS_MIME.into(),
                body,
            }),
        );
    } else {
        open_image(cx, Path::new(path));
    }
}

fn diagram_context(doc: &hs_diagram::DiagramDoc) -> String {
    let mut out = format!(
        "Diagram: {}\nType: {:?}\nNodes ({}):\n",
        doc.title,
        doc.kind,
        doc.nodes.len()
    );
    for node in &doc.nodes {
        out.push_str(&format!("- {} [{:?}] {}\n", node.id, node.kind, node.label));
    }
    out.push_str(&format!("Edges ({}):\n", doc.edges.len()));
    for edge in &doc.edges {
        out.push_str(&format!(
            "- {} -> {}{}\n",
            edge.from,
            edge.to,
            if edge.label.is_empty() {
                String::new()
            } else {
                format!(" ({})", edge.label)
            }
        ));
    }
    out
}

fn generator_context(state: &generator::GeneratorState) -> String {
    let mut out = format!(
        "Generator type: {:?}\nPrompt: {}\n",
        state.kind, state.prompt
    );
    if let Some(doc) = &state.doc {
        out.push_str(&format!(
            "Preview: {} ({} nodes, {} edges)\n",
            doc.title,
            doc.nodes.len(),
            doc.edges.len()
        ));
    } else {
        out.push_str("Preview: none yet\n");
    }
    out
}

fn human_size(n: usize) -> String {
    if n < 1024 {
        format!("{n} B")
    } else if n < 1024 * 1024 {
        format!("{:.1} KB", n as f64 / 1024.0)
    } else {
        format!("{:.1} MB", n as f64 / (1024.0 * 1024.0))
    }
}

/// How large the assistant's copy of a picture may be as a PNG before it
/// is sent as a JPEG instead. Chosen from measurement: a 1024 px
/// screenshot lands near 180 KB and a photograph near 2 MB, so this
/// separates the two without cutting either fine.
const PNG_BUDGET: usize = 400 * 1024;

/// Whether any pixel is not fully opaque. Decides whether a picture going
/// to the assistant has to stay a PNG: flattening transparency onto a
/// colour would change what the question is about.
fn has_transparency(img: &DynamicImage) -> bool {
    match img {
        DynamicImage::ImageRgb8(_)
        | DynamicImage::ImageRgb16(_)
        | DynamicImage::ImageRgb32F(_)
        | DynamicImage::ImageLuma8(_)
        | DynamicImage::ImageLuma16(_) => false,
        other => other.to_rgba8().pixels().any(|p| p.0[3] < u8::MAX),
    }
}

impl GraphicsTool {
    fn settings_panel(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext, theme: &Theme) {
        let s = cx.services.clone();
        let key = if self.kind == Kind::Icon {
            "gfx-icon-settings"
        } else {
            "gfx-image-settings"
        };
        form::header_bar(ui, theme, |ui| {
            ui.label(egui::RichText::new(s.t(key)).strong().size(14.0));
        });
        egui::ScrollArea::vertical()
            .id_salt("gfx-settings")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                self.sidebar_sections(ui, cx, theme);
            });
    }

    /// The shared assistant control always ends at the toolbar's hard right.
    fn assistant_right(&mut self, ui: &mut egui::Ui, s: &Services) {
        hs_ui::toolbar::hard_right(ui, |ui| {
            self.assistant_button(ui, s);
        });
    }

    fn assistant_button(&mut self, ui: &mut egui::Ui, s: &Services) {
        if ui
            .button(format!("{} {}", ph::SPARKLE, s.t("ai-assistant")))
            .tip(s.t("ai-shared-button-tip"))
            .clicked()
        {
            self.assistant.toggle("graphics");
        }
    }

    /// The review-only assistant over a diagram or generator tab. The context
    /// is text (ids, labels, counts), never pixels or project files.
    /// Apply a diagram document or Archify IR found in an assistant answer.
    fn apply_assistant_text(&mut self, text: &str) -> bool {
        let Some(start) = text.find('{') else {
            return false;
        };
        let Some(end) = text.rfind('}') else {
            return false;
        };
        if end <= start {
            return false;
        }
        let candidate = &text[start..=end];
        let parsed = hs_diagram::import::archify_json(candidate)
            .or_else(|_| hs_diagram::io::from_json(candidate));
        let Ok(doc) = parsed else {
            return false;
        };
        match self.kind {
            Kind::Diagram => {
                if let Some(state) = &mut self.diagram {
                    state.replace(doc);
                    state.status = Some("Updated from the assistant.".into());
                }
            }
            Kind::Generator => {
                if let Some(state) = &mut self.generator {
                    state.doc = Some(doc);
                    state.status = Some("Generated from the assistant.".into());
                    state.error = None;
                }
            }
            _ => return false,
        }
        self.dirty = true;
        true
    }

    /// The assistant as a real right-hand column, not a floating card: the
    /// canvas keeps its own width and is never painted underneath.
    fn assistant_column(
        &mut self,
        ui: &mut egui::Ui,
        cx: &mut ToolContext,
        theme: &Theme,
        context: String,
        quick: &str,
    ) {
        let s = cx.services.clone();
        self.assistant.set_context("diagram state", context);
        if self.assistant.quick_actions.is_empty() {
            // The diagram tools append a schema reminder to whatever the
            // prompt says, user-edited or not, because the answer has to
            // follow it.
            let hint = if matches!(self.kind, Kind::Diagram | Kind::Generator) {
                DIAGRAM_JSON_HINT
            } else {
                ""
            };
            self.assistant.quick_actions =
                hs_ui::ai_assistant::QuickAction::for_activity_with(&s, quick, hint);
        }
        // Same rule as the shared assistant: keep 320 px for the tool,
        // shrink the column to make room, and step aside entirely when even
        // its minimum would not fit (a split half in a small window).
        let avail = ui.available_width();
        if avail < 320.0 + 260.0 {
            return;
        }
        let max_w = (avail - 320.0).clamp(260.0, 560.0);
        egui::Panel::right("gfx-assistant-column")
            .default_size(390.0_f32.min(max_w))
            .size_range(260.0..=max_w)
            .resizable(true)
            .show(ui, |ui| {
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    if let Some(answer) = self.assistant.last_answer().map(str::to_owned) {
                        if ui
                            .button(format!("{} {}", ph::COPY, s.t("gfx-ai-copy")))
                            .clicked()
                        {
                            ui.ctx().copy_text(answer.clone());
                        }
                        let label = if self.kind == Kind::Generator {
                            s.t("gfx-ai-generate-diagram")
                        } else {
                            s.t("gfx-ai-update-diagram")
                        };
                        if ui
                            .button(format!("{} {}", hs_ui::icons::ph::SPARKLE, label))
                            .clicked()
                        {
                            self.apply_assistant_text(&answer);
                        }
                    }
                });
                ui.separator();
                self.assistant.can_insert = true;
                self.assistant.apply_label =
                    Some(format!("{} {}", ph::SWAP, s.t("gfx-ai-replace")));
                self.assistant.append_label =
                    Some(format!("{} {}", ph::PLUS, s.t("gfx-ai-append")));
                let output = self.assistant.ui(ui, &s, theme, "graphics");
                if let Some(block) = output.use_block {
                    if output.run {
                        self.append_assistant_text(&block);
                    } else {
                        self.apply_assistant_text(&block);
                    }
                }
            });
    }

    /// Append the nodes, edges and groups from an assistant answer, with
    /// fresh ids so nothing collides with what is already on the canvas.
    fn append_assistant_text(&mut self, text: &str) -> bool {
        let Some(start) = text.find('{') else {
            return false;
        };
        let Some(end) = text.rfind('}') else {
            return false;
        };
        if end <= start {
            return false;
        }
        let candidate = &text[start..=end];
        let Ok(doc) = hs_diagram::import::archify_json(candidate)
            .or_else(|_| hs_diagram::io::from_json(candidate))
        else {
            return false;
        };
        let Kind::Diagram = self.kind else {
            return false;
        };
        let Some(state) = &mut self.diagram else {
            return false;
        };
        let stamp = state.doc.nodes.len() + state.doc.edges.len() + 1;
        let prefix = |id: &str| format!("ai{stamp}_{id}");
        let mut max_x = state
            .doc
            .nodes
            .iter()
            .map(|n| n.x + n.w)
            .fold(0.0_f32, f32::max);
        let mut groups = doc.groups.clone();
        for group in &mut groups {
            group.id = prefix(&group.id);
            group.nodes = group.nodes.iter().map(|id| prefix(id)).collect();
        }
        let target = state.doc.edit();
        for (i, mut node) in doc.nodes.into_iter().enumerate() {
            node.id = prefix(&node.id);
            if node.x <= 0.0 && node.y <= 0.0 {
                node.x = max_x + 40.0;
                node.y = 40.0 + i as f32 * 90.0;
                node.w = node.w.max(160.0);
                node.h = node.h.max(60.0);
            }
            max_x = max_x.max(node.x + node.w);
            target.nodes.push(node);
        }
        for mut edge in doc.edges {
            edge.id = prefix(&edge.id);
            edge.from = prefix(&edge.from);
            edge.to = prefix(&edge.to);
            target.edges.push(edge);
        }
        target.groups.extend(groups);
        target.auto_layout = false;
        state.dirty = true;
        state.status = Some("Appended from the assistant.".into());
        self.dirty = true;
        true
    }

    // Kept as the reference overlay implementation for tools that cannot
    // give the assistant a real column; Graphics now uses `assistant_column`.
    #[allow(dead_code)]
    fn assistant_overlay(
        &mut self,
        ui: &mut egui::Ui,
        cx: &mut ToolContext,
        theme: &Theme,
        context: String,
        quick: &str,
    ) {
        if !self.assistant.open {
            return;
        }
        let s = cx.services.clone();
        let full = ui.max_rect();
        self.assistant.set_context("diagram state", context);
        if self.assistant.quick_actions.is_empty() {
            // The diagram tools append a schema reminder to whatever the
            // prompt says, user-edited or not, because the answer has to
            // follow it.
            let hint = if matches!(self.kind, Kind::Diagram | Kind::Generator) {
                DIAGRAM_JSON_HINT
            } else {
                ""
            };
            self.assistant.quick_actions =
                hs_ui::ai_assistant::QuickAction::for_activity_with(&s, quick, hint);
        }
        let panel = egui::Rect::from_min_max(
            egui::pos2(full.right() - 390.0, full.top()),
            full.right_bottom(),
        );
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(panel)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        child.set_clip_rect(panel.intersect(ui.clip_rect()));
        egui::Frame::new()
            .fill(theme.panel_bg)
            .stroke(egui::Stroke::new(1.0, theme.border))
            .show(&mut child, |ui| {
                ui.set_min_width(370.0);
                self.assistant.can_insert = true;
                let output = self.assistant.ui(ui, &s, theme, "graphics");
                if let Some(block) = output.use_block {
                    self.apply_assistant_text(&block);
                }
                if let Some(answer) = self.assistant.last_answer().map(str::to_owned) {
                    let label = if self.kind == Kind::Generator {
                        s.t("gfx-ai-generate-diagram")
                    } else {
                        s.t("gfx-ai-update-diagram")
                    };
                    if ui
                        .button(format!("{} {}", hs_ui::icons::ph::SPARKLE, label))
                        .tip(s.t("gfx-ai-apply-tip"))
                        .clicked()
                    {
                        self.apply_assistant_text(&answer);
                    }
                }
            });
    }

    fn function_row(
        &mut self,
        ui: &mut egui::Ui,
        cx: &mut ToolContext,
        theme: &Theme,
        f: Function,
    ) {
        let s = cx.services.clone();
        let title = s.t(f.title_key());
        let desc = s.t(f.description_key());
        let enabled = f.enabled();
        // The row the Devtools and Settings lists use: a 20 px icon, a
        // comfortable height and room to breathe, rather than a line of
        // body text with a glyph in front (owner's request, 2026-10-23).
        // It also marks the tool this tab belongs to, as those lists do.
        let r = ui
            .add_enabled_ui(enabled, |ui| {
                function_list_row(ui, theme, self.kind == f.kind(), f, &title)
            })
            .inner
            .tip(if enabled {
                desc.clone()
            } else {
                s.t("gfx-coming-soon")
            });
        let open = s.t(f.action_key());
        let coming = s.t("gfx-coming-soon");
        let new_image = s.t("gfx-new-image");
        if f == Function::Image {
            // Image has two ways in, so a left click offers both rather
            // than guessing (owner's request, 2026-10-22); the menu needs
            // its own id or it would share the context menu's popup.
            egui::Popup::menu(&r).id(r.id.with("left")).show(|ui| {
                if ui.button(format!("{} {}", ph::IMAGE, open)).clicked() {
                    ui.close();
                    self.pick_and_open(cx, f);
                }
                if ui
                    .button(format!("{} {}", ph::FILE_PLUS, new_image))
                    .clicked()
                {
                    ui.close();
                    self.new_image = Some(NewImage::default());
                }
            });
        } else if r.clicked() {
            if enabled {
                self.pick_and_open(cx, f);
            } else {
                cx.toast(ToastLevel::Info, s.t("gfx-coming-soon"));
            }
        }
        r.context_menu(|ui| {
            if enabled {
                if ui.button(format!("{} {}", f.action_icon(), open)).clicked() {
                    ui.close();
                    self.pick_and_open(cx, f);
                }
                if f == Function::Image
                    && ui
                        .button(format!("{} {}", ph::FILE_PLUS, new_image))
                        .clicked()
                {
                    ui.close();
                    self.new_image = Some(NewImage::default());
                }
            } else {
                let _ = ui.add_enabled(
                    false,
                    egui::Button::new(format!("{} {coming}", ph::HOURGLASS)),
                );
            }
        });
    }

    fn pick_and_open(&mut self, cx: &mut ToolContext, f: Function) {
        if f == Function::Diagram {
            let body = serde_json::json!({ "new": "diagram" }).to_string();
            cx.open_new_tab(
                "graphics",
                Some(OpenRequest::Text {
                    mime: GRAPHICS_MIME.into(),
                    body,
                }),
            );
            return;
        }
        if f == Function::Generator {
            let body = serde_json::json!({ "new": "generator" }).to_string();
            cx.open_new_tab(
                "graphics",
                Some(OpenRequest::Text {
                    mime: GRAPHICS_MIME.into(),
                    body,
                }),
            );
            return;
        }
        let icon = f == Function::Icon;
        let filter = if icon { "Icons" } else { "Images" };
        self.file_ask.ask(GfxAsk::Open { icon }, || {
            hs_core::file_dialog::Dialog::new()
                .add_filter(filter, IMAGE_EXTS)
                .pick_file()
        });
    }

    fn dashboard(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        let s = cx.services.clone();
        let theme = Theme::from_settings(&s.settings.read().appearance);
        let tabs = s.open_tabs.of("graphics");
        let recents = self.hub.lock().recents();
        let labels = hs_ui::dashboard::DashboardLabels {
            open_heading: &s.t("dash-open"),
            nothing_open: &s.t("dash-nothing-open"),
            no_preview: &s.t("dash-no-preview"),
        };
        // The same choices the Functions list offers, in the same order,
        // as plain buttons: "New Image" sits beside Open Image because
        // it is the same function reached a different way.
        let choices: Vec<(String, Option<Function>, bool)> = Function::ALL
            .iter()
            .flat_map(|f| {
                let mut v = vec![(
                    format!("{} {}", f.action_icon(), s.t(f.action_key())),
                    Some(*f),
                    f.enabled(),
                )];
                if *f == Function::Image {
                    v.push((
                        format!("{} {}", ph::FILE_PLUS, s.t("gfx-new-image")),
                        None,
                        true,
                    ));
                }
                v
            })
            .collect();
        let button_labels: Vec<String> = choices.iter().map(|(l, _, _)| l.clone()).collect();
        let mut act: Option<usize> = None;
        let mut run: Option<Function> = None;
        let mut new_image = false;
        let mut focus: Option<u64> = None;
        egui::ScrollArea::vertical()
            .id_salt("gfx-home")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                hs_ui::dashboard::head(
                    ui,
                    &theme,
                    DESCRIPTOR.icon,
                    &s.t("tool-graphics"),
                    &s.t("gfx-activity-subtitle"),
                );
                hs_ui::dashboard::rule(ui, &theme);

                hs_ui::dashboard::stats(
                    ui,
                    &theme,
                    &[
                        hs_ui::dashboard::Stat {
                            icon: ph::CLOCK_COUNTER_CLOCKWISE,
                            value: &recents.len().to_string(),
                            label: &s.t("gfx-stat-recent"),
                            picture: None,
                        },
                        hs_ui::dashboard::Stat {
                            icon: ph::COLUMNS,
                            value: &tabs.len().to_string(),
                            label: &s.t("gfx-stat-open"),
                            picture: None,
                        },
                    ],
                );
                hs_ui::dashboard::rule(ui, &theme);

                hs_ui::dashboard::section(ui, &theme, &s.t("dash-start-here"));
                act = hs_ui::dashboard::actions(ui, &theme, &button_labels);
                hs_ui::dashboard::rule(ui, &theme);

                // The Functions list keeps the layout it had - a row per
                // function with its description and its own button - and
                // gains the card the rest of the page now has.
                hs_ui::dashboard::section(ui, &theme, &s.t("gfx-functions"));
                // The card needs a width of its own: inside a
                // `horizontal` the nested `Ui` is unbounded, and the
                // function rows then ran across the page instead of
                // stacking (CLAUDE.md).
                let card_w = (ui.available_width() - 32.0).clamp(320.0, form::CARD_MAX_WIDTH);
                ui.horizontal(|ui| {
                    ui.add_space(8.0);
                    egui::Frame::new()
                        .fill(theme.panel_bg)
                        .stroke(egui::Stroke::new(1.0, theme.border))
                        .corner_radius(egui::CornerRadius::same(8))
                        .inner_margin(egui::Margin::same(12))
                        .show(ui, |ui| {
                            ui.set_width(card_w - 24.0);
                            // A `Frame` hands its content the *parent's*
                            // direction, and the parent here is a
                            // `horizontal` - so without this the rows
                            // were placed beside each other rather than
                            // stacked (CLAUDE.md).
                            ui.vertical(|ui| {
                                for f in Function::ALL {
                                    ui.horizontal_top(|ui| {
                                        // The tool's own picture, as its
                                        // sidebar row and tab wear it
                                        // (CR-0076).
                                        paint_picture(ui, f, 24.0, 18.0);
                                        ui.allocate_ui_with_layout(
                                            egui::vec2(330.0, 58.0),
                                            egui::Layout::top_down(egui::Align::Min),
                                            |ui| {
                                                ui.set_min_width(330.0);
                                                ui.set_max_width(330.0);
                                                ui.label(
                                                    egui::RichText::new(s.t(f.title_key()))
                                                        .strong(),
                                                );
                                                ui.label(
                                                    egui::RichText::new(s.t(f.description_key()))
                                                        .small()
                                                        .color(theme.text_muted),
                                                );
                                            },
                                        );
                                        ui.allocate_ui_with_layout(
                                            egui::vec2(150.0, 58.0),
                                            egui::Layout::top_down(egui::Align::Center),
                                            |ui| {
                                                ui.set_min_width(150.0);
                                                ui.set_max_width(150.0);
                                                ui.add_space(if f == Function::Image {
                                                    2.0
                                                } else {
                                                    12.0
                                                });
                                                if ui
                                                    .add_enabled(
                                                        f.enabled(),
                                                        egui::Button::new(format!(
                                                            "{} {}",
                                                            f.action_icon(),
                                                            s.t(f.action_key())
                                                        ))
                                                        .min_size(egui::vec2(140.0, 28.0)),
                                                    )
                                                    .clicked()
                                                {
                                                    run = Some(f);
                                                }
                                                if f == Function::Image
                                                    && ui
                                                        .add(
                                                            egui::Button::new(format!(
                                                                "{} {}",
                                                                ph::FILE_PLUS,
                                                                s.t("gfx-new-image")
                                                            ))
                                                            .min_size(egui::vec2(140.0, 24.0)),
                                                        )
                                                        .clicked()
                                                {
                                                    new_image = true;
                                                }
                                            },
                                        );
                                    });
                                    ui.add_space(2.0);
                                }
                            });
                        });
                });
                hs_ui::dashboard::rule(ui, &theme);

                if let Some(id) = hs_ui::dashboard::open_tabs_section(ui, &theme, &tabs, &labels) {
                    focus = Some(id);
                }
                ui.add_space(8.0);
            });
        if let Some(i) = act
            && let Some((_, f, enabled)) = choices.get(i)
            && *enabled
        {
            match f {
                Some(f) => run = Some(*f),
                None => new_image = true,
            }
        }
        if let Some(f) = run {
            self.pick_and_open(cx, f);
        }
        if new_image {
            self.new_image = Some(NewImage::default());
        }
        if let Some(tab_id) = focus {
            cx.actions.push(Action::FocusTab { tab_id });
        }
    }

    /// Debounced (1 s) autosave of a dirty diagram into the same stable draft
    /// file the close path uses. The tab's `dirty` flag stays set: a draft is
    /// not a saved document.
    fn autosave_draft(&mut self) {
        let (Some(dir), Some(state)) = (self.drafts.clone(), self.diagram.as_ref()) else {
            return;
        };
        if !state.dirty || state.doc.nodes.is_empty() {
            return;
        }
        // The document's revision moves with every edit, so a frame with
        // no edit asks one number and hashes nothing (BUG-0097).
        let rev = state.doc.rev();
        if rev == self.draft_rev {
            return;
        }
        let now = std::time::Instant::now();
        if let Some(at) = self.draft_at {
            if now.duration_since(at).as_millis() < 1000 {
                return;
            }
        } else {
            self.draft_at = Some(now);
            return;
        }
        let title = if state.doc.title.trim().is_empty() {
            "Diagram".to_string()
        } else {
            state.doc.title.clone()
        };
        let doc = state.doc.clone();
        let path = self.draft_path.clone().unwrap_or_else(|| {
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            dir.join(format!(
                "{}-draft-{stamp}.hdiag",
                crate::diagram::sanitise(&title)
            ))
        });
        if std::fs::create_dir_all(&dir).is_err() || hs_diagram::io::save(&path, &doc).is_err() {
            return;
        }
        let first = self.draft_path.is_none();
        self.draft_path = Some(path.clone());
        self.draft_rev = rev;
        self.draft_at = Some(now);
        if first {
            self.hub.lock().touch(
                Kind::Diagram,
                &format!("{title} (draft)"),
                Some(path.to_string_lossy().to_string()),
            );
        }
    }
}

impl Tool for GraphicsTool {
    fn wants_home_tab(&self) -> bool {
        true
    }

    /// The activity's home is a dashboard, not a blank picture tab.
    fn wants_dashboard_home(&self) -> bool {
        true
    }

    /// The tab wears the icon its own kind wears in the sidebar - an
    /// Image tab the picture glyph, a Diagram tab the tree, and so on -
    /// rather than the activity's, which every tab would share
    /// (owner's requirement, 2026-10-26).
    fn tab_icon(&self) -> Option<&'static str> {
        // The dashboard is the activity, not a kind of picture: `None`
        // falls back to the activity's own icon, the one in the rail.
        // `Kind::Home`'s glyph is a house, which said nothing about
        // Graphics (owner's report, 2026-10-26).
        if self.kind == Kind::Home {
            return None;
        }
        Some(self.kind.icon())
    }

    /// The tool's own picture, as its sidebar row and the dashboard's
    /// Functions card draw it (CR-0076). The sidebar and `ui` register
    /// the bytes behind this URI.
    fn tab_icon_uri(&self) -> Option<String> {
        let (picture, _, _) = tool_picture(function_of(self.kind)?);
        match picture? {
            egui::ImageSource::Bytes { uri, .. } | egui::ImageSource::Uri(uri) => {
                Some(uri.to_string())
            }
            egui::ImageSource::Texture(_) => None,
        }
    }

    /// The tool's own colour for its glyph, where it has no picture.
    fn tab_icon_colour(&self) -> Option<egui::Color32> {
        Some(tool_picture(function_of(self.kind)?).2)
    }

    fn home_is_dashboard(&self) -> bool {
        self.kind == Kind::Home
    }

    fn set_home_tab(&mut self, home: bool, _services: &Services) {
        if home {
            // A restored working tab keeps its document and loses the home
            // flag; the shell replaces it with a dashboard.
            if self.path.is_none()
                && self.original.is_none()
                && self.diagram.is_none()
                && self.generator.is_none()
            {
                self.kind = Kind::Home;
            }
        } else if self.kind == Kind::Home {
            self.kind = Kind::Image;
        }
    }

    fn can_duplicate_tab(&self) -> bool {
        false
    }

    fn descriptor(&self) -> &ToolDescriptor {
        &DESCRIPTOR
    }

    fn title(&self) -> Cow<'_, str> {
        if self.kind == Kind::Home {
            return Cow::Borrowed("Graphics");
        }
        if self.kind == Kind::Diagram {
            if let Some(path) = self.path.as_ref().and_then(|p| p.file_name()) {
                return Cow::Owned(path.to_string_lossy().to_string());
            }
            if let Some(state) = &self.diagram
                && !state.doc.title.is_empty()
            {
                return Cow::Owned(state.doc.title.clone());
            }
            return Cow::Borrowed("Diagram");
        }
        match self.path.as_ref().and_then(|p| p.file_name()) {
            Some(n) => Cow::Owned(n.to_string_lossy().to_string()),
            None => Cow::Borrowed(match self.kind {
                Kind::Icon => "Icon",
                Kind::Diagram => "Diagram",
                Kind::Generator => "Diagram Generator",
                _ => "Image",
            }),
        }
    }

    fn subtitle(&self) -> Option<String> {
        self.path
            .as_ref()
            .map(|p| p.display().to_string())
            .or_else(|| match self.kind {
                Kind::Icon => Some("Icon".into()),
                Kind::Diagram => Some("Diagram".into()),
                Kind::Generator => Some("Generator".into()),
                _ => None,
            })
    }

    fn dirty(&self) -> bool {
        if let Some(state) = &self.diagram {
            return state.dirty();
        }
        !self.ops.is_empty() || !self.pending_ops().is_empty()
    }

    /// Closing a diagram tab writes a draft under `graphics/drafts/` and
    /// lists it in Recent, so the work survives the tab (owner's request).
    fn on_close(&mut self) -> CloseDecision {
        let Some(state) = &self.diagram else {
            return if self.dirty() {
                CloseDecision::AskUnsavedChanges
            } else {
                CloseDecision::Close
            };
        };
        if (!state.dirty && state.path.is_some()) || state.doc.nodes.is_empty() {
            return CloseDecision::Close;
        }
        let Some(dir) = self.drafts.clone() else {
            return CloseDecision::AskUnsavedChanges;
        };
        let title = if state.doc.title.trim().is_empty() {
            "Diagram".to_string()
        } else {
            state.doc.title.clone()
        };
        let doc = state.doc.clone();
        let path = self.draft_path.clone().unwrap_or_else(|| {
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            dir.join(format!(
                "{}-draft-{stamp}.hdiag",
                crate::diagram::sanitise(&title)
            ))
        });
        if std::fs::create_dir_all(&dir).is_err() || hs_diagram::io::save(&path, &doc).is_err() {
            return CloseDecision::AskUnsavedChanges;
        }
        self.draft_path = Some(path.clone());
        self.hub.lock().touch(
            Kind::Diagram,
            &format!("{title} (draft)"),
            Some(path.to_string_lossy().to_string()),
        );
        CloseDecision::Close
    }

    fn sidebar(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) -> bool {
        let s = cx.services.clone();
        let theme = Theme::from_settings(&s.settings.read().appearance);
        form::header_bar(ui, &theme, |ui| {
            ui.label(
                egui::RichText::new(s.t("tool-graphics"))
                    .strong()
                    .size(15.0),
            );
        });
        ui.add_space(4.0);
        // The tab strip draws these pictures by URI (CR-0076).
        register_pictures(ui.ctx());
        for f in Function::ALL {
            self.function_row(ui, cx, &theme, f);
            ui.add_space(2.0);
        }
        ui.add_space(6.0);
        ui.separator();
        ui.add_space(4.0);
        let hub = self.hub.clone();
        let recents = hub.lock().recents();
        let clear = format!("{} {}", ph::BROOM, s.t("gfx-clear-recent"));
        ui.add(
            egui::Label::new(
                egui::RichText::new(s.t("gfx-recent"))
                    .strong()
                    .size(12.0)
                    .color(theme.text_muted),
            )
            .selectable(false)
            .sense(egui::Sense::click()),
        )
        .context_menu(|ui| {
            if ui
                .add_enabled(!recents.is_empty(), egui::Button::new(&clear))
                .clicked()
            {
                self.confirm_recent = Some(None);
                ui.close();
            }
        });
        ui.add_space(2.0);
        // About half the remaining column: the function list keeps its
        // natural height and only Recent scrolls (owner's request).
        let h = (ui.available_height() * 0.55).clamp(80.0, 360.0);
        egui::ScrollArea::vertical()
            .id_salt("gfx-recent")
            .max_height(h)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if recents.is_empty() {
                    form::note(ui, &theme, hs_ui::icons::INFO, &s.t("gfx-recent-empty"));
                    return;
                }
                ui.indent("gfx-recent-indent", |ui| {
                    for r in recents {
                        let Some(path) = r.path.clone() else { continue };
                        // The picture its tab wears (CR-0068).
                        let row = match function_of(r.kind).map(tool_picture) {
                            Some((Some(src), _, _)) => hs_ui::form::selectable_label(
                                ui,
                                false,
                                (
                                    egui::Image::new(src)
                                        .fit_to_exact_size(egui::Vec2::splat(14.0)),
                                    format!(" {}", r.title),
                                ),
                            ),
                            Some((None, glyph, colour)) => hs_ui::form::selectable_label(
                                ui,
                                false,
                                (
                                    egui::RichText::new(glyph).color(colour),
                                    format!(" {}", r.title),
                                ),
                            ),
                            None => hs_ui::form::selectable_label(
                                ui,
                                false,
                                format!("{}  {}", r.kind.icon(), r.title),
                            ),
                        }
                        .tip(path.clone());
                        if row.clicked() {
                            open_recent(cx, &path, r.kind);
                        }
                        let remove =
                            format!("{} {}", hs_ui::icons::TRASH, s.t("gfx-remove-recent"));
                        row.context_menu(|ui| {
                            if ui.button(&remove).clicked() {
                                self.confirm_recent = Some(Some(path.clone()));
                                ui.close();
                            }
                            if ui.button(&clear).clicked() {
                                self.confirm_recent = Some(None);
                                ui.close();
                            }
                        });
                    }
                });
            });
        if let Some(which) = self.confirm_recent.clone() {
            let (title, body, ok) = match &which {
                Some(_) => (
                    s.t("gfx-remove-recent"),
                    s.t("gfx-remove-recent-body"),
                    s.t("remove"),
                ),
                None => (
                    s.t("gfx-clear-recent"),
                    s.t("gfx-clear-recent-body"),
                    s.t("gfx-clear-recent"),
                ),
            };
            match hs_ui::dialog::confirm(
                ui.ctx(),
                &theme,
                "gfx-recent",
                &title,
                &body,
                &ok,
                &s.t("cancel"),
                true,
            ) {
                hs_ui::dialog::DialogResult::Ok => {
                    self.confirm_recent = None;
                    match which {
                        Some(path) => hub.lock().remove_path(&path),
                        None => hub.lock().clear(),
                    }
                }
                hs_ui::dialog::DialogResult::Cancel => self.confirm_recent = None,
                hs_ui::dialog::DialogResult::Open => {}
            }
        }
        true
    }

    /// The picture/icon controls, inside the tab rather than the activity
    /// sidebar, so the sidebar can keep the function list.
    fn toolbar(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        if self.kind == Kind::Home {
            return;
        }
        if self.kind == Kind::Diagram {
            if let Some(state) = &mut self.diagram {
                state.toolbar(ui, cx);
                if let Some(path) = state.take_saved() {
                    let title = path
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| "Diagram".into());
                    self.path = Some(path.clone());
                    self.hub.lock().touch(
                        Kind::Diagram,
                        &title,
                        Some(path.to_string_lossy().to_string()),
                    );
                }
            }
            self.assistant_right(ui, cx.services);
            return;
        }
        if self.kind == Kind::Generator {
            if let Some(state) = &mut self.generator {
                state.toolbar(ui, cx);
            }
            self.assistant_right(ui, cx.services);
            return;
        }
        let s = cx.services;
        let theme = hs_ui::theme::Theme::from_settings(&s.settings.read().appearance);
        // The Properties column's toggle comes first, as every pane toggle
        // does (CR-0073).
        hs_ui::toolbar::toggle(
            ui,
            &theme,
            &mut self.show_settings,
            ph::SIDEBAR_SIMPLE,
            &s.t("gfx-diagram-props-pane"),
        )
        .tip(s.t("gfx-image-props-pane-tip"));
        ui.separator();
        if hs_ui::toolbar::btn_enabled(
            ui,
            &theme,
            !self.undo_stack.is_empty(),
            ph::ARROW_COUNTER_CLOCKWISE,
            &s.t("gfx-undo"),
        )
        .clicked()
        {
            self.undo_edit();
        }
        if hs_ui::toolbar::btn_enabled(
            ui,
            &theme,
            !self.redo_stack.is_empty(),
            ph::ARROW_CLOCKWISE,
            &s.t("gfx-redo"),
        )
        .clicked()
        {
            self.redo_edit();
        }
        ui.separator();
        if self.kind == Kind::Image
            && self.original.is_some()
            && hs_ui::toolbar::btn(ui, &theme, ph::APP_WINDOW, &s.t("gfx-convert-to-icon"))
                .clicked()
        {
            self.convert_to_icon(cx);
        }
        if hs_ui::toolbar::btn(ui, &theme, ph::FRAME_CORNERS, &s.t("gfx-zoom-fit")).clicked() {
            self.zoom = 0.0;
        }
        if hs_ui::toolbar::btn(ui, &theme, ph::MAGNIFYING_GLASS, &s.t("gfx-zoom-100")).clicked() {
            self.zoom = 1.0;
        }
        if hs_ui::toolbar::btn(ui, &theme, ph::MAGNIFYING_GLASS_PLUS, &s.t("gfx-zoom-in")).clicked()
        {
            self.zoom = (if self.zoom == 0.0 { 1.0 } else { self.zoom } * 1.25).min(32.0);
        }
        if hs_ui::toolbar::btn(ui, &theme, ph::MAGNIFYING_GLASS_MINUS, &s.t("gfx-zoom-out"))
            .clicked()
        {
            self.zoom = (if self.zoom == 0.0 { 1.0 } else { self.zoom } / 1.25).max(0.05);
        }
        hs_ui::toolbar::hard_right(ui, |ui| {
            // The assistant is the same control in every tool, so it sits in
            // the same place: hard right of the toolbar.
            if hs_ui::toolbar::btn(ui, &theme, ph::SPARKLE, &s.t("ai-assistant"))
                .tip(s.t("ai-shared-button-tip"))
                .clicked()
            {
                self.assistant.toggle("graphics");
            }
        });
    }

    /// What this tab is looking at: a picture with its dimensions, its
    /// size on disk and where it lives, or a diagram with its kind.
    fn header(&self) -> Option<hs_core::tool::ToolHeader> {
        if self.kind == Kind::Home {
            return None;
        }
        let name = self
            .path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| self.title().to_string());
        let icon = self.kind.icon();
        // The tool's own picture and colour, as its sidebar row, dashboard
        // card and tab wear them (CR-0076; owner, 2026-11-06).
        let paint = |h: hs_core::tool::ToolHeader| match function_of(self.kind).map(tool_picture) {
            Some((Some(egui::ImageSource::Bytes { uri, .. }), _, _)) => {
                h.icon_image(uri.to_string())
            }
            Some((_, _, c)) => h.icon_hex(format!("#{:02X}{:02X}{:02X}", c.r(), c.g(), c.b())),
            None => h,
        };
        match self.kind {
            Kind::Diagram | Kind::Generator => {
                // A diagram has no pixels and no size on disk worth
                // showing; what matters is which kind of diagram it is.
                let doc_kind = match self.kind {
                    Kind::Diagram => self.diagram.as_ref().map(|d| d.doc.kind),
                    _ => self.generator.as_ref().map(|g| g.kind),
                };
                Some(paint(hs_core::tool::ToolHeader::new(icon, name).fact(
                    "Type",
                    doc_kind.map(|k| k.label()).unwrap_or_default(),
                )))
            }
            _ => {
                // The *current* dimensions: an image that has been
                // cropped or resized is no longer the size it was opened
                // at, and the band should say what is on screen.
                let dims = self
                    .current
                    .as_ref()
                    .map(|c| format!("{}×{}", c.width(), c.height()))
                    .unwrap_or_default();
                Some(paint(
                    hs_core::tool::ToolHeader::new(icon, name)
                        .fact("Dimension", dims)
                        .fact(
                            "Size",
                            if self.original_bytes.is_empty() {
                                String::new()
                            } else {
                                human_size(self.original_bytes.len())
                            },
                        )
                        .fact(
                            "Path",
                            self.path
                                .as_ref()
                                .map(|p| p.display().to_string())
                                .unwrap_or_default(),
                        ),
                ))
            }
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        let s = cx.services.clone();
        let theme = Theme::from_settings(&s.settings.read().appearance);
        self.undo_limit = s.settings.read().general.undo_limit as usize;
        register_pictures(ui.ctx());
        self.take_file_answer(cx);
        self.poll_saving(cx);
        self.poll_generation(cx);
        self.new_image_dialog(ui.ctx(), cx, &theme);
        if matches!(self.kind, Kind::Image | Kind::Icon) && !ui.ctx().egui_wants_keyboard_input() {
            let undo =
                ui.input(|i| i.modifiers.ctrl && !i.modifiers.shift && i.key_pressed(egui::Key::Z));
            let redo = ui.input(|i| {
                i.modifiers.ctrl
                    && (i.key_pressed(egui::Key::Y)
                        || (i.modifiers.shift && i.key_pressed(egui::Key::Z)))
            });
            if undo {
                self.undo_edit();
            } else if redo {
                self.redo_edit();
            }
        }
        self.poll_opening();
        self.refresh(ui.ctx(), cx.services);
        if self.kind == Kind::Home {
            self.dashboard(ui, cx);
            return;
        }
        if let Some((path, _)) = &self.opening {
            // A picture being read and decoded: nothing to show but that.
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            hs_ui::form::pane(ui, |ui| {
                hs_ui::form::centred_row(ui, |ui| {
                    ui.spinner();
                    ui.label(cx.services.i18n.t_args("gfx-loading", &[("name", &name)]));
                });
            });
            return;
        }
        if self.kind == Kind::Diagram {
            if self.assistant.open {
                // Formatted only while the column is open; it is one
                // `format!` per node and edge, every frame.
                let context = self
                    .diagram
                    .as_ref()
                    .map(|state| diagram_context(&state.doc))
                    .unwrap_or_default();
                self.assistant_column(ui, cx, &theme, context, "diagram");
            }
            if let Some(state) = &mut self.diagram {
                state.ui(ui, cx, &theme);
                if let Some(path) = state.take_saved() {
                    let title = path
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| "Diagram".into());
                    self.path = Some(path.clone());
                    self.hub.lock().touch(
                        Kind::Diagram,
                        &title,
                        Some(path.to_string_lossy().to_string()),
                    );
                }
            }
            self.autosave_draft();
            return;
        }
        if self.kind == Kind::Generator {
            if self.assistant.open {
                let context = self
                    .generator
                    .as_ref()
                    .map(|state| generator_context(state))
                    .unwrap_or_default();
                self.assistant_column(ui, cx, &theme, context, "generator");
            }
            if let Some(state) = &mut self.generator {
                state.ui(ui, cx, &theme);
            }
            return;
        }
        if let Some(e) = &self.error {
            ui.colored_label(theme.error, e);
        }
        // The picture keeps the tab, but its controls move into this panel so
        // the activity sidebar can list the four tools (owner's request).
        let column = egui::Panel::left("gfx-settings")
            .default_size(300.0)
            .size_range(220.0..=460.0)
            .resizable(true);
        if self.show_settings {
            column.show(ui, |ui| {
                self.settings_panel(ui, cx, &theme);
            });
        }
        // The shared split: the assistant column shrinks to keep room for
        // the picture and steps aside in a narrow window, like every other
        // tool, instead of a fixed cut that read as a floating card.
        let (mut child, panel) = hs_ui::ai_assistant::split_for_assistant(ui, self.assistant.open);
        let canvas = child.max_rect();
        match self.texture.clone() {
            Some(tex) => {
                let size = self.picture_size(&tex);
                let fit = (canvas.width() / size.x)
                    .min(canvas.height() / size.y)
                    .min(1.0);
                let z = if self.zoom == 0.0 { fit } else { self.zoom };
                let shown = size * z;
                egui::ScrollArea::both()
                    .id_salt("gfx-canvas")
                    .auto_shrink([false, false])
                    .show(&mut child, |ui| {
                        // Checkerboard behind transparent pictures.
                        let (rect, _) =
                            ui.allocate_exact_size(shown.max(canvas.size()), egui::Sense::hover());
                        let img_rect = egui::Rect::from_center_size(
                            rect.center().max(canvas.min + shown / 2.0),
                            shown,
                        );
                        let p = ui.painter();
                        let cell = 12.0;
                        let mut y = img_rect.top();
                        let mut row = 0;
                        while y < img_rect.bottom() {
                            let mut x = img_rect.left();
                            let mut col = row % 2;
                            while x < img_rect.right() {
                                let c = if col % 2 == 0 {
                                    egui::Color32::from_gray(if theme.dark { 60 } else { 230 })
                                } else {
                                    egui::Color32::from_gray(if theme.dark { 45 } else { 200 })
                                };
                                let r = egui::Rect::from_min_size(
                                    egui::pos2(x, y),
                                    egui::vec2(cell, cell),
                                )
                                .intersect(img_rect);
                                p.rect_filled(r, 0.0, c);
                                x += cell;
                                col += 1;
                            }
                            y += cell;
                            row += 1;
                        }
                        p.image(
                            tex.id(),
                            img_rect,
                            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                            egui::Color32::WHITE,
                        );
                        ui.painter().text(
                            img_rect.left_bottom() + egui::vec2(4.0, -4.0),
                            egui::Align2::LEFT_BOTTOM,
                            format!("{:.0}%", z * 100.0),
                            egui::FontId::proportional(11.0),
                            theme.text_muted,
                        );
                        if self.pick_transparent {
                            self.pick_overlay(ui, img_rect, z);
                        }
                        if self.crop_select {
                            self.crop_overlay(ui, &theme, img_rect, z);
                        }
                    });
            }
            None => {
                child.centered_and_justified(|ui| {
                    ui.colored_label(theme.text_muted, s.t("gfx-empty"));
                });
            }
        }
        if let Some(panel) = panel {
            let context = format!(
                "Picture: {}\nOperations applied:\n{}",
                self.info_line(),
                if self.ops.is_empty() {
                    "(none)".to_string()
                } else {
                    self.ops
                        .iter()
                        .map(|o| format!("- {}", o.label()))
                        .collect::<Vec<_>>()
                        .join("\n")
                }
            );
            self.assistant.set_context("graphics state", context);
            if self.assistant.quick_actions.is_empty() {
                self.assistant.quick_actions =
                    hs_ui::ai_assistant::QuickAction::for_activity(&s, "graphics");
            }
            let mut child = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(panel)
                    .layout(egui::Layout::top_down(egui::Align::Min)),
            );
            child.set_clip_rect(panel.intersect(ui.clip_rect()));
            // The picture itself goes with the question: what is shown,
            // downscaled and encoded once per change. Assigned only when
            // it changed - the attachment is a few hundred KB and this
            // runs every frame the pane is open.
            if self.attach_sent != Some(self.render_version) {
                self.assistant.attachment = self.attachment_part();
                self.attach_sent = Some(self.render_version);
            }
            egui::Frame::new()
                .fill(theme.panel_bg)
                .stroke(egui::Stroke::new(1.0, theme.border))
                .show(&mut child, |ui| {
                    ui.set_min_width(260.0);
                    self.generate_section(ui, &s, &theme);
                    self.assistant.can_insert = false;
                    let _ = self.assistant.ui(ui, &s, &theme, "graphics");
                });
        } else {
            self.assistant.attachment = None;
            self.attach_sent = None;
        }
    }

    fn commands(&self) -> Vec<CommandDescriptor> {
        vec![
            CommandDescriptor {
                id: "graphics.open".into(),
                title: "Graphics: Open Image…".into(),
                shortcut_action: Some("file.open".into()),
            },
            CommandDescriptor {
                id: "graphics.open_icon".into(),
                title: "Graphics: Open Icon…".into(),
                shortcut_action: None,
            },
            CommandDescriptor {
                id: "graphics.convert_to_icon".into(),
                title: "Graphics: Convert to Icon".into(),
                shortcut_action: None,
            },
            CommandDescriptor {
                id: "graphics.save_as".into(),
                title: "Graphics: Save As…".into(),
                shortcut_action: Some("file.save_as".into()),
            },
            CommandDescriptor {
                id: "graphics.new_diagram".into(),
                title: "Graphics: New Diagram…".into(),
                shortcut_action: None,
            },
            CommandDescriptor {
                id: "graphics.new_generation".into(),
                title: "Graphics: New Generation…".into(),
                shortcut_action: None,
            },
            CommandDescriptor {
                id: "graphics.new_image".into(),
                title: "Graphics: New Image…".into(),
                shortcut_action: None,
            },
            CommandDescriptor {
                id: "graphics.diagram_properties".into(),
                title: "Graphics: Toggle Diagram Properties".into(),
                shortcut_action: None,
            },
            CommandDescriptor {
                id: "graphics.generator_prompt".into(),
                title: "Graphics: Toggle Generator Prompt".into(),
                shortcut_action: None,
            },
            CommandDescriptor {
                id: "graphics.ai".into(),
                title: "AI: Toggle Assistant".into(),
                shortcut_action: None,
            },
        ]
    }

    fn run_command(&mut self, id: &str, cx: &mut ToolContext) -> bool {
        match id {
            "graphics.open" | "file.open" => {
                self.pick_and_open(cx, Function::Image);
                true
            }
            "graphics.open_icon" => {
                self.pick_and_open(cx, Function::Icon);
                true
            }
            "graphics.convert_to_icon" => {
                self.convert_to_icon(cx);
                true
            }
            "graphics.new_diagram" => {
                self.pick_and_open(cx, Function::Diagram);
                true
            }
            "graphics.new_generation" => {
                self.pick_and_open(cx, Function::Generator);
                true
            }
            "graphics.new_image" => {
                self.new_image = Some(NewImage::default());
                true
            }
            "graphics.save_as" | "file.save_as" => {
                self.save_as();
                true
            }
            "graphics.ai" => {
                self.assistant.toggle("graphics");
                true
            }
            "graphics.diagram_properties" => match &mut self.diagram {
                Some(d) if self.kind == Kind::Diagram => {
                    d.show_props = !d.show_props;
                    true
                }
                _ => false,
            },
            "graphics.generator_prompt" => match &mut self.generator {
                Some(g) if self.kind == Kind::Generator => {
                    g.show_prompt = !g.show_prompt;
                    true
                }
                _ => false,
            },
            _ => false,
        }
    }

    fn current_uri(&self) -> Option<String> {
        if self.kind == Kind::Home {
            return None;
        }
        self.path.as_ref().map(|p| p.to_string_lossy().to_string())
    }

    fn uri_affinity(&self, uri: &str) -> Option<u8> {
        if self.kind == Kind::Home || self.path.is_some() {
            return None;
        }
        let p = Path::new(uri.strip_prefix("file://").unwrap_or(uri));
        if is_diagram_path(p) {
            // Only a *blank* diagram tab may be taken over: an untitled
            // diagram with nodes is someone's unsaved work (a Recent click
            // replaced one, 2026-10-22).
            let blank = self
                .diagram
                .as_ref()
                .is_some_and(|d| d.doc.nodes.is_empty() && !d.dirty());
            return (self.kind == Kind::Diagram && blank).then_some(60);
        }
        if !is_image_path(p) {
            return None;
        }
        let ico = p
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("ico"));
        // One tab per document: a loaded tab is found by `current_uri`
        // before affinity is consulted. An empty Icon tab takes `.ico`
        // files; an empty Image tab takes the rest.
        match self.kind {
            Kind::Icon => ico.then_some(50),
            Kind::Image => (!ico).then_some(50),
            _ => None,
        }
    }

    fn open(&mut self, item: OpenRequest, cx: &mut ToolContext) -> bool {
        match item {
            OpenRequest::File { uri, .. } => {
                let p = PathBuf::from(uri.strip_prefix("file://").unwrap_or(&uri));
                if is_diagram_path(&p) {
                    match self.load(&p) {
                        Ok(()) => return true,
                        Err(e) => {
                            cx.toast(ToastLevel::Error, e);
                            return false;
                        }
                    }
                }
                if !is_image_path(&p) {
                    return false;
                }
                let icon = p
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("ico"));
                if icon {
                    self.kind = Kind::Icon;
                } else if self.kind != Kind::Icon {
                    self.kind = Kind::Image;
                }
                match self.open_picture(&p, cx.services) {
                    Ok(()) => true,
                    Err(e) => {
                        cx.toast(ToastLevel::Error, e);
                        false
                    }
                }
            }
            OpenRequest::Text { mime, body } if mime == GRAPHICS_MIME => {
                let Ok(v) = serde_json::from_str::<serde_json::Value>(&body) else {
                    return false;
                };
                if v.get("new").and_then(|n| n.as_str()) == Some("icon") {
                    let Some(img) = self.hub.lock().take_pending_icon() else {
                        return false;
                    };
                    self.adopt_icon(img);
                    return true;
                }
                if v.get("new").and_then(|n| n.as_str()) == Some("diagram") {
                    self.kind = Kind::Diagram;
                    self.path = None;
                    self.diagram = Some(Box::new(diagram::DiagramState::blank()));
                    return true;
                }
                if v.get("new").and_then(|n| n.as_str()) == Some("generator") {
                    self.kind = Kind::Generator;
                    self.path = None;
                    self.generator = Some(Box::new(generator::GeneratorState::new()));
                    return true;
                }
                if let Some(doc) = v
                    .get("open_diagram")
                    .and_then(|d| serde_json::from_value::<hs_diagram::DiagramDoc>(d.clone()).ok())
                {
                    self.kind = Kind::Diagram;
                    self.path = None;
                    self.diagram = Some(Box::new(diagram::DiagramState::from_doc(doc)));
                    return true;
                }
                if let Some(path) = v.get("open_icon").and_then(|p| p.as_str()) {
                    self.kind = Kind::Icon;
                    return match self.load(Path::new(path)) {
                        Ok(()) => true,
                        Err(e) => {
                            cx.toast(ToastLevel::Error, e);
                            false
                        }
                    };
                }
                false
            }
            _ => false,
        }
    }

    fn save_state(&self) -> serde_json::Value {
        let mut value = serde_json::json!({
            "kind": self.kind.as_str(),
            "path": self.path.as_ref().map(|p| p.to_string_lossy().to_string()),
            "ops": self.ops,
        });
        if let Some(state) = &self.diagram {
            value["doc"] = serde_json::to_value(&*state.doc).unwrap_or(serde_json::Value::Null);
        }
        if let Some(state) = &self.generator {
            value["prompt"] = serde_json::Value::String(state.prompt.clone());
            value["diagram_kind"] = serde_json::Value::String(
                match state.kind {
                    hs_diagram::DiagramKind::Flow => "flow",
                    hs_diagram::DiagramKind::Architecture => "architecture",
                    hs_diagram::DiagramKind::Erd => "erd",
                    hs_diagram::DiagramKind::Sequence => "sequence",
                }
                .into(),
            );
            if let Some(doc) = &state.doc {
                value["doc"] = serde_json::to_value(doc).unwrap_or(serde_json::Value::Null);
            }
        }
        value
    }

    fn speakable(&self) -> Vec<Speakable> {
        self.assistant
            .last_answer()
            .map(|a| vec![Speakable::new("Assistant's last answer", a)])
            .unwrap_or_default()
    }

    fn printable(&self) -> Option<Printable> {
        let img = self.current.as_ref()?;
        let png = ops::encode(img, Format::Png, 100).ok()?;
        use base64::Engine;
        let b64 = base64::engine::general_purpose::STANDARD.encode(&png);
        Some(Printable {
            title: self.title().to_string(),
            subtitle: self.info_line(),
            html: format!("<img alt=\"\" src=\"data:image/png;base64,{b64}\">"),
        })
    }
}

/// A Graphics tool's own picture, the same in the sidebar row, the
/// dashboard's Functions card and the tab (CR-0076): the Material picture
/// when one fits, the tool's glyph, and that glyph's own colour for when
/// there is no picture.
pub fn tool_picture(
    f: Function,
) -> (
    Option<egui::ImageSource<'static>>,
    &'static str,
    egui::Color32,
) {
    let (name, colour) = match f {
        Function::Image => (Some("image"), egui::Color32::from_rgb(0x26, 0xa6, 0x9a)),
        Function::Icon => (None, egui::Color32::from_rgb(0xf5, 0x9e, 0x0b)),
        Function::Diagram => (None, egui::Color32::from_rgb(0x3b, 0x82, 0xf6)),
        Function::Generator => (None, egui::Color32::from_rgb(0xa8, 0x55, 0xf7)),
    };
    (name.and_then(hs_ui::fileicons::by_name), f.icon(), colour)
}

/// The tool a tab of `kind` belongs to; the dashboard belongs to none.
fn function_of(kind: Kind) -> Option<Function> {
    Function::ALL.into_iter().find(|f| f.kind() == kind)
}

/// Hand every tool picture's bytes to `ctx`, so the tab strip, which
/// draws them by bare URI, loads them before their source was drawn.
/// Cheap after the first call: the loader keeps the first copy.
fn register_pictures(ctx: &egui::Context) {
    for f in Function::ALL {
        if let Some(egui::ImageSource::Bytes { uri, bytes }) = tool_picture(f).0 {
            ctx.include_bytes(uri, bytes);
        }
    }
}

/// A sidebar row wearing the tool's picture, or its glyph in its colour.
fn function_list_row(
    ui: &mut egui::Ui,
    theme: &Theme,
    selected: bool,
    f: Function,
    title: &str,
) -> egui::Response {
    let (picture, glyph, colour) = tool_picture(f);
    match picture {
        Some(src) => form::list_row_icon(
            ui,
            theme,
            selected,
            &hs_ui::tree::TreeIcon::Image(src),
            title,
            None,
        ),
        None => form::conn_list_row(
            ui,
            theme,
            selected,
            hs_ui::icons::ConnIcon {
                glyph,
                image: None,
                tint: hs_ui::icons::ConnTint::Brand(colour),
            },
            title,
            None,
        ),
    }
}

/// The tool's picture (or coloured glyph) at `size`, centred in a square
/// `slot` - the dashboard's Functions card.
fn paint_picture(ui: &mut egui::Ui, f: Function, slot: f32, size: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(slot), egui::Sense::hover());
    let (picture, glyph, colour) = tool_picture(f);
    match picture {
        Some(src) => egui::Image::new(src)
            .fit_to_exact_size(egui::Vec2::splat(size))
            .paint_at(
                ui,
                egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(size)),
            ),
        None => {
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                glyph,
                egui::FontId::proportional(size),
                colour,
            );
        }
    }
}

/// A file being encoded and written off the UI thread: the path it
/// went to, or why it did not.
pub(crate) type Saving = hs_core::runtime::Offload<Result<PathBuf, String>>;

/// Make a file's bytes and write them, both on the blocking pool
/// (BUG-0099): a 12-megapixel PNG takes seconds to encode, and the frame
/// that asked for it must not be the one that waits. `encode` is the
/// whole of the work - the render, where one is due, and the encoding.
pub(crate) fn write_off_thread(
    rt: &hs_core::runtime::AppRuntime,
    path: PathBuf,
    encode: impl FnOnce() -> Result<Vec<u8>, String> + Send + 'static,
) -> Saving {
    rt.offload(move || {
        let bytes = encode()?;
        std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
        Ok(path)
    })
}

/// The status bar's line while a file is on its way to disk.
pub(crate) fn say_saving(cx: &mut ToolContext, path: &Path) {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    cx.status(cx.services.i18n.t_args("gfx-saving", &[("name", &name)]));
}

/// Say how a save ended - the toast it always had, and the status bar's
/// line replaced - and give the path it went to.
pub(crate) fn say_saved(cx: &mut ToolContext, done: Result<PathBuf, String>) -> Option<PathBuf> {
    match done {
        Ok(path) => {
            let said = cx
                .services
                .i18n
                .t_args("gfx-saved", &[("path", &path.display().to_string())]);
            cx.status(said.clone());
            cx.toast(ToastLevel::Success, said);
            Some(path)
        }
        Err(e) => {
            cx.status(e.clone());
            cx.toast(ToastLevel::Error, e);
            None
        }
    }
}

#[cfg(test)]
mod picture_tests {
    use super::*;

    /// CR-0076: every Graphics tool wears a picture of its own, or its
    /// glyph in a colour of its own, and no two tools look alike.
    #[test]
    fn every_tool_has_its_own_picture_or_coloured_glyph() {
        let mut seen = std::collections::HashSet::new();
        for f in Function::ALL {
            let (picture, glyph, colour) = tool_picture(f);
            let look = match picture {
                Some(egui::ImageSource::Bytes { uri, .. }) => uri.to_string(),
                Some(other) => panic!("{f:?}: an embedded picture, not {other:?}"),
                None => {
                    assert!(!glyph.is_empty(), "{f:?} has a glyph");
                    assert_ne!(colour, egui::Color32::TRANSPARENT, "{f:?} has a colour");
                    format!("{glyph}{colour:?}")
                }
            };
            assert!(seen.insert(look), "{f:?} looks like another tool");
            assert_eq!(function_of(f.kind()), Some(f), "{f:?}'s tab finds it");
        }
        assert_eq!(
            function_of(Kind::Home),
            None,
            "the dashboard keeps the rail's icon"
        );
        assert!(
            tool_picture(Function::Image).0.is_some(),
            "Image wears Material's picture"
        );
    }
}

#[cfg(test)]
mod close_tests {
    use super::*;

    #[test]
    fn a_dirty_diagram_autosaves_after_the_debounce() {
        let dir = std::env::temp_dir().join(format!("hs-graphics-autosave-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut t = GraphicsTool {
            kind: Kind::Diagram,
            drafts: Some(dir.clone()),
            ..Default::default()
        };
        t.diagram = Some(Box::new(diagram::DiagramState::from_doc(
            hs_diagram::template::flow(),
        )));
        t.diagram.as_mut().unwrap().dirty = true;
        t.draft_at = Some(std::time::Instant::now() - std::time::Duration::from_secs(2));
        t.autosave_draft();
        let names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        assert_eq!(names.len(), 1, "one autosaved draft: {names:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_assistant_answer_can_replace_the_diagram() {
        let mut t = GraphicsTool {
            kind: Kind::Diagram,
            diagram: Some(Box::new(diagram::DiagramState::new(
                hs_diagram::DiagramKind::Flow,
            ))),
            ..GraphicsTool::default()
        };
        let doc = hs_diagram::template::flow();
        let answer = format!(
            "Here is the diagram:\n```json\n{}\n```",
            hs_diagram::io::to_json(&doc)
        );
        assert!(t.apply_assistant_text(&answer));
        assert_eq!(t.diagram.as_ref().unwrap().doc.title, doc.title);
    }

    #[test]
    fn an_assistant_answer_can_append_to_the_diagram() {
        let mut t = GraphicsTool {
            kind: Kind::Diagram,
            diagram: Some(Box::new(diagram::DiagramState::new(
                hs_diagram::DiagramKind::Flow,
            ))),
            ..GraphicsTool::default()
        };
        let before = t.diagram.as_ref().unwrap().doc.nodes.len();
        let doc = hs_diagram::template::flow();
        let answer = format!(
            "Add these:\n```json\n{}\n```",
            hs_diagram::io::to_json(&doc)
        );
        assert!(t.append_assistant_text(&answer));
        let state = t.diagram.as_ref().unwrap();
        assert!(state.doc.nodes.len() > before);
        assert!(state.doc.nodes.iter().any(|n| n.id.starts_with("ai")));
    }

    fn stripes() -> DynamicImage {
        DynamicImage::ImageRgba8(image::RgbaImage::from_fn(4, 2, |x, y| {
            image::Rgba([x as u8 * 60, y as u8 * 100, 20, 255])
        }))
    }

    /// BUG-0086: what the blocking pool renders is what the frame used to:
    /// the committed operations over the original, then the sliders'. A
    /// base handed in is that first step already and is not made again.
    #[test]
    fn a_render_is_the_committed_operations_then_the_sliders() {
        let original = stripes();
        let (ops, pending) = (vec![Op::FlipH], vec![Op::Grayscale]);
        let r = render(&original, None, &ops, &pending, 8192);
        let base = ops::apply_all(&original, &ops);
        let shown = ops::apply_all(&base, &pending);
        assert_eq!(r.base.to_rgba8(), base.to_rgba8());
        assert_eq!(r.img.to_rgba8(), shown.to_rgba8());
        assert_eq!(r.colour.size, [4, 2]);
        let again = render(&original, Some(r.base.clone()), &[], &pending, 8192);
        assert!(Arc::ptr_eq(&again.base, &r.base), "the base is reused");
        assert_eq!(again.img.to_rgba8(), shown.to_rgba8());
    }

    /// BUG-0127: a render with a side over the texture limit is shown from
    /// a texture scaled to fit it, never handed over whole (that ended the
    /// app). The picture itself, and the size the panel shows, stay whole.
    #[test]
    fn a_render_over_the_texture_limit_is_shown_scaled_to_fit_it() {
        let ctx = egui::Context::default();
        let max = ctx.input(|i| i.max_texture_side);
        let wide = max as u32 + 952;
        let original = DynamicImage::ImageRgba8(image::RgbaImage::from_fn(wide, 10, |x, _| {
            image::Rgba([(x % 251) as u8, 90, 30, 255])
        }));
        let mut t = GraphicsTool::default();
        t.show_rendered(&ctx, render(&original, None, &[], &[], max));
        let made = t.texture.as_ref().expect("a texture").size();
        assert_eq!(made, [max, 7], "scaled to the limit, its shape kept");
        let whole = t.current.as_ref().expect("the picture");
        assert_eq!((whole.width(), whole.height()), (wide, 10));
        assert_eq!((t.controls.width, t.controls.height), (wide, 10));
        assert_eq!(t.controls.crop, [0, 0, wide, 10]);
        let texture = t.texture.clone().expect("a texture");
        assert_eq!(
            t.picture_size(&texture),
            egui::vec2(wide as f32, 10.0),
            "the canvas counts the picture's pixels, not the texture's"
        );
    }

    /// What leaves the tab is the picture as it is now. With a change
    /// that no render has caught up with, `current` is a step behind and
    /// `current_now` is not.
    #[test]
    fn what_is_saved_is_the_picture_as_it_is_now_not_the_last_render() {
        let original = stripes();
        // The last finished render: no operation yet, nothing due.
        let mut t = GraphicsTool {
            original: Some(Arc::new(original.clone())),
            current: Some(original.clone()),
            dirty: false,
            preview_dirty: false,
            ..GraphicsTool::default()
        };
        let settled = t.current_now().expect("a picture");
        assert_eq!(settled.to_rgba8(), original.to_rgba8());
        t.push(Op::FlipH);
        let now = t.current_now().expect("a picture");
        let flipped = ops::apply_all(&original, &[Op::FlipH]);
        assert_eq!(now.to_rgba8(), flipped.to_rgba8());
        assert_ne!(now.to_rgba8(), original.to_rgba8());
    }

    /// BUG-0099. The encode here waits for the test, so "not written
    /// yet" is certain and not a matter of timing: the call that saves
    /// returns with no file on disk and no answer, and the file is there,
    /// whole, once the work has been let go. (An encode run inside the
    /// call gives up waiting after a few seconds and fails the test
    /// rather than hanging it.)
    #[test]
    fn the_frame_that_saves_returns_before_the_file_is_written() {
        let rt = hs_core::runtime::AppRuntime::new(Arc::new(hs_core::runtime::NoopWaker))
            .expect("runtime");
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("saved.png");
        let png = ops::encode(&stripes(), Format::Png, 100).expect("a png");
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let bytes = png.clone();
        let work = write_off_thread(&rt, file.clone(), move || {
            let _ = wait.recv_timeout(std::time::Duration::from_secs(3));
            Ok(bytes)
        });
        assert!(
            !file.exists(),
            "the file was written in the call that saved"
        );
        assert!(work.take().is_none(), "nothing is saved yet");
        go.send(()).expect("the encode is waiting");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        let saved = loop {
            if let Some(r) = work.take() {
                break r;
            }
            assert!(std::time::Instant::now() < deadline, "no answer");
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        assert_eq!(saved, Ok(file.clone()));
        assert_eq!(std::fs::read(&file).unwrap(), png);
        // A file that cannot be written is an answer too, not a panic.
        let nowhere = dir.path().join("no-such-folder").join("x.png");
        let work = write_off_thread(&rt, nowhere, || Ok(vec![1]));
        let failed = loop {
            if let Some(r) = work.take() {
                break r;
            }
            assert!(std::time::Instant::now() < deadline, "no answer");
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        assert!(failed.is_err());
    }

    /// What the blocking pool runs to open a picture: the file's bytes,
    /// the picture decoded from them and its frames; a file that is not a picture
    /// is an error for the pane, not a panic.
    #[test]
    fn a_picture_file_is_read_and_decoded() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("stripes.png");
        let png = ops::encode(&stripes(), Format::Png, 100).expect("a png");
        std::fs::write(&file, &png).unwrap();
        let decoded = decode_image(&file).expect("decoded");
        assert_eq!(decoded.bytes, png);
        assert_eq!(decoded.img.dimensions(), (4, 2));
        assert_eq!(
            decoded.frames.len(),
            1,
            "a picture that is not an icon is its own one frame"
        );
        let not_a_picture = dir.path().join("notes.png");
        std::fs::write(&not_a_picture, "plain text").unwrap();
        assert!(decode_image(&not_a_picture).is_err());
    }

    #[test]
    fn undo_and_redo_restore_the_image_operations() {
        let mut t = GraphicsTool::default();
        t.push(Op::FlipH);
        t.push(Op::Grayscale);
        assert_eq!(t.ops.len(), 2);
        t.undo_edit();
        assert_eq!(t.ops, vec![Op::FlipH]);
        t.undo_edit();
        assert!(t.ops.is_empty());
        t.redo_edit();
        assert_eq!(t.ops, vec![Op::FlipH]);
        t.redo_edit();
        assert_eq!(t.ops, vec![Op::FlipH, Op::Grayscale]);
    }

    #[test]
    fn a_new_edit_clears_the_redo_stack() {
        let mut t = GraphicsTool::default();
        t.push(Op::FlipH);
        t.undo_edit();
        assert_eq!(t.redo_stack.len(), 1);
        t.push(Op::FlipV);
        assert!(t.redo_stack.is_empty());
        assert_eq!(t.ops, vec![Op::FlipV]);
    }

    #[test]
    fn the_diagram_alias_is_recognised() {
        assert!(is_diagram_path(Path::new("a.hdiag")));
        assert!(is_diagram_path(Path::new("a.diagram.json")));
        assert!(is_diagram_path(Path::new("A.DIAGRAM.JSON")));
        assert!(!is_diagram_path(Path::new("a.json")));
    }

    #[test]
    fn closing_a_diagram_writes_a_draft() {
        let dir = std::env::temp_dir().join(format!("hs-graphics-draft-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut t = GraphicsTool {
            kind: Kind::Diagram,
            drafts: Some(dir.clone()),
            ..Default::default()
        };
        t.diagram = Some(Box::new(diagram::DiagramState::from_doc(
            hs_diagram::template::flow(),
        )));
        assert!(matches!(t.on_close(), CloseDecision::Close));
        let names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        assert_eq!(names.len(), 1, "one draft: {names:?}");
        assert!(names[0].ends_with(".hdiag"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod button_label_tests {
    /// CR-0063: every button and menu item names its action with a glyph
    /// before its label - no bare translated label is left in a button.
    #[test]
    fn no_button_is_a_bare_label() {
        let sources = [
            ("activity.rs", include_str!("activity.rs")),
            ("diagram.rs", include_str!("diagram.rs")),
            ("generator.rs", include_str!("generator.rs")),
            ("lib.rs", include_str!("lib.rs")),
        ];
        let needles = [
            concat!(".button(", "s.t("),
            concat!(".small_button(", "s.t("),
            concat!("Button::new(", "s.t("),
            concat!("menu_button(", "s.t("),
        ];
        for (file, text) in sources {
            // Whitespace is dropped, so a call split over lines counts too.
            let joined: String = text.split_whitespace().collect();
            for needle in needles {
                assert!(
                    !joined.contains(needle),
                    "{file} still has a bare `{needle}`"
                );
            }
        }
    }
}
