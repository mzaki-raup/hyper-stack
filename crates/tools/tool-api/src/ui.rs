//! The API client's panels: the collections sidebar, the request editor
//! (method, URL, params, headers, body, auth, scripts, docs) and the
//! response viewer (body as pretty JSON / raw / preview, headers, cookies,
//! test results, console).

use hs_core::Services;
use hs_core::tool::{Action, ToastLevel, Tool, ToolContext};
use hs_editor::buffer::Buffer;
use hs_editor::cursor::Cursors;
use hs_editor::languages;
use hs_editor::view::{EditorTheme, EditorView};
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::kv_editor::{KvEditor, KvRow};
use hs_ui::theme::Theme;

use crate::ApiTool;
use crate::model::{
    Auth, AuthKind, BodyKind, Collection, Folder, GRPC, Item, Kv, METHODS, Request, WS,
};
use crate::send::Exchange;
use hs_ui::tip::TipExt;

pub struct SaveTo {
    pub collection: String,
    pub folder: Option<String>,
    pub name: String,
}

/// The JSON/text body editor on `hs-editor`.
pub struct BodyEditor {
    buf: Buffer,
    cursors: Cursors,
    view: EditorView,
}

impl BodyEditor {
    pub fn new(s: &Services) -> Self {
        let st = s.settings.read();
        let dark = Theme::from_settings(&st.appearance).dark;
        let mut view = EditorView::new(
            egui::Id::new(("hs-api-body", hs_core::new_id())),
            languages::by_extension("json"),
            dark,
            st.editor.font_size,
        );
        view.right_click_copy_paste = st.editor.right_click_copy_paste;
        // A `{{ name }}` in the body shows its value on hover.
        view.var_tips = true;
        Self {
            buf: Buffer::from_text(""),
            cursors: Cursors::default(),
            view,
        }
    }
    pub fn set_text(&mut self, text: &str, kind: BodyKind) {
        self.buf = Buffer::from_text(text);
        self.cursors = Cursors::default();
        self.view.set_language(languages::by_extension(match kind {
            BodyKind::Json => "json",
            BodyKind::Xml => "xml",
            BodyKind::GraphQl => "graphql",
            _ => "txt",
        }));
    }
    /// Load a body and lay it out: a request that arrived on one line
    /// (an import, an assistant block, a paste) is readable at once.
    /// Typing is never reformatted under the cursor; only loading is.
    pub fn set_text_pretty(&mut self, text: &str, kind: BodyKind) {
        let pretty = match kind {
            BodyKind::Json => hs_core::fmt::pretty_json(text),
            BodyKind::Xml => hs_core::fmt::pretty_xml(text),
            _ => None,
        };
        self.set_text(pretty.as_deref().unwrap_or(text), kind);
    }

    pub fn text(&self) -> String {
        self.buf.text()
    }
    /// Bumps on every edit; cheaper than comparing the text.
    pub fn version(&self) -> u64 {
        self.buf.version()
    }
    pub(crate) fn show(&mut self, ui: &mut egui::Ui, theme: &Theme) {
        let ed = EditorTheme::for_theme(theme);
        self.view.show(ui, &mut self.buf, &mut self.cursors, &ed);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum BodyMode {
    #[default]
    Pretty,
    Raw,
    Preview,
}

/// How much of a body's text the plain Preview shows. egui lays a label
/// out whole, and one over 16 MB of text held the window 8 s (BUG-0129);
/// this many characters are laid out in well under a frame's budget.
const PREVIEW_CHARS: usize = 20_000;

/// What the viewer shows of a response's body: everything that reads the
/// whole body - the copy the Preview and Save take, its text in the
/// editor's buffers (laid out as JSON or XML for Pretty, as it came for
/// Raw), the tags stripped for a plain preview. Made once by
/// [`BodyShown::of`] in the task that fetched the response; made on the
/// frame the response arrived it held the window 225 ms for 12 MB
/// (BUG-0128).
pub struct BodyShown {
    raw: std::sync::Arc<[u8]>,
    /// The Pretty view's buffer: the text laid out again, or as it came
    /// when it could not be.
    buf: Buffer,
    /// The Raw view's buffer, the text as it came with what is not UTF-8
    /// replaced. `None` when Pretty's buffer is that text already.
    raw_buf: Option<Buffer>,
    ext: &'static str,
    /// The Preview of a body that is not a picture: the first
    /// [`PREVIEW_CHARS`] of its text, tags stripped. Empty for a picture.
    plain: String,
    /// Whether that text had more than is kept.
    plain_cut: bool,
    sniffed: hs_core::sniff::Sniffed,
    image_uri: String,
}

impl BodyShown {
    /// Read `ex`'s body for the viewer. This is work in proportion to the
    /// body: call it off the UI thread.
    pub fn of(ex: &Exchange) -> Self {
        let sn = hs_core::sniff::sniff(&ex.body);
        let ct = ex
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
            .map(|(_, v)| v.to_lowercase())
            .unwrap_or_default();
        let text = String::from_utf8_lossy(&ex.body).into_owned();
        let (pretty, ext) = if ct.contains("json") || sn.ext == "json" {
            (hs_core::fmt::pretty_json(&text), "json")
        } else if ct.contains("xml") || sn.ext == "xml" {
            (hs_core::fmt::pretty_xml(&text), "xml")
        } else if ct.contains("html") {
            (hs_core::fmt::pretty_xml(&text), "html")
        } else {
            (None, "txt")
        };
        let mut buf = Buffer::from_text(pretty.as_deref().unwrap_or(&text));
        // The view asks for the longest line on its first frame, and the
        // buffer walks every line to answer: have the answer kept here.
        buf.max_line_chars();
        let picture = matches!(
            sn.kind,
            hs_core::sniff::Kind::Image | hs_core::sniff::Kind::Svg
        );
        let (plain, plain_cut) = if picture {
            (String::new(), false)
        } else {
            let all = hs_core::html::strip_tags(&text);
            match all.char_indices().nth(PREVIEW_CHARS) {
                Some((cut, _)) => (all[..cut].to_string(), true),
                None => (all, false),
            }
        };
        let raw_buf = pretty.is_some().then(|| {
            let mut raw_buf = Buffer::from_text(&text);
            raw_buf.max_line_chars();
            raw_buf
        });
        Self {
            raw: std::sync::Arc::from(ex.body.as_slice()),
            buf,
            raw_buf,
            ext,
            plain,
            plain_cut,
            image_uri: format!("bytes://api-response-{}.{}", hs_core::new_id(), sn.ext),
            sniffed: sn,
        }
    }
}

/// The response body, highlighted and read-only.
pub struct ResponseView {
    buf: Buffer,
    cursors: Cursors,
    view: EditorView,
    mode: BodyMode,
    raw: std::sync::Arc<[u8]>,
    raw_buf: Option<Buffer>,
    raw_cursors: Cursors,
    raw_view: EditorView,
    plain: String,
    plain_cut: bool,
    sniffed: Option<hs_core::sniff::Sniffed>,
    image_uri: String,
    /// The pictures of earlier responses, for egui to let go of on the
    /// next frame: it keeps a picture's bytes and texture until told.
    stale: Vec<String>,
}

impl ResponseView {
    pub fn new(s: &Services) -> Self {
        let st = s.settings.read();
        let dark = Theme::from_settings(&st.appearance).dark;
        let mut view = EditorView::new(
            egui::Id::new(("hs-api-response", hs_core::new_id())),
            languages::by_extension("json"),
            dark,
            st.editor.font_size,
        );
        view.read_only = true;
        // Raw is the text and nothing else: no colours, no line numbers.
        let mut raw_view = EditorView::new(
            egui::Id::new(("hs-api-response-raw", hs_core::new_id())),
            languages::by_extension("txt"),
            dark,
            st.editor.font_size,
        );
        raw_view.read_only = true;
        raw_view.show_gutter = false;
        Self {
            buf: Buffer::from_text(""),
            cursors: Cursors::default(),
            view,
            mode: BodyMode::Pretty,
            raw: std::sync::Arc::from(Vec::new()),
            raw_buf: None,
            raw_cursors: Cursors::default(),
            raw_view,
            plain: String::new(),
            plain_cut: false,
            sniffed: None,
            image_uri: String::new(),
            stale: Vec::new(),
        }
    }

    /// Show a body that [`BodyShown::of`] has read: nothing here reads it
    /// again, so this is safe on the frame the response arrives.
    pub fn set(&mut self, shown: BodyShown) {
        let BodyShown {
            raw,
            buf,
            raw_buf,
            ext,
            plain,
            plain_cut,
            sniffed,
            image_uri,
        } = shown;
        self.raw = raw;
        self.raw_buf = raw_buf;
        self.raw_cursors = Cursors::default();
        self.plain = plain;
        self.plain_cut = plain_cut;
        self.view.set_language(languages::by_extension(ext));
        self.buf = buf;
        self.cursors = Cursors::default();
        self.stale
            .push(std::mem::replace(&mut self.image_uri, image_uri));
        self.mode = if sniffed.kind == hs_core::sniff::Kind::Image {
            BodyMode::Preview
        } else {
            BodyMode::Pretty
        };
        self.sniffed = Some(sniffed);
    }

    pub(crate) fn show(&mut self, ui: &mut egui::Ui, s: &Services, theme: &Theme) {
        for uri in self.stale.drain(..) {
            ui.ctx().forget_image(&uri);
        }
        // Beside a table of messages the actions have a row of their own.
        let narrow = ui.available_width() < 480.0;
        ui.horizontal(|ui| {
            hs_ui::form::selectable_value(
                ui,
                &mut self.mode,
                BodyMode::Pretty,
                s.t("api-body-pretty"),
            );
            hs_ui::form::selectable_value(ui, &mut self.mode, BodyMode::Raw, s.t("api-body-raw"));
            hs_ui::form::selectable_value(
                ui,
                &mut self.mode,
                BodyMode::Preview,
                s.t("api-body-preview"),
            );
            ui.separator();
            if let Some(sn) = &self.sniffed {
                ui.label(
                    egui::RichText::new(format!("{} · {}", sn.label, human_size(self.raw.len())))
                        .color(theme.text_muted),
                );
            }
            if !narrow {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    self.actions(ui, s);
                });
            }
        });
        if narrow {
            ui.horizontal(|ui| self.actions(ui, s));
        }
        ui.add_space(4.0);
        match self.mode {
            BodyMode::Pretty => {
                let ed = EditorTheme::for_theme(theme);
                self.view.show(ui, &mut self.buf, &mut self.cursors, &ed);
            }
            BodyMode::Raw => {
                // The text as it came, through the editor's view, which
                // draws the lines and columns in sight: one text field over
                // the whole body held the window 13 to 47 s for 16 MB
                // (BUG-0129).
                let ed = EditorTheme::for_theme(theme);
                let buf = self.raw_buf.as_mut().unwrap_or(&mut self.buf);
                self.raw_view.show(ui, buf, &mut self.raw_cursors, &ed);
            }
            BodyMode::Preview => {
                egui::ScrollArea::both()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        match self.sniffed.as_ref().map(|sn| sn.kind) {
                            Some(hs_core::sniff::Kind::Image | hs_core::sniff::Kind::Svg) => {
                                ui.add(
                                    // The same bytes every frame, not a
                                    // copy of them.
                                    egui::Image::from_bytes(
                                        self.image_uri.clone(),
                                        egui::load::Bytes::Shared(self.raw.clone()),
                                    )
                                    .max_size(egui::vec2(ui.available_width(), 2000.0)),
                                );
                            }
                            _ => {
                                // Sanitised text: tags stripped, no scripts, as a plain preview.
                                if self.plain_cut {
                                    ui.label(
                                        egui::RichText::new(s.i18n.t_args(
                                            "api-preview-cut",
                                            &[("shown", &grouped(PREVIEW_CHARS))],
                                        ))
                                        .color(theme.text_muted),
                                    );
                                    ui.add_space(form::ROW_GAP);
                                }
                                ui.add(egui::Label::new(self.plain.as_str()).wrap());
                            }
                        }
                    });
            }
        }
    }

    /// Copy and Save.
    fn actions(&self, ui: &mut egui::Ui, s: &Services) {
        if ui
            .small_button(format!("{} {}", ph::COPY, s.t("api-copy-body")))
            .clicked()
        {
            // What Pretty shows: the text laid out again, or the
            // text as it came, its line ends included.
            let text = if self.raw_buf.is_none() {
                String::from_utf8_lossy(&self.raw).into_owned()
            } else if self.buf.eol == hs_editor::buffer::Eol::CrLf {
                self.buf.text().replace('\n', "\r\n")
            } else {
                self.buf.text()
            };
            ui.ctx().copy_text(text);
        }
        let save = ui
            .small_button(format!("{} {}", ph::FLOPPY_DISK, s.t("api-save-body")))
            .clicked();
        if let Some(sn) = &self.sniffed
            && let Some(p) = hs_core::file_dialog::one("api-save-body", save, || {
                hs_core::file_dialog::Dialog::new()
                    .set_file_name(format!("response.{}", sn.ext))
                    .save_file()
            })
        {
            // Written off the UI thread: a response can be large
            // (BUG-0164).
            let raw = self.raw.clone();
            s.runtime.spawn_blocking(move || {
                if let Err(e) = std::fs::write(&p, &*raw) {
                    tracing::warn!("save response body: {e}");
                }
            });
        }
    }
}

/// `n` with its thousands set apart: 20,000.
fn grouped(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, d) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(d);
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

/// The colour an HTTP method is shown in. Fixed colours rather than theme
/// roles: these are the ones every API tool uses, and a reader picks the
/// verb out by its colour before reading the word. Owner's rule,
/// 2026-10-17.
pub fn method_rgb(method: &str) -> Option<egui::Color32> {
    Some(match method {
        "GET" => egui::Color32::from_rgb(0x3F, 0xB9, 0x50),
        "POST" => egui::Color32::from_rgb(0x3B, 0x82, 0xF6),
        "PUT" => egui::Color32::from_rgb(0xF5, 0x9E, 0x0B),
        "PATCH" => egui::Color32::from_rgb(0xA8, 0x55, 0xF7),
        "DELETE" => egui::Color32::from_rgb(0xEF, 0x44, 0x44),
        crate::model::WS => egui::Color32::from_rgb(0x14, 0xB8, 0xA6),
        crate::model::GRPC => egui::Color32::from_rgb(0xEC, 0x48, 0x99),
        // HEAD, OPTIONS and TRACE have no colour of their own: they are
        // rare enough that one would be noise.
        _ => return None,
    })
}

pub fn method_colour(theme: &Theme, method: &str) -> egui::Color32 {
    method_rgb(method).unwrap_or(theme.text_muted)
}

fn to_rows(list: &[Kv]) -> Vec<KvRow> {
    list.iter()
        .map(|k| KvRow {
            enabled: k.enabled,
            key: k.key.clone(),
            value: k.value.clone(),
            secret: false,
        })
        .collect()
}

fn from_rows(rows: &[KvRow], old: &[Kv]) -> Vec<Kv> {
    rows.iter()
        .enumerate()
        .map(|(i, r)| Kv {
            enabled: r.enabled,
            key: r.key.clone(),
            value: r.value.clone(),
            description: old
                .get(i)
                .map(|k| k.description.clone())
                .unwrap_or_default(),
        })
        .collect()
}

fn kv_table(ui: &mut egui::Ui, theme: &Theme, s: &Services, list: &mut Vec<Kv>, id: &str) {
    let mut rows = to_rows(list);
    let r = ui
        .push_id(id, |ui| {
            KvEditor {
                theme,
                key_hint: &s.t("api-kv-key"),
                value_hint: &s.t("api-kv-value"),
                add_label: &s.t("api-kv-add"),
                allow_secret: false,
            }
            .show(ui, &mut rows)
        })
        .inner;
    if r.changed || rows.len() != list.len() {
        *list = from_rows(&rows, list);
    }
}

// ---------------------------------------------------------------------------
// Sidebar

pub(crate) enum SideAction {
    Open(String, String),
    NewRequest(String, Option<String>),
    NewFolder(String, Option<String>),
    /// Open the runner of a collection, or of one of its folders.
    Run(String, Option<String>),
    /// Open the cookie jar's manager.
    Cookies,
    Rename(String, String, String),
    Delete(String, Option<String>),
    Duplicate(String, String),
    /// A whole collection copied beside itself, with everything in it.
    DuplicateCollection(String),
    Export(String),
    /// A collection, or one of its folders, as OpenAPI.
    ExportOpenApi(String, Option<String>),
    /// Open the Mock tab of this collection, or an empty one.
    Mock(Option<String>),
    Import,
    NewCollection,
    LoadHistory(usize),
    /// Open a collection's management page in its own tab.
    ManageCollection(String),
    /// Open a package library in its own tab.
    OpenLibrary(String),
    NewLibrary,
    DeleteLibrary(String),
    /// A dragged row's new home: out of `from_folder` at `from`, into
    /// `to_folder` at the boundary `to`. The two folders are equal for a
    /// reorder within one level and differ when a row moves between
    /// levels. `collection` empty means the collections themselves.
    /// Move a request or folder: out of (`from_collection`,
    /// `from_folder`) at `from`, into (`to_collection`, `to_folder`) at
    /// `to`. Two empty collection ids mean the collections themselves,
    /// which are a flat list. `to` may be `usize::MAX` for "at the end",
    /// which is what a drop onto a folder or a collection means.
    MoveItem {
        from_collection: String,
        from_folder: Option<String>,
        from: usize,
        to_collection: String,
        to_folder: Option<String>,
        to: usize,
    },
}

pub fn sidebar(t: &mut ApiTool, ui: &mut egui::Ui, cx: &mut ToolContext, theme: &Theme) {
    let s = cx.services;
    let mut actions: Vec<SideAction> = Vec::new();
    form::header_bar(ui, theme, |ui| {
        ui.label(egui::RichText::new(s.t("tool-api")).strong().size(15.0));
    });
    // Labelled, and wrapping in a narrow sidebar (CR-0063): a label never
    // breaks inside its button - the whole button moves to the next row
    // (owner's screen check, 2026-11-07: "Import" stood in a column).
    ui.horizontal_wrapped(|ui| {
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
        if form::button(ui, theme, ph::FOLDER_PLUS, &s.t("api-new-collection"))
            .tip(s.t("api-new-collection"))
            .clicked()
        {
            actions.push(SideAction::NewCollection);
        }
        let collection = t.state_collection();
        if ui
            .add_enabled(collection.is_some(), |ui: &mut egui::Ui| {
                form::button(ui, theme, ph::FOLDER_PLUS, &s.t("api-new-folder"))
            })
            .tip(s.t("api-new-folder"))
            .clicked()
            && let Some(c) = collection
        {
            actions.push(SideAction::NewFolder(c, None));
        }
        if form::button(ui, theme, ph::PLUS, &s.t("api-new-request"))
            .tip(s.t("api-new-request"))
            .clicked()
        {
            match t.home_for_new_request() {
                Some((c, folder)) => actions.push(SideAction::NewRequest(c, folder)),
                None => actions.push(SideAction::NewCollection),
            }
        }
        if form::button(ui, theme, ph::DOWNLOAD_SIMPLE, &s.t("api-import"))
            .tip(s.t("api-import-tip"))
            .clicked()
        {
            actions.push(SideAction::Import);
        }
        let mut shown = t.show_history;
        if form::toggle_button(
            ui,
            &mut shown,
            &format!("{} {}", ph::CLOCK_COUNTER_CLOCKWISE, s.t("api-history")),
        )
        .clicked()
        {
            t.show_history = shown;
        }
        if form::button(ui, theme, ph::COOKIE, &s.t("api-cookies"))
            .tip(s.t("api-cookies-tip"))
            .clicked()
        {
            actions.push(SideAction::Cookies);
        }
        if form::button(ui, theme, crate::mock_tab::ICON, &s.t("api-mock"))
            .tip(s.t("api-mock-tip"))
            .clicked()
        {
            actions.push(SideAction::Mock(None));
        }
    });
    ui.add(
        form::line_edit(&mut t.filter)
            .hint_text(s.t("api-filter"))
            .desired_width(f32::INFINITY),
    );
    ui.add_space(4.0);
    let filter = t.filter.trim().to_lowercase();
    let selected = t.state_request_id();
    // The tree keeps the top; the package libraries get the bottom ~30 %,
    // scrolling on their own.
    let avail = ui.available_height();
    let lib_h = (avail * 0.3).clamp(120.0, 280.0);
    let tree_h = (avail - lib_h - 10.0).max(80.0);
    egui::ScrollArea::vertical()
        .id_salt("api-sidebar")
        .auto_shrink([false, false])
        .max_height(tree_h)
        .show(ui, |ui| {
            if t.collections.is_empty() {
                form::note(ui, theme, hs_ui::icons::INFO, &s.t("api-empty-hint"));
            }
            let mut collections = hs_ui::reorder::Reorder::new("api-collections");
            for (ci, c) in t.collections.iter().enumerate() {
                // The row is the header's height before it opens, so the
                // picture and the grip share its middle line; the body
                // gets the usual height back (owner, 2026-11-07).
                let row_h = ui.text_style_height(&egui::TextStyle::Body)
                    + 2.0 * ui.spacing().button_padding.y;
                let header = collections.group_row(ui, ci, row_h, |ui| {
                    let saved_h = ui.spacing().interact_size.y;
                    ui.spacing_mut().interact_size.y = row_h;
                    let r = ui
                        .horizontal(|ui| {
                            if let Some(icon) = hs_ui::fileicons::by_name("folder-api") {
                                ui.add(
                                    egui::Image::new(icon)
                                        .fit_to_exact_size(egui::vec2(16.0, 16.0)),
                                );
                            }
                            egui::CollapsingHeader::new(egui::RichText::new(&c.name).strong())
                                .id_salt(("api-col", &c.id))
                                .default_open(true)
                                .show(ui, |ui| {
                                    ui.spacing_mut().interact_size.y = saved_h;
                                    items_ui(
                                        ui,
                                        theme,
                                        s,
                                        &c.id,
                                        None,
                                        &c.items,
                                        &filter,
                                        selected.as_deref(),
                                        &mut actions,
                                    );
                                })
                        })
                        .inner;
                    ui.spacing_mut().interact_size.y = saved_h;
                    r
                });
                // The collection itself takes a row, so a request can be
                // dragged to another collection even when that one is
                // collapsed or empty - the case with no rows to aim
                // between. Owner's report, 2026-10-18.
                let root = scope_of(&c.id, None);
                if hs_ui::reorder::dragged_scope(ui.ctx()).is_some_and(|src| src != root)
                    && let Some(d) =
                        hs_ui::reorder::drop_onto(ui, header.header_response.rect, theme.accent)
                {
                    let (from_collection, from_folder) = from_scope(&d.scope);
                    actions.push(SideAction::MoveItem {
                        from_collection,
                        from_folder,
                        from: d.index,
                        to_collection: c.id.clone(),
                        to_folder: None,
                        to: usize::MAX,
                    });
                }
                header.header_response.context_menu(|ui| {
                    if ui
                        .button(format!("{} {}", ph::PLUS, s.t("api-new-request")))
                        .clicked()
                    {
                        actions.push(SideAction::NewRequest(c.id.clone(), None));
                        ui.close();
                    }
                    if ui
                        .button(format!("{} {}", ph::FOLDER_PLUS, s.t("api-new-folder")))
                        .clicked()
                    {
                        actions.push(SideAction::NewFolder(c.id.clone(), None));
                        ui.close();
                    }
                    if ui
                        .button(format!("{} {}", ph::PENCIL_SIMPLE, s.t("api-rename")))
                        .clicked()
                    {
                        actions.push(SideAction::Rename(
                            c.id.clone(),
                            c.id.clone(),
                            c.name.clone(),
                        ));
                        ui.close();
                    }
                    if ui
                        .button(format!("{} {}", ph::COPY_SIMPLE, s.t("api-duplicate")))
                        .clicked()
                    {
                        actions.push(SideAction::DuplicateCollection(c.id.clone()));
                        ui.close();
                    }
                    if ui
                        .button(format!("{} {}", ph::EXPORT, s.t("api-export-postman")))
                        .clicked()
                    {
                        actions.push(SideAction::Export(c.id.clone()));
                        ui.close();
                    }
                    if ui
                        .button(format!("{} {}", ph::EXPORT, s.t("api-export-openapi")))
                        .clicked()
                    {
                        actions.push(SideAction::ExportOpenApi(c.id.clone(), None));
                        ui.close();
                    }
                    ui.separator();
                    if ui
                        .button(format!("{} {}", ph::PLAY, s.t("api-run-menu")))
                        .clicked()
                    {
                        actions.push(SideAction::Run(c.id.clone(), None));
                        ui.close();
                    }
                    if ui
                        .button(format!(
                            "{} {}",
                            crate::mock_tab::ICON,
                            s.t("api-mock-menu")
                        ))
                        .clicked()
                    {
                        actions.push(SideAction::Mock(Some(c.id.clone())));
                        ui.close();
                    }
                    if ui
                        .button(format!("{} {}", ph::GEAR, s.t("api-manage-collection")))
                        .clicked()
                    {
                        actions.push(SideAction::ManageCollection(c.id.clone()));
                        ui.close();
                    }
                    ui.separator();
                    if ui
                        .button(format!("{} {}", ph::TRASH, s.t("api-delete-collection")))
                        .clicked()
                    {
                        actions.push(SideAction::Delete(c.id.clone(), None));
                        ui.close();
                    }
                });
            }
            if let Some((from, to)) = collections.finish(ui, theme.accent) {
                actions.push(SideAction::MoveItem {
                    from_collection: String::new(),
                    from_folder: None,
                    from,
                    to_collection: String::new(),
                    to_folder: None,
                    to,
                });
            }
            if t.show_history {
                ui.add_space(8.0);
                ui.separator();
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(s.t("api-history"))
                            .strong()
                            .color(theme.text_muted),
                    )
                    .selectable(false)
                    .sense(egui::Sense::click()),
                )
                .context_menu(|ui| {
                    if ui
                        .add_enabled(
                            !t.history.is_empty(),
                            egui::Button::new(format!(
                                "{} {}",
                                ph::BROOM,
                                s.t("api-history-clear")
                            )),
                        )
                        .clicked()
                    {
                        t.confirm_history = Some(None);
                        ui.close();
                    }
                });
                if t.history.is_empty() {
                    ui.label(egui::RichText::new(s.t("api-history-empty")).weak());
                }
                let mut pick = None;
                for (i, h) in t.history.iter().enumerate().rev().take(60) {
                    let col = status_colour(theme, h.status);
                    let text = format!("{} {} {}", h.status, h.method, h.url);
                    let r = ui
                        .add(
                            egui::Label::new(egui::RichText::new(text).small().color(col))
                                .truncate()
                                .selectable(false)
                                .sense(egui::Sense::click()),
                        )
                        .tip(format!("{} · {} ms", h.at, h.millis));
                    if r.clicked() {
                        actions.push(SideAction::LoadHistory(i));
                    }
                    r.context_menu(|ui| {
                        if ui
                            .button(format!(
                                "{} {}",
                                hs_ui::icons::TRASH,
                                s.t("api-history-remove")
                            ))
                            .clicked()
                        {
                            pick = Some(Some(i));
                            ui.close();
                        }
                        if ui
                            .button(format!("{} {}", ph::BROOM, s.t("api-history-clear")))
                            .clicked()
                        {
                            pick = Some(None);
                            ui.close();
                        }
                    });
                }
                if pick.is_some() {
                    t.confirm_history = pick;
                }
            }
        });
    ui.add_space(4.0);
    ui.separator();
    libraries_section(t, ui, s, theme, lib_h, &mut actions);
    apply_side_actions(t, actions, cx);
}

/// The sidebar's lower section: the workspace's package libraries, one row
/// each, opening in their own tab.
fn libraries_section(
    t: &ApiTool,
    ui: &mut egui::Ui,
    s: &Services,
    theme: &Theme,
    height: f32,
    actions: &mut Vec<SideAction>,
) {
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(s.t("api-libraries"))
                .small()
                .strong()
                .color(theme.text_muted),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if hs_ui::form::icon_button(ui, theme, ph::PLUS, 16.0, false)
                .tip(s.t("api-new-library"))
                .clicked()
            {
                actions.push(SideAction::NewLibrary);
            }
        });
    });
    let open = match &t.state.mode {
        crate::TabMode::Library(id) => Some(id.as_str()),
        _ => None,
    };
    egui::ScrollArea::vertical()
        .id_salt("api-libraries")
        .auto_shrink([false, false])
        .max_height((height - 30.0).max(60.0))
        .show(ui, |ui| {
            if t.libraries.is_empty() {
                form::hint(ui, theme, &s.t("api-libraries-empty"));
                return;
            }
            for l in &t.libraries {
                let kind = s.t(l.kind.label_key());
                let sub = if l.enabled {
                    kind
                } else {
                    format!("{kind} · {}", s.t("disabled"))
                };
                // The custom library in its colour (CR-0048).
                let r = form::conn_list_row(
                    ui,
                    theme,
                    open == Some(l.id.as_str()),
                    crate::library_icon(l.kind),
                    &l.name,
                    Some(&sub),
                );
                if r.clicked() {
                    actions.push(SideAction::OpenLibrary(l.id.clone()));
                }
                r.context_menu(|ui| {
                    if ui
                        .button(format!("{} {}", ph::TRASH, s.t("api-library-delete")))
                        .clicked()
                    {
                        actions.push(SideAction::DeleteLibrary(l.id.clone()));
                        ui.close();
                    }
                });
            }
        });
}

/// Carry out what the sidebar (or the home tab) asked for. Its own
/// function so the home tab can push the same actions rather than
/// repeating what each one means.
pub(crate) fn apply_side_actions(t: &mut ApiTool, actions: Vec<SideAction>, cx: &mut ToolContext) {
    let s = cx.services;
    for a in actions {
        match a {
            SideAction::Open(c, r) => {
                // The shell decides where it lands: the tab that already
                // holds this request, an empty one, or a new one.
                cx.open(
                    "api",
                    Some(hs_core::tool::OpenRequest::File {
                        uri: format!("api://{c}/{r}"),
                        line: None,
                    }),
                );
            }
            SideAction::NewRequest(c, folder) => {
                // Numbered against the folder it lands in, so a second
                // New Request does not collide with the first.
                let taken = t.sibling_names(&c, folder.as_deref());
                let name = crate::model::free_name(&s.t("api-new-request-name"), &taken);
                t.new_request();
                t.request.name = name.clone();
                t.save_as(&c, folder.as_deref(), &name, cx);
            }
            SideAction::NewFolder(c, folder) => {
                if let Some(col) = t.collections.iter_mut().find(|x| x.id == c)
                    && let Some(items) = col.items_mut(folder.as_deref())
                {
                    let base = s.t("api-new-folder-name");
                    // Requests and folders share one namespace in a level
                    // (rename and drag already treat them so).
                    let name =
                        crate::unique_name(&base, items.iter().map(|i| i.name().to_string()));
                    items.push(Item::Folder(Folder {
                        name,
                        ..Default::default()
                    }));
                }
                t.save_collection(&c, cx);
            }
            SideAction::Rename(c, id, name) => t.rename = Some((format!("{c}/{id}"), name)),
            SideAction::Cookies => cx.open(
                "api",
                Some(hs_core::tool::OpenRequest::File {
                    uri: crate::COOKIES_URI.to_string(),
                    line: None,
                }),
            ),
            SideAction::Mock(c) => {
                use crate::mock_tab::MockSource;
                let source = c.map_or(MockSource::None, MockSource::Collection);
                cx.open(
                    "api",
                    Some(hs_core::tool::OpenRequest::File {
                        uri: source.uri(),
                        line: None,
                    }),
                );
            }
            SideAction::Run(c, folder) => cx.open(
                "api",
                Some(hs_core::tool::OpenRequest::File {
                    uri: crate::run_uri(&c, folder.as_deref()),
                    line: None,
                }),
            ),
            SideAction::ManageCollection(c) => cx.open(
                "api",
                Some(hs_core::tool::OpenRequest::File {
                    uri: format!("api://manage/{c}"),
                    line: None,
                }),
            ),
            SideAction::OpenLibrary(id) => cx.open(
                "api",
                Some(hs_core::tool::OpenRequest::File {
                    uri: format!("api://library/{id}"),
                    line: None,
                }),
            ),
            SideAction::NewLibrary => {
                let taken: Vec<String> = t.libraries.iter().map(|l| l.name.clone()).collect();
                let lib = crate::model::PackageLibrary {
                    name: crate::model::free_name(&s.t("api-new-library-name"), &taken),
                    ..Default::default()
                };
                let id = lib.id.clone();
                t.libraries.push(lib);
                t.save_library(&id, cx);
                cx.open(
                    "api",
                    Some(hs_core::tool::OpenRequest::File {
                        uri: format!("api://library/{id}"),
                        line: None,
                    }),
                );
            }
            SideAction::DeleteLibrary(id) => t.confirm_delete_library = Some(id),
            SideAction::MoveItem {
                from_collection,
                from_folder,
                from,
                to_collection,
                to_folder,
                to,
            } => t.move_item(
                &from_collection,
                from_folder.as_deref(),
                from,
                &to_collection,
                to_folder.as_deref(),
                to,
                cx,
            ),
            // Deleting a collection removes its file; deleting a folder
            // takes every request inside it. Both wait for a confirmation.
            SideAction::Delete(c, item) => t.confirm_delete = Some((c, item)),
            SideAction::Duplicate(c, id) => {
                // A request or a folder: a folder brings everything inside
                // it, with new ids throughout so the copies are their own
                // requests. Owner's requirement, 2026-10-17.
                let found = t.collections.iter().find(|x| x.id == c).and_then(|col| {
                    let parent = parent_folder(col, &id);
                    col.items(parent.as_deref())
                        .and_then(|items| items.iter().find(|i| i.id() == id))
                        .map(|item| (crate::model::deep_copy(item), parent))
                });
                if let Some((mut copy, folder)) = found {
                    if let Some(col) = t.collections.iter_mut().find(|x| x.id == c)
                        && let Some(items) = col.items_mut(folder.as_deref())
                    {
                        // Numbered against what is already beside it, so
                        // two duplicates never land on the same name.
                        let taken: Vec<String> =
                            items.iter().map(|i| i.name().to_string()).collect();
                        let free = crate::model::next_copy_name(copy.name(), &taken);
                        copy.set_name(&free);
                        items.push(copy);
                    }
                    t.save_collection(&c, cx);
                }
            }
            SideAction::DuplicateCollection(c) => {
                if let Some(src) = t.collections.iter().find(|x| x.id == c).cloned() {
                    let mut copy = src.clone();
                    copy.id = hs_core::new_id();
                    copy.items = src.items.iter().map(crate::model::deep_copy).collect();
                    let taken: Vec<String> = t.collections.iter().map(|x| x.name.clone()).collect();
                    copy.name = crate::model::next_copy_name(&src.name, &taken);
                    // At the end of the list, where a new collection goes.
                    copy.order = t.collections.len() as i32;
                    let id = copy.id.clone();
                    t.collections.push(copy);
                    t.save_collection(&id, cx);
                }
            }
            SideAction::Export(c) => t.export_postman(&c),
            SideAction::ExportOpenApi(c, folder) => t.export_openapi(&c, folder.as_deref()),
            SideAction::Import => {
                t.file_ask.ask(crate::ApiAsk::Import, || {
                    hs_core::file_dialog::Dialog::new()
                        .add_filter("Collections", &["json", "yaml", "yml", "bru"])
                        .pick_file()
                });
            }
            SideAction::NewCollection => t.new_collection = Some(String::new()),
            SideAction::LoadHistory(i) => {
                if let Some(h) = t.history.get(i).cloned() {
                    t.new_request();
                    let kind = h.request.body.kind;
                    let text = h.request.body.text.clone();
                    t.request = h.request;
                    t.request.id = hs_core::new_id();
                    t.body_view.set_text_pretty(&text, kind);
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)] // one level of the tree, one argument each.
fn items_ui(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &hs_core::Services,
    collection: &str,
    folder: Option<&str>,
    items: &[Item],
    filter: &str,
    selected: Option<&str>,
    actions: &mut Vec<SideAction>,
) {
    // Each level reorders among its own siblings: a request never leaves
    // its folder by being dragged, which is the move people actually mean.
    // Each level names itself, so a row dropped in another level says
    // where it came from and the tool can move it across — out of a
    // folder, into one, or between siblings. Owner's requirement,
    // 2026-10-17.
    let scope = scope_of(collection, folder);
    let mut reorder = hs_ui::reorder::Reorder::scoped(
        (
            "api-items",
            collection.to_string(),
            folder.unwrap_or("").to_string(),
        ),
        scope,
    );
    for (index, it) in items.iter().enumerate() {
        match it {
            Item::Folder(f) => {
                let matches = filter.is_empty() || f.name.to_lowercase().contains(filter);
                let has_match = !filter.is_empty()
                    && f.items
                        .iter()
                        .any(|i| i.name().to_lowercase().contains(filter));
                if !matches && !has_match && !filter.is_empty() {
                    // Still descend: a nested request may match.
                }
                // As the collection row: the header's height before the
                // row opens, the usual height back for the body (owner,
                // 2026-11-07).
                let row_h = ui.text_style_height(&egui::TextStyle::Body)
                    + 2.0 * ui.spacing().button_padding.y;
                let r = reorder.group_row(ui, index, row_h, |ui| {
                    let saved_h = ui.spacing().interact_size.y;
                    ui.spacing_mut().interact_size.y = row_h;
                    let r = ui
                        .horizontal(|ui| {
                            ui.add(
                                egui::Image::new(hs_ui::fileicons::for_folder(&f.name))
                                    .fit_to_exact_size(egui::vec2(16.0, 16.0)),
                            );
                            egui::CollapsingHeader::new(&f.name)
                                .id_salt(("api-folder", &f.id))
                                .default_open(!filter.is_empty())
                                .show(ui, |ui| {
                                    ui.spacing_mut().interact_size.y = saved_h;
                                    items_ui(
                                        ui,
                                        theme,
                                        s,
                                        collection,
                                        Some(&f.id),
                                        &f.items,
                                        filter,
                                        selected,
                                        actions,
                                    );
                                })
                        })
                        .inner;
                    ui.spacing_mut().interact_size.y = saved_h;
                    r
                });
                // A folder is a drop target in its own right. Between-rows
                // drops can only reach a folder that is open and not empty,
                // which is why dragging "into a folder" looked broken: a
                // collapsed or empty one had no rows to aim between.
                // Owner's report, 2026-10-17.
                // Any level of any collection may send a row here; only
                // this folder's own rows have nowhere to go.
                // Owner's report, 2026-10-18.
                let inside = scope_of(collection, Some(&f.id));
                let from_elsewhere =
                    hs_ui::reorder::dragged_scope(ui.ctx()).is_some_and(|src| src != inside);
                if from_elsewhere {
                    let rect = r.header_response.rect;
                    if ui
                        .input(|i| i.pointer.interact_pos())
                        .is_some_and(|p| rect.contains(p))
                    {
                        // One indicator, not two: this drop has no place
                        // in the list the pointer happens to be over.
                        reorder.suppress_target();
                    }
                    if let Some(d) = hs_ui::reorder::drop_onto(ui, rect, theme.accent) {
                        let (c, from_folder) = from_scope(&d.scope);
                        actions.push(SideAction::MoveItem {
                            from_collection: c,
                            from_folder,
                            from: d.index,
                            to_collection: collection.to_string(),
                            to_folder: Some(f.id.clone()),
                            // Past the end: the handler clamps, so the row
                            // lands at the bottom of the folder it joined.
                            to: usize::MAX,
                        });
                    }
                }
                r.header_response.context_menu(|ui| {
                    if ui
                        .button(format!("{} {}", ph::PLUS, s.t("api-new-request")))
                        .clicked()
                    {
                        actions.push(SideAction::NewRequest(
                            collection.into(),
                            Some(f.id.clone()),
                        ));
                        ui.close();
                    }
                    if ui
                        .button(format!("{} {}", ph::FOLDER_PLUS, s.t("api-new-folder")))
                        .clicked()
                    {
                        actions.push(SideAction::NewFolder(collection.into(), Some(f.id.clone())));
                        ui.close();
                    }
                    if ui
                        .button(format!("{} {}", ph::PLAY, s.t("api-run-menu")))
                        .clicked()
                    {
                        actions.push(SideAction::Run(collection.into(), Some(f.id.clone())));
                        ui.close();
                    }
                    if ui
                        .button(format!("{} {}", ph::EXPORT, s.t("api-export-openapi")))
                        .clicked()
                    {
                        actions.push(SideAction::ExportOpenApi(
                            collection.into(),
                            Some(f.id.clone()),
                        ));
                        ui.close();
                    }
                    if ui
                        .button(format!("{} {}", ph::PENCIL_SIMPLE, s.t("api-rename")))
                        .clicked()
                    {
                        actions.push(SideAction::Rename(
                            collection.into(),
                            f.id.clone(),
                            f.name.clone(),
                        ));
                        ui.close();
                    }
                    if ui
                        .button(format!("{} {}", ph::COPY_SIMPLE, s.t("api-duplicate")))
                        .clicked()
                    {
                        actions.push(SideAction::Duplicate(collection.into(), f.id.clone()));
                        ui.close();
                    }
                    ui.separator();
                    if ui
                        .button(format!("{} {}", ph::TRASH, s.t("api-delete-folder")))
                        .clicked()
                    {
                        actions.push(SideAction::Delete(collection.into(), Some(f.id.clone())));
                        ui.close();
                    }
                });
            }
            Item::Request(r) => {
                if !filter.is_empty()
                    && !r.name.to_lowercase().contains(filter)
                    && !r.url.to_lowercase().contains(filter)
                {
                    continue;
                }
                let is_sel = selected == Some(r.id.as_str());
                let (rect, resp) = reorder.row(ui, index, |ui| {
                    ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), 26.0),
                        egui::Sense::click(),
                    )
                });
                if is_sel || resp.hovered() {
                    ui.painter().rect_filled(
                        rect,
                        egui::CornerRadius::same(4),
                        if is_sel {
                            theme.accent.linear_multiply(0.30)
                        } else {
                            theme.surface_hover
                        },
                    );
                }
                ui.painter().text(
                    egui::pos2(rect.left() + 8.0, rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    &r.method,
                    egui::FontId::monospace(10.5),
                    method_colour(theme, &r.method),
                );
                ui.painter().text(
                    egui::pos2(rect.left() + 64.0, rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    &r.name,
                    egui::FontId::proportional(13.0),
                    theme.text,
                );
                resp.widget_info(|| {
                    egui::WidgetInfo::labeled(
                        egui::WidgetType::Button,
                        true,
                        format!("{} {}", r.method, r.name),
                    )
                });
                if resp.clicked() {
                    actions.push(SideAction::Open(collection.into(), r.id.clone()));
                }
                resp.context_menu(|ui| {
                    if ui
                        .button(format!("{} {}", ph::PENCIL_SIMPLE, s.t("api-rename")))
                        .clicked()
                    {
                        actions.push(SideAction::Rename(
                            collection.into(),
                            r.id.clone(),
                            r.name.clone(),
                        ));
                        ui.close();
                    }
                    if ui
                        .button(format!("{} {}", ph::COPY_SIMPLE, s.t("api-duplicate")))
                        .clicked()
                    {
                        actions.push(SideAction::Duplicate(collection.into(), r.id.clone()));
                        ui.close();
                    }
                    ui.separator();
                    if ui
                        .button(format!("{} {}", ph::TRASH, s.t("api-delete-request")))
                        .clicked()
                    {
                        actions.push(SideAction::Delete(collection.into(), Some(r.id.clone())));
                        ui.close();
                    }
                });
            }
        }
    }
    if let Some(mv) = reorder.finish_move(ui, theme.accent) {
        use hs_ui::reorder::Move;
        let (from_collection, from_folder, from) = match &mv {
            Move::Within { from, .. } => {
                (collection.to_string(), folder.map(str::to_string), *from)
            }
            Move::From { scope, from, .. } => {
                let (c, f) = from_scope(scope);
                (c, f, *from)
            }
        };
        let to = match mv {
            Move::Within { to, .. } | Move::From { to, .. } => to,
        };
        actions.push(SideAction::MoveItem {
            from_collection,
            from_folder,
            from,
            to_collection: collection.to_string(),
            to_folder: folder.map(str::to_string),
            to,
        });
    }
}

/// Every request id an item holds, itself included: a folder that moves to
/// another collection takes its requests with it, and the open tab has to
/// follow whichever of them it is showing.
fn request_ids(item: &Item) -> Vec<String> {
    match item {
        Item::Request(r) => vec![r.id.clone()],
        Item::Folder(f) => f.items.iter().flat_map(request_ids).collect(),
    }
}

/// How one level of the tree names itself in a drag payload. The unit
/// separator cannot appear in an id, so the two halves always split back
/// out cleanly.
/// The request's name, edited in place. The rename reaches the collection
/// the moment the field loses focus or Enter is pressed, so the list and
/// the tab follow without a separate Save; a name already used beside it
/// is numbered, the way a copy or a dragged-in row is.
fn name_row(t: &mut ApiTool, ui: &mut egui::Ui, cx: &mut ToolContext, theme: &Theme) {
    let s = cx.services;
    hs_ui::form::centred_row(ui, |ui| {
        ui.label(
            egui::RichText::new(s.t("api-request-name"))
                .size(11.0)
                .color(theme.text_muted),
        );
        let r = ui.add(
            hs_ui::form::line_edit(&mut t.request.name)
                .hint_text(s.t("api-request-name-hint"))
                .desired_width(f32::INFINITY),
        );
        // Enter counts only while this field has the focus: a tab-wide
        // Enter check wrote the collection file on every newline typed in
        // the body editor.
        let done =
            r.lost_focus() || (r.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
        if !(r.changed() || done) {
            return;
        }
        if !done {
            // Still typing: the tab title follows live, the file waits.
            return;
        }
        let Some((collection, id)) = t.state_collection().zip(t.state_request_id()) else {
            // An unsaved draft has no row to rename; the name travels with
            // it when it is saved.
            return;
        };
        let typed = t.request.name.trim().to_string();
        if typed.is_empty() {
            // Blank is not a name. Put back whatever the file still says.
            if let Some(saved) = t.saved.as_ref().map(|r| r.name.clone()) {
                t.request.name = saved;
            }
            return;
        }
        let taken: Vec<String> = t
            .sibling_names_excluding(&collection, &id)
            .into_iter()
            .collect();
        let free = crate::model::free_name(&typed, &taken);
        t.request.name = free.clone();
        if let Some(col) = t.collections.iter_mut().find(|c| c.id == collection)
            && let Some(req) = col.find_mut(&id)
        {
            req.name = free;
        }
        t.save_collection(&collection, cx);
        if let Some(saved) = t.saved.as_mut() {
            saved.name = t.request.name.clone();
        }
    });
}

/// The toast a delete leaves, with Undo (FEAT-0262).
fn told_deleted(cx: &mut ToolContext, name: &str, token: &str) {
    cx.toast_undo(
        cx.services.i18n.t_args("api-deleted", &[("name", name)]),
        "api",
        format!("api.undo:{token}"),
    );
}

/// Undo on a delete's toast: the request or folder goes back to its
/// row, a collection back to its file. Run by whichever API tab is at
/// hand; its collections are read again first, so what it writes is
/// what is on disk plus the item.
pub(crate) fn undo_delete(t: &mut ApiTool, token: &str, cx: &mut ToolContext) {
    let Some(held) = crate::undo::take(token) else {
        return;
    };
    let dir = t.collections_dir();
    Collection::forget_kept(&dir);
    t.collections = Collection::load_all(&dir);
    let (collection, name, placed) = match held {
        crate::undo::Held::Item {
            collection,
            parent,
            index,
            item,
        } => {
            let name = item.name().to_string();
            let placed = t
                .collections
                .iter_mut()
                .find(|c| c.id == collection)
                .is_some_and(|c| {
                    // A folder deleted since: the collection's root.
                    let parent = parent.filter(|p| c.items_mut(Some(p)).is_some());
                    c.insert_at(parent.as_deref(), index, item)
                });
            (collection, name, placed)
        }
        crate::undo::Held::Collection(c) => {
            let (id, name) = (c.id.clone(), c.name.clone());
            let fresh = !t.collections.iter().any(|x| x.id == id);
            if fresh {
                t.collections.push(c);
            }
            (id, name, fresh)
        }
    };
    if placed && t.save_collection(&collection, cx) {
        Collection::forget_kept(&dir);
        t.collections = Collection::load_all(&dir);
        cx.toast(
            ToastLevel::Success,
            cx.services.i18n.t_args("api-restored", &[("name", &name)]),
        );
    } else {
        cx.toast(
            ToastLevel::Warning,
            cx.services
                .i18n
                .t_args("api-restore-gone", &[("name", &name)]),
        );
    }
}

/// Keep `held` for its Undo, and when that is over delete the secrets
/// it leaves behind (BUG-0231), off the UI thread.
fn hold(t: &ApiTool, cx: &ToolContext, held: crate::undo::Held) {
    let home = crate::undo::Home {
        dir: t.collections_dir(),
        vault: cx.services.secrets.clone(),
    };
    crate::undo::hold(held, home);
    let runtime = cx.services.runtime.clone();
    cx.services.runtime.spawn(async move {
        tokio::time::sleep(crate::undo::HELD_FOR + std::time::Duration::from_secs(1)).await;
        let _ = runtime.spawn_blocking(crate::undo::settle).await;
    });
}

/// The confirmed Delete: a request or folder (`Some(id)`) or the whole
/// collection (`None`).
fn delete_now(t: &mut ApiTool, c: &str, item: Option<&str>, cx: &mut ToolContext) {
    match item {
        Some(id) => {
            let removed = t
                .collections
                .iter_mut()
                .find(|x| x.id == c)
                .and_then(|col| col.remove_at(id));
            let gone = removed
                .as_ref()
                .map(|(_, _, it)| it.request_ids())
                .unwrap_or_default();
            // Only what was written as deleted is offered back.
            if t.save_collection(c, cx)
                && let Some((parent, index, item)) = removed
            {
                told_deleted(cx, item.name(), id);
                hold(
                    t,
                    cx,
                    crate::undo::Held::Item {
                        collection: c.to_string(),
                        parent,
                        index,
                        item,
                    },
                );
            }
            // The tabs of the request, or of every request in the folder,
            // go with it (BUG-0139).
            for r in gone {
                cx.actions.push(Action::CloseTabsShowing {
                    item: crate::request_item(c, &r),
                });
            }
            // The open request may have been the item itself or anything
            // inside a deleted folder: either way its row is gone, and the
            // next Ctrl+S must not say "Saved".
            let open_gone = t.state_request_id().is_some_and(|open| {
                open == id
                    || t.collections
                        .iter()
                        .find(|x| x.id == c)
                        .is_some_and(|col| col.find(&open).is_none())
            });
            if open_gone {
                t.new_request();
            }
        }
        None => {
            let removed = std::fs::remove_file(Collection::path(&t.collections_dir(), c)).is_ok();
            Collection::forget_kept(&t.collections_dir());
            if removed && let Some(col) = t.collections.iter().find(|x| x.id == c) {
                told_deleted(cx, &col.name, c);
                let held = crate::undo::Held::Collection(col.clone());
                hold(t, cx, held);
            }
            t.collections.retain(|x| x.id != c);
            if t.state_collection().as_deref() == Some(c) {
                t.new_request();
            }
            // A deleted collection has no file left to save, so the other
            // tabs have to be told separately.
            t.announce(cx);
            // Its Manage tab and its requests' tabs go with it (BUG-0139).
            cx.actions.push(Action::CloseTabsShowing {
                item: crate::collection_item(c),
            });
        }
    }
}

/// Which folder of `col` holds `id` (`None` = the collection's root).
fn parent_folder(col: &Collection, id: &str) -> Option<String> {
    col.parent_folder_of(id).flatten()
}

fn scope_of(collection: &str, folder: Option<&str>) -> String {
    format!("{collection}\u{1}{}", folder.unwrap_or(""))
}

fn from_scope(scope: &str) -> (String, Option<String>) {
    match scope.split_once('\u{1}') {
        Some((c, "")) => (c.to_string(), None),
        Some((c, f)) => (c.to_string(), Some(f.to_string())),
        None => (scope.to_string(), None),
    }
}

pub(crate) fn status_colour(theme: &Theme, status: u16) -> egui::Color32 {
    match status {
        200..=299 => theme.success,
        300..=399 => theme.secondary,
        400..=499 => theme.warning,
        500..=599 => theme.error,
        _ => theme.text_muted,
    }
}

// ---------------------------------------------------------------------------
// Main area

/// The API client's home tab: whose workspace this is, what it holds, and
/// what to do next. With no collections yet it is only the last of those,
/// because a summary of nothing is not worth reading.
/// Owner's requirement, 2026-10-17.
pub fn home(t: &mut ApiTool, ui: &mut egui::Ui, cx: &mut ToolContext, theme: &Theme) {
    let s = cx.services;
    let requests: usize = t.collections.iter().map(|c| count_requests(&c.items)).sum();
    let folders: usize = t.collections.iter().map(|c| count_folders(&c.items)).sum();
    let tabs = s.open_tabs.of("api");
    let empty = t.collections.is_empty();
    // A collection's cell says how much is in it, which is what decides
    // whether it is the one being looked for.
    let saved: Vec<hs_ui::dashboard::Entry> = t
        .collections
        .iter()
        .map(|c| hs_ui::dashboard::Entry {
            id: c.id.clone(),
            name: c.name.clone(),
            detail: s.i18n.t_args(
                "api-dash-collection-detail",
                &[
                    ("folders", &count_folders(&c.items).to_string()),
                    ("requests", &count_requests(&c.items).to_string()),
                ],
            ),
            icon: ph::FOLDER.to_string(),
            // The coloured Material folder the sidebar gives a collection
            // (CR-0049); the glyph stays as the fallback.
            image: hs_ui::fileicons::by_name("folder-api")
                .and_then(|src| src.uri().map(|u| u.to_string())),
            tint: None,
        })
        .collect();
    let labels = hs_ui::dashboard::DashboardLabels {
        open_heading: &s.t("dash-open"),
        nothing_open: &s.t("dash-nothing-open"),
        no_preview: &s.t("dash-no-preview"),
    };
    let page = hs_ui::dashboard::Page {
        icon: crate::DESCRIPTOR.icon,
        title: &s.t("tool-api"),
        subtitle: &s.t("api-dashboard-sub"),
        saved: &s.t("dash-saved-collections"),
        empty: &s.t("api-home-empty-hint"),
        start_here: Some(&s.t("dash-start-here")),
        salt: "api-home",
        tabs: &tabs,
        labels: &labels,
        extra: None,
        entry_menu: None,
    };
    let pick = hs_ui::dashboard::saved_dashboard(
        ui,
        theme,
        &page,
        &[
            hs_ui::dashboard::Stat {
                icon: ph::FOLDER,
                value: &t.collections.len().to_string(),
                label: &s.t("dash-collections"),
                picture: None,
            },
            hs_ui::dashboard::Stat {
                icon: ph::FOLDERS,
                value: &folders.to_string(),
                label: &s.t("api-folders"),
                picture: None,
            },
            hs_ui::dashboard::Stat {
                icon: ph::PAPER_PLANE_TILT,
                value: &requests.to_string(),
                label: &s.t("dash-requests"),
                picture: None,
            },
            hs_ui::dashboard::Stat {
                icon: ph::COLUMNS,
                value: &tabs.len().to_string(),
                label: &s.t("dash-open-tabs"),
                picture: None,
            },
        ],
        &[
            format!("{} {}", ph::FOLDER_PLUS, s.t("api-new-collection")),
            format!("{} {}", ph::PLUS, s.t("api-new-request")),
            format!("{} {}", ph::DOWNLOAD_SIMPLE, s.t("api-import")),
        ],
        &saved,
    );
    match pick {
        Some(hs_ui::dashboard::Pick::Action(0)) => {
            apply_side_actions(t, vec![SideAction::NewCollection], cx);
        }
        // New Request needs somewhere to put it, which an empty
        // workspace has not got yet.
        Some(hs_ui::dashboard::Pick::Action(1)) => {
            if !empty && let Some((c, folder)) = t.home_for_new_request() {
                apply_side_actions(t, vec![SideAction::NewRequest(c, folder)], cx);
            }
        }
        Some(hs_ui::dashboard::Pick::Action(_)) => {
            apply_side_actions(t, vec![SideAction::Import], cx);
        }
        // A collection opens its management page, which is where its
        // name, variables, auth and scripts live (owner's requirement,
        // 2026-10-29).
        Some(hs_ui::dashboard::Pick::Open(id)) => {
            apply_side_actions(t, vec![SideAction::ManageCollection(id)], cx);
        }
        // No second grid on this dashboard (CR-0056).
        Some(hs_ui::dashboard::Pick::OpenExtra(_)) => {}
        Some(hs_ui::dashboard::Pick::Menu(_)) => {}
        Some(hs_ui::dashboard::Pick::Focus(tab_id)) => {
            cx.actions.push(hs_core::tool::Action::FocusTab { tab_id });
        }
        None => {}
    }
    // The dashboard has its own New Collection button and the sidebar's
    // folder-plus works here too, so the dialog has to be drawn on this tab.
    // `Tool::ui` returns right after `home`, and the request view is the only
    // other caller of `dialogs`, which left the button looking dead.
    dialogs(t, ui, cx, theme);
}

/// How many requests a tree holds, at any depth.
fn count_requests(items: &[Item]) -> usize {
    items
        .iter()
        .map(|i| match i {
            Item::Request(_) => 1,
            Item::Folder(f) => count_requests(&f.items),
        })
        .sum()
}

/// How many folders a tree holds, at any depth.
fn count_folders(items: &[Item]) -> usize {
    items
        .iter()
        .map(|i| match i {
            Item::Request(_) => 0,
            Item::Folder(f) => 1 + count_folders(&f.items),
        })
        .sum()
}

pub fn main(t: &mut ApiTool, ui: &mut egui::Ui, cx: &mut ToolContext, theme: &Theme) {
    let s = cx.services;
    dialogs(t, ui, cx, theme);
    if let Some(text) = t.copy_pending.take() {
        ui.ctx().copy_text(text);
    }
    if let Some((level, text)) = t.copy_pending_toast.take() {
        cx.toast(level, text);
    }
    // URL row.
    let vars: Vec<(String, String)> = {
        let mut v = s.environments.read().available_vars(None);
        v.extend(
            t.globals
                .values
                .iter()
                .filter(|g| g.enabled)
                .map(|g| (g.key.clone(), g.value.clone())),
        );
        v
    };
    let mut send = false;
    let mut save = false;
    // The request's name, above the action bar and editable in place. It
    // used to be reachable only through the list's Rename dialog, which is
    // a long way to go for the one piece of text that names the tab, the
    // row in the list and the thing being sent. Owner's requirement,
    // 2026-10-17.
    name_row(t, ui, cx, theme);
    ui.add_space(4.0);
    form::centred_row_wrapped(ui, |ui| {
        // The picker is sized to the URL field beside it: a ComboBox is
        // shorter than a text field by default, and the two frames then
        // sit at different heights however the row is aligned. Owner's
        // report, 2026-10-17.
        form::field_row(ui, |ui| {
            egui::ComboBox::from_id_salt("api-method")
                .width(96.0)
                .height(260.0)
                .selected_text(
                    egui::RichText::new(&t.request.method)
                        .strong()
                        .color(method_colour(theme, &t.request.method)),
                )
                .show_ui(ui, |ui| {
                    for m in METHODS.into_iter().chain([WS, GRPC]) {
                        if hs_ui::form::selectable_label(ui, t.request.method == m, m).clicked()
                            && t.request.method != m
                        {
                            let own = |m: &str| m == WS || m == GRPC;
                            if own(&t.request.method) || own(m) {
                                let http = plain_scheme(&t.request.url);
                                t.request.url = match m {
                                    WS => crate::ws::with_scheme(&http, true),
                                    GRPC => crate::grpc::with_scheme(&http, true),
                                    _ => http,
                                };
                                t.ws = Default::default();
                            }
                            t.request.method = m.into();
                        }
                    }
                });
        });
        // Room for the buttons after it, and for a spinner while one turns.
        let connecting = t.ws.is_live() && !t.ws.is_open();
        let busy = connecting || t.ws.is_calling() || t.pending.is_some();
        let after = if busy { 410.0 } else { 330.0 };
        let w = (ui.available_width() - after).max(200.0);
        let out = hs_ui::varfield::var_field_width(
            ui,
            theme,
            "api-url",
            &mut t.request.url,
            &s.t("api-url-hint"),
            &vars,
            w,
        );
        hs_ui::varpeek::var_peek(ui, theme, s, "api-url-peek", &t.request.url);
        // A typed scheme says which of the two the request is.
        if out.response.changed() {
            let url = t.request.url.trim_start();
            if crate::ws::is_ws(url) {
                t.request.method = WS.into();
            } else if crate::grpc::is_grpc(url) {
                t.request.method = GRPC.into();
            } else if matches!(t.request.method.as_str(), WS | GRPC)
                && (url.starts_with("http://") || url.starts_with("https://"))
            {
                t.request.method = "GET".into();
                t.ws = Default::default();
            }
        }
        if let Some((k, v)) = out.add_var
            && let Err(e) = s.environments.write().set_var(None, &k, &v)
        {
            cx.toast(ToastLevel::Error, e.to_string());
        }
        if out.response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            send = true;
        }
        if t.ws.is_live() {
            if !t.ws.is_open() {
                ui.spinner();
            }
            if ui
                .button(format!("{} {}", ph::PLUGS, s.t("api-ws-disconnect")))
                .clicked()
            {
                t.ws.disconnect();
            }
        } else if t.request.method == WS {
            if form::primary_button(
                ui,
                theme,
                &format!("{} {}", ph::PLUGS_CONNECTED, s.t("api-ws-connect")),
            )
            .clicked()
            {
                send = true;
            }
        } else if t.ws.is_calling() {
            ui.spinner();
            if ui
                .button(format!("{} {}", ph::X, s.t("api-cancel")))
                .clicked()
            {
                t.ws.disconnect();
            }
        } else if t.ws.is_following() {
            if ui
                .button(format!("{} {}", ph::STOP, s.t("api-sse-stop")))
                .clicked()
            {
                t.ws.disconnect();
            }
        } else if t.pending.is_some() {
            ui.spinner();
            if ui
                .button(format!("{} {}", ph::X, s.t("api-cancel")))
                .clicked()
            {
                t.cancel();
            }
        } else if form::primary_button(
            ui,
            theme,
            &format!("{} {}", ph::PAPER_PLANE_RIGHT, s.t("api-send")),
        )
        .clicked()
        {
            send = true;
        }
        let dirty = t.is_dirty();
        if ui
            .button(format!(
                "{} {}{}",
                ph::FLOPPY_DISK,
                s.t("save"),
                if dirty { " •" } else { "" }
            ))
            .clicked()
        {
            save = true;
        }
        ui.menu_button(format!("{} {}", ph::DOTS_THREE, s.t("api-more")), |ui| {
            if ui
                .button(format!("{} {}", ph::COPY, s.t("api-copy-curl")))
                .clicked()
            {
                cx.actions.push(hs_core::tool::Action::RunCommand {
                    id: "api.copy_curl".into(),
                });
                ui.close();
            }
            ui.menu_button(format!("{} {}", ph::CODE, s.t("api-copy-code")), |ui| {
                ui.spacing_mut().item_spacing.y = form::MENU_ROW_GAP;
                for lang in crate::codegen::Lang::ALL {
                    let mark = form::Mark::image(egui::Image::new(hs_ui::fileicons::for_file(
                        lang.file(),
                    )));
                    if ui.button((mark.atom(), lang.name())).clicked() {
                        cx.actions.push(hs_core::tool::Action::RunCommand {
                            id: lang.command().into(),
                        });
                        ui.close();
                    }
                }
            });
            if ui
                .button(format!(
                    "{} {}",
                    ph::DOWNLOAD_SIMPLE,
                    s.t("api-import-curl")
                ))
                .clicked()
            {
                t.curl_import = Some(String::new());
                ui.close();
            }
            if ui
                .button(format!("{} {}", ph::FLOPPY_DISK_BACK, s.t("api-save-as")))
                .clicked()
            {
                if t.collections.is_empty() {
                    t.new_collection = Some(String::new());
                } else {
                    t.save_to = Some(SaveTo {
                        collection: t.collections[0].id.clone(),
                        folder: None,
                        name: t.request.name.clone(),
                    });
                }
                ui.close();
            }
        });
    });
    ui.add_space(4.0);
    // Request editor above, response below (resizable).
    let total = ui.available_height();
    let resp_h = (total * 0.45).max(120.0);
    egui::Panel::bottom(ui.id().with("api-response"))
        .resizable(true)
        .default_size(resp_h)
        .size_range(80.0..=(total - 120.0).max(80.0))
        .show(ui, |ui| {
            if matches!(t.request.method.as_str(), WS | GRPC) || t.ws.has_events() {
                crate::ws_tab::conversation(t, ui, s, theme);
            } else {
                response_panel(t, ui, s, theme);
            }
        });
    request_editor(t, ui, cx, theme);
    if send {
        t.request_send(cx);
    }
    if save {
        t.save(cx);
    }
}

/// The Params tab's number.
const PARAMS_TAB: usize = 0;
/// The Body tab's number, which a WebSocket's and a gRPC request's Message
/// tab takes.
const MESSAGE_TAB: usize = 2;
/// The Scripts tab's.
const SCRIPTS_TAB: usize = 4;
/// The Assertions tab's number among the request editor's tabs.
const ASSERTIONS_TAB: usize = 6;
/// The Settings tab's.
const SETTINGS_TAB: usize = 7;

/// The Examples tab's.
pub(crate) const EXAMPLES_TAB: usize = 8;

/// The request's saved examples (FEAT-0225): their table, and under it the
/// headers and the body of the open one.
fn examples_tab(t: &mut ApiTool, ui: &mut egui::Ui, s: &Services, theme: &Theme) {
    use crate::model::Example;
    use hs_ui::table::{EditColumn, edit_table};

    form::hint(ui, theme, &s.t("api-example-hint"));
    ui.add_space(form::ROW_GAP);
    let (h_name, h_status, h_size) = (
        s.t("api-example-col-name"),
        s.t("api-example-col-status"),
        s.t("api-example-col-size"),
    );
    let columns = [
        EditColumn::new(&h_name, 240.0),
        EditColumn::new(&h_status, 90.0),
        EditColumn::new(&h_size, 90.0),
        EditColumn::new("", 0.0),
    ];
    let empty = s.t("api-example-empty");
    let (edit_tip, remove_tip) = (s.t("api-example-edit"), s.t("api-example-remove"));
    let mut open = t.example_open;
    let rows = &mut t.request.examples;
    let n = rows.len();
    let mut remove = None;
    edit_table(
        ui,
        theme,
        "api-examples",
        &columns,
        n,
        Some(&empty),
        |ui, i, col| {
            let e = &mut rows[i];
            match col {
                0 => {
                    let w = ui.available_width() - 6.0;
                    ui.add(form::line_edit(&mut e.name).desired_width(w));
                }
                1 => {
                    ui.add(hs_ui::scroll::Wheel(
                        egui::DragValue::new(&mut e.status).range(100..=599),
                    ));
                }
                2 => {
                    ui.label(human_size(e.body.len()));
                }
                _ => {
                    if form::icon_button(ui, theme, ph::PENCIL_SIMPLE, 14.0, open == i)
                        .tip(&edit_tip)
                        .clicked()
                    {
                        open = i;
                    }
                    if form::icon_button(ui, theme, ph::TRASH, 14.0, false)
                        .tip(&remove_tip)
                        .clicked()
                    {
                        remove = Some(i);
                    }
                }
            }
        },
    );
    if let Some(i) = remove {
        rows.remove(i);
        if open > i {
            open -= 1;
        }
    }
    ui.add_space(form::ROW_GAP);
    if form::button(ui, theme, ph::PLUS, &s.t("api-example-add")).clicked() {
        rows.push(Example {
            name: crate::unique_example_name(&s.t("api-example-new"), rows),
            ..Default::default()
        });
        open = rows.len() - 1;
    }
    if let Some(e) = rows.get_mut(open) {
        ui.add_space(form::PANE_GAP);
        ui.separator();
        ui.add_space(form::PANE_GAP);
        form::subsection(ui, theme, &e.name);
        ui.add_space(form::ROW_GAP);
        ui.push_id(("api-example", open), |ui| {
            kv_table(ui, theme, s, &mut e.headers, "example-headers");
            ui.add_space(form::ROW_GAP);
            ui.label(s.t("api-resp-body"));
            ui.add_space(form::ROW_GAP);
            let width = ui.available_width() - form::PANE_MARGIN;
            form::code_field_width(ui, &mut e.body, 8, width);
        });
    }
    t.example_open = open;
}

/// The request's Assertions table (§8): what to check, how, and against
/// what, run on the response with no script written.
fn assertions_tab(t: &mut ApiTool, ui: &mut egui::Ui, s: &Services, theme: &Theme) {
    use crate::assertions::{Assertion, Source};
    use hs_ui::table::{EditColumn, edit_table};

    form::hint(ui, theme, &s.t("api-assert-hint"));
    ui.add_space(form::ROW_GAP);
    let (h_on, h_source, h_target, h_op, h_expected) = (
        s.t("api-assert-col-on"),
        s.t("api-assert-col-source"),
        s.t("api-assert-col-target"),
        s.t("api-assert-col-op"),
        s.t("api-assert-col-expected"),
    );
    let columns = [
        EditColumn::new(&h_on, 60.0),
        EditColumn::new(&h_source, 170.0),
        EditColumn::new(&h_target, 200.0),
        EditColumn::new(&h_op, 170.0),
        EditColumn::new(&h_expected, 180.0),
        EditColumn::new("", 0.0),
    ];
    let empty = s.t("api-assert-empty");
    let remove_tip = s.t("api-assert-remove");
    let (header_hint, path_hint) = (s.t("api-assert-header-hint"), s.t("api-assert-path-hint"));
    let rows = &mut t.request.assertions;
    let n = rows.len();
    let mut remove = None;
    edit_table(
        ui,
        theme,
        "api-assertions",
        &columns,
        n,
        Some(&empty),
        |ui, i, col| {
            let w = ui.available_width() - 6.0;
            let a = &mut rows[i];
            match col {
                0 => {
                    ui.checkbox(&mut a.enabled, "");
                }
                1 => {
                    let was = a.source;
                    form::mark_combo(
                        ui,
                        egui::ComboBox::from_id_salt(("api-assert-source", i)).width(w),
                        source_mark(a.source),
                        s.t(a.source.label_key()),
                        |ui| {
                            for source in Source::ALL {
                                form::mark_selectable_value(
                                    ui,
                                    &mut a.source,
                                    source,
                                    source_mark(source),
                                    s.t(source.label_key()),
                                );
                            }
                        },
                    );
                    if a.source != was {
                        a.source_changed();
                    }
                }
                2 => {
                    let hint = match a.source {
                        Source::Header => header_hint.as_str(),
                        Source::JsonPath => path_hint.as_str(),
                        _ => "",
                    };
                    ui.add_enabled(
                        a.source.takes_target(),
                        form::line_edit(&mut a.target)
                            .hint_text(hint)
                            .desired_width(w),
                    );
                }
                3 => {
                    egui::ComboBox::from_id_salt(("api-assert-op", i))
                        .width(w)
                        .selected_text(s.t(a.op.label_key()))
                        .show_ui(ui, |ui| {
                            for op in a.source.ops() {
                                form::selectable_value(ui, &mut a.op, *op, s.t(op.label_key()));
                            }
                        });
                }
                4 => {
                    ui.add_enabled(
                        a.op.takes_expected(),
                        form::line_edit(&mut a.expected).desired_width(w),
                    );
                }
                _ => {
                    if form::icon_button(ui, theme, ph::TRASH, 14.0, false)
                        .tip(&remove_tip)
                        .clicked()
                    {
                        remove = Some(i);
                    }
                }
            }
        },
    );
    if let Some(i) = remove {
        rows.remove(i);
    }
    ui.add_space(form::ROW_GAP);
    if form::button(ui, theme, ph::PLUS, &s.t("api-assert-add")).clicked() {
        rows.push(Assertion::new());
    }
}

/// Each kind of thing an assertion looks at, in its own colour of the
/// shared palette, the same in the closed dropdown and its rows.
fn source_mark(source: crate::assertions::Source) -> form::Mark {
    use crate::assertions::Source;
    let (glyph, place) = match source {
        Source::Status => (ph::HASH, 0),
        Source::Header => (ph::LIST_BULLETS, 1),
        Source::JsonPath => (ph::BRACKETS_CURLY, 2),
        Source::Body => (ph::TEXT_ALIGN_LEFT, 3),
        Source::Time => (ph::TIMER, 4),
        Source::Size => (ph::RULER, 5),
    };
    form::Mark::glyph(glyph, Some(hs_ui::palette8::by_index(place)))
}

/// `url` with the HTTP scheme behind a WebSocket's or a gRPC one's.
fn plain_scheme(url: &str) -> String {
    crate::grpc::with_scheme(&crate::ws::with_scheme(url, false), false)
}

/// Whether a request of `method` has the tab: scripts, assertions and
/// examples are about an HTTP answer, and a gRPC call has no query.
fn has_tab(method: &str, tab: usize) -> bool {
    match tab {
        SCRIPTS_TAB | ASSERTIONS_TAB | EXAMPLES_TAB => method != WS && method != GRPC,
        PARAMS_TAB => method != GRPC,
        _ => true,
    }
}

fn request_editor(t: &mut ApiTool, ui: &mut egui::Ui, cx: &mut ToolContext, theme: &Theme) {
    let s = cx.services;
    let ws = t.request.method == WS;
    let grpc = t.request.method == GRPC;
    let counts = [
        t.request
            .params
            .iter()
            .filter(|p| p.enabled && !p.key.is_empty())
            .count(),
        t.request
            .headers
            .iter()
            .filter(|p| p.enabled && !p.key.is_empty())
            .count(),
        if ws {
            t.request.messages.len()
        } else {
            usize::from(t.request.body.kind != BodyKind::None)
        },
        usize::from(t.request.auth.kind != AuthKind::Inherit),
        usize::from(
            !t.request.pre_script.trim().is_empty() || !t.request.post_script.trim().is_empty(),
        ),
        usize::from(!t.request.docs.trim().is_empty()),
        t.request.assertions.iter().filter(|a| a.enabled).count(),
        usize::from(!t.request.settings.is_default()),
        t.request.examples.len(),
    ];
    let labels = [
        (ph::SLIDERS_HORIZONTAL, "api-tab-params"),
        if grpc {
            (ph::LIST_BULLETS, "api-grpc-metadata")
        } else {
            (ph::LIST_BULLETS, "api-tab-headers")
        },
        if ws || grpc {
            (ph::CHAT_TEXT, "api-tab-message")
        } else {
            (ph::BRACKETS_CURLY, "api-tab-body")
        },
        (ph::LOCK_KEY, "api-tab-auth"),
        (ph::CODE, "api-tab-scripts"),
        (ph::BOOK_OPEN, "api-tab-docs"),
        (ph::LIST_CHECKS, "api-tab-assertions"),
        (ph::GEAR, "api-tab-settings"),
        (ph::BOOKMARK_SIMPLE, "api-tab-examples"),
    ];
    let open = Some(t.req_tab())
        .filter(|i| has_tab(&t.request.method, *i))
        .unwrap_or(MESSAGE_TAB);
    hs_ui::toolbar::sub_strip(ui, |ui| {
        // Assertions sits beside Scripts; it is last in the lists because
        // the open tab is saved by its number, and Docs keeps its own.
        for i in [0, 1, 2, 3, 4, ASSERTIONS_TAB, EXAMPLES_TAB, 5, SETTINGS_TAB] {
            if !has_tab(&t.request.method, i) {
                continue;
            }
            let (icon, key) = &labels[i];
            let counted =
                matches!(i, 0 | 1 | ASSERTIONS_TAB | EXAMPLES_TAB) || (ws && i == MESSAGE_TAB);
            let text = if counts[i] > 0 && counted {
                format!("{} ({})", s.t(key), counts[i])
            } else if counts[i] > 0 {
                format!("{} •", s.t(key))
            } else {
                s.t(key)
            };
            if hs_ui::toolbar::tab(ui, theme, open == i, icon, &text).clicked() {
                t.set_req_tab(i);
            }
        }
    });
    ui.separator();
    egui::ScrollArea::vertical()
        .id_salt("api-request-body")
        .auto_shrink([false, false])
        .show(ui, |ui| match open {
            MESSAGE_TAB if ws => crate::ws_tab::composer(t, ui, cx, theme),
            MESSAGE_TAB if grpc => crate::grpc_tab::body(t, ui, s, theme),
            0 => kv_table(ui, theme, s, &mut t.request.params, "params"),
            1 => kv_table(ui, theme, s, &mut t.request.headers, "headers"),
            2 => body_tab(t, ui, s, theme),
            3 => auth_tab(t, ui, s, theme),
            4 => scripts_tab(t, ui, s, theme),
            ASSERTIONS_TAB => assertions_tab(t, ui, s, theme),
            EXAMPLES_TAB => examples_tab(t, ui, s, theme),
            SETTINGS_TAB => settings_tab(t, ui, s, theme),
            _ => {
                ui.add(
                    egui::TextEdit::multiline(&mut t.request.docs)
                        .hint_text(s.t("api-docs-hint"))
                        .desired_width(f32::INFINITY)
                        .desired_rows(10),
                );
            }
        });
}

/// The request's Settings tab: what this request sets for itself over
/// Settings → API Client. So far the proxy.
fn settings_tab(t: &mut ApiTool, ui: &mut egui::Ui, s: &Services, theme: &Theme) {
    use crate::model::ProxyChoice;
    let set = &mut t.request.settings;
    form::field_grid(ui, "api-request-settings", |ui| {
        form::label(ui, &s.t("api-req-proxy"));
        egui::ComboBox::from_id_salt("api-req-proxy")
            .width(form::FIELD_MIN_WIDTH)
            .selected_text(s.t(set.proxy.key()))
            .show_ui(ui, |ui| {
                for choice in ProxyChoice::ALL {
                    form::selectable_value(ui, &mut set.proxy, choice, s.t(choice.key()));
                }
            });
        ui.end_row();
        if set.proxy == ProxyChoice::Custom {
            form::label(ui, &s.t("api-req-proxy-url"));
            form::text_field(ui, &mut set.proxy_url, "http://127.0.0.1:3128");
            ui.end_row();
        }
        form::row_hint(
            ui,
            theme,
            &s.t(match set.proxy {
                ProxyChoice::Inherit => "api-req-proxy-inherit-hint",
                ProxyChoice::None => "api-req-proxy-none-hint",
                ProxyChoice::Custom => "api-req-proxy-custom-hint",
            }),
        );
        form::label(ui, &s.t("api-req-no-cookies"));
        ui.checkbox(&mut set.no_cookies, "");
        ui.end_row();
        form::row_hint(ui, theme, &s.t("api-req-no-cookies-hint"));
    });
}

fn body_tab(t: &mut ApiTool, ui: &mut egui::Ui, s: &Services, theme: &Theme) {
    ui.horizontal_wrapped(|ui| {
        for k in BodyKind::ALL {
            if form::selectable_label(ui, t.request.body.kind == k, k.label()).clicked()
                && t.request.body.kind != k
            {
                t.request.body.kind = k;
                // GraphQL is asked by POST; a GET carries no body.
                if k == BodyKind::GraphQl && t.request.method == "GET" {
                    t.request.method = "POST".into();
                }
                let text = t.body_view.text();
                // Switching to JSON or XML lays out what is there.
                t.body_view.set_text_pretty(&text, k);
            }
        }
        if !matches!(t.request.body.kind, BodyKind::None | BodyKind::Binary)
            && ui
                .small_button(format!("{} {}", ph::DOWNLOAD_SIMPLE, s.t("download")))
                .tip(s.t("api-body-download-tip"))
                .clicked()
        {
            let ext = match t.request.body.kind {
                BodyKind::Json => "json",
                BodyKind::Xml => "xml",
                BodyKind::GraphQl => "graphql",
                _ => "txt",
            };
            let name = format!("{}.{ext}", hs_core::download::safe_name(&t.request.name));
            let text = t.body_view.text();
            hs_core::download::save_bytes("api-body-download", &name, text.into_bytes());
        }
        match hs_core::download::saved("api-body-download") {
            Some(Ok(p)) => {
                t.copy_pending_toast = Some((
                    ToastLevel::Success,
                    s.i18n
                        .t_args("download-saved", &[("path", &p.display().to_string())]),
                ))
            }
            Some(Err(e)) => t.copy_pending_toast = Some((ToastLevel::Error, e)),
            None => {}
        }
        if matches!(t.request.body.kind, BodyKind::Json | BodyKind::Xml)
            && ui
                .small_button(format!("{} {}", ph::BRACKETS_CURLY, s.t("api-body-format")))
                .tip(s.t("api-body-format-tip"))
                .clicked()
        {
            let text = t.body_view.text();
            let kind = t.request.body.kind;
            let pretty = match kind {
                BodyKind::Xml => hs_core::fmt::pretty_xml(&text),
                _ => hs_core::fmt::pretty_json(&text),
            };
            match pretty {
                Some(p) => t.body_view.set_text(&p, kind),
                // Malformed, or already laid out: say so rather than
                // silently doing nothing.
                None => {
                    t.copy_pending_toast = Some((ToastLevel::Info, s.t("api-body-format-failed")));
                }
            }
        }
    });
    ui.add_space(4.0);
    match t.request.body.kind {
        BodyKind::None => {
            form::hint(ui, theme, &s.t("api-body-none"));
        }
        BodyKind::Json | BodyKind::Text | BodyKind::Xml => {
            let h = ui.available_height().max(160.0);
            ui.allocate_ui(egui::vec2(ui.available_width(), h), |ui| {
                t.body_view.show(ui, theme);
            });
            t.request.body.text = t.body_view.text();
        }
        BodyKind::GraphQl => crate::gql_tab::body(t, ui, s, theme),
        BodyKind::Form => kv_table(ui, theme, s, &mut t.request.body.form, "form"),
        BodyKind::Multipart => {
            kv_table(ui, theme, s, &mut t.request.body.form, "multipart");
            let add = ui
                .button(format!("{} {}", ph::FOLDER_OPEN, s.t("api-add-file-part")))
                .clicked();
            if let Some(p) = hs_core::file_dialog::one("api-add-file-part", add, || {
                hs_core::file_dialog::Dialog::new().pick_file()
            }) {
                t.request.body.form.push(Kv {
                    key: "file".into(),
                    value: p.display().to_string(),
                    description: "file:".into(),
                    enabled: true,
                });
            }
            form::hint(ui, theme, &s.t("api-multipart-hint"));
        }
        BodyKind::Binary => {
            ui.horizontal(|ui| {
                ui.label(&t.request.body.file);
                let choose = ui
                    .button(format!("{} {}", ph::FOLDER_OPEN, s.t("api-choose-file")))
                    .clicked();
                if let Some(p) = hs_core::file_dialog::one("api-choose-file", choose, || {
                    hs_core::file_dialog::Dialog::new().pick_file()
                }) {
                    t.request.body.file = p.display().to_string();
                }
            });
        }
    }
}

fn auth_tab(t: &mut ApiTool, ui: &mut egui::Ui, s: &Services, theme: &Theme) {
    auth_editor(&mut t.request.auth, ui, s, theme, "api-auth");
}

/// A secret of the authentication form (BUG-0205): one the vault holds is
/// only named, with Replace to type another; a variable stays readable and
/// anything else typed is masked.
fn auth_secret(ui: &mut egui::Ui, s: &Services, theme: &Theme, value: &mut String, hint: &str) {
    if crate::model::is_vault_ref(value) {
        form::centred_row(ui, |ui| {
            ui.label(format!("{} {}", ph::LOCK_KEY, s.t("api-auth-in-vault")));
            if form::button(ui, theme, ph::PENCIL_SIMPLE, &s.t("api-auth-replace")).clicked() {
                value.clear();
            }
        });
    } else if value.starts_with("{{") {
        form::text_field(ui, value, hint);
    } else {
        form::secret_field(ui, value, hint, 360.0);
    }
}

/// The authentication form, for a request and for a collection.
fn auth_editor(a: &mut Auth, ui: &mut egui::Ui, s: &Services, theme: &Theme, id: &str) {
    hs_ui::form::centred_row(ui, |ui| {
        ui.label(s.t("api-auth-type"));
        egui::ComboBox::from_id_salt(id)
            .selected_text(a.kind.label())
            .show_ui(ui, |ui| {
                for k in AuthKind::ALL {
                    hs_ui::form::selectable_value(ui, &mut a.kind, k, k.label());
                }
            });
    });
    ui.add_space(6.0);
    form::field_grid(ui, (id, "grid"), |ui| match a.kind {
        AuthKind::Basic => {
            form::label(ui, &s.t("api-auth-user"));
            form::text_field(ui, &mut a.username, "");
            ui.end_row();
            form::label(ui, &s.t("api-auth-pass"));
            auth_secret(ui, s, theme, &mut a.password, "{{password}}");
            ui.end_row();
        }
        AuthKind::Bearer => {
            form::label(ui, &s.t("api-auth-token"));
            auth_secret(ui, s, theme, &mut a.token, "{{token}}");
            ui.end_row();
        }
        AuthKind::ApiKey => {
            form::label(ui, &s.t("api-auth-key"));
            form::text_field(ui, &mut a.key, "X-API-Key");
            ui.end_row();
            form::label(ui, &s.t("api-auth-value"));
            auth_secret(ui, s, theme, &mut a.value, "{{api_key}}");
            ui.end_row();
            form::label(ui, &s.t("api-auth-add-to"));
            ui.horizontal(|ui| {
                if form::selectable_label(ui, a.add_to != "query", s.t("api-auth-header")).clicked()
                {
                    a.add_to = "header".into();
                }
                if form::selectable_label(ui, a.add_to == "query", s.t("api-auth-query")).clicked()
                {
                    a.add_to = "query".into();
                }
            });
            ui.end_row();
        }
        AuthKind::OAuth2 => {
            form::label(ui, &s.t("api-auth-token-url"));
            form::text_field(ui, &mut a.token_url, "https://auth.example.com/oauth/token");
            ui.end_row();
            form::label(ui, &s.t("api-auth-grant"));
            if a.grant.is_empty() {
                a.grant = "client_credentials".into();
            }
            egui::ComboBox::from_id_salt((id, "grant"))
                .selected_text(s.t(match a.grant.as_str() {
                    "password" => "api-auth-grant-password",
                    "refresh_token" => "api-auth-grant-refresh",
                    _ => "api-auth-grant-client",
                }))
                .show_ui(ui, |ui| {
                    for (value, key) in [
                        ("client_credentials", "api-auth-grant-client"),
                        ("password", "api-auth-grant-password"),
                        ("refresh_token", "api-auth-grant-refresh"),
                    ] {
                        hs_ui::form::selectable_value(
                            ui,
                            &mut a.grant,
                            value.to_string(),
                            s.t(key),
                        );
                    }
                });
            ui.end_row();
            form::label(ui, &s.t("api-auth-client-id"));
            form::text_field(ui, &mut a.client_id, "{{client_id}}");
            ui.end_row();
            form::label(ui, &s.t("api-auth-client-secret"));
            auth_secret(ui, s, theme, &mut a.client_secret, "{{client_secret}}");
            ui.end_row();
            if a.grant == "password" {
                form::label(ui, &s.t("api-auth-user"));
                form::text_field(ui, &mut a.username, "");
                ui.end_row();
                form::label(ui, &s.t("api-auth-pass"));
                auth_secret(ui, s, theme, &mut a.password, "{{password}}");
                ui.end_row();
            }
            if a.grant == "refresh_token" {
                form::label(ui, &s.t("api-auth-refresh-token"));
                auth_secret(ui, s, theme, &mut a.token, "{{refresh_token}}");
                ui.end_row();
            }
            form::label(ui, &s.t("api-auth-scope"));
            form::text_field(ui, &mut a.scope, "read write");
            ui.end_row();
            form::label(ui, &s.t("api-auth-audience"));
            form::text_field(ui, &mut a.audience, "");
            ui.end_row();
            form::label(ui, "");
            if ui
                .button(format!(
                    "{} {}",
                    ph::ARROWS_CLOCKWISE,
                    s.t("api-auth-refresh-now")
                ))
                .clicked()
            {
                crate::send::forget_tokens();
            }
            ui.end_row();
        }
        AuthKind::AwsSigV4 => {
            form::label(ui, &s.t("api-auth-access-key"));
            form::text_field(ui, &mut a.access_key, "{{aws_access_key_id}}");
            ui.end_row();
            form::label(ui, &s.t("api-auth-secret-key"));
            auth_secret(ui, s, theme, &mut a.secret_key, "{{aws_secret_access_key}}");
            ui.end_row();
            form::label(ui, &s.t("api-auth-session-token"));
            auth_secret(ui, s, theme, &mut a.session_token, "");
            ui.end_row();
            form::label(ui, &s.t("api-auth-region"));
            form::text_field(ui, &mut a.region, "us-east-1");
            ui.end_row();
            form::label(ui, &s.t("api-auth-service"));
            form::text_field(ui, &mut a.service, "execute-api");
            ui.end_row();
        }
        _ => {}
    });
    ui.add_space(form::ROW_GAP);
    form::hint(
        ui,
        theme,
        &s.t(match a.kind {
            AuthKind::OAuth2 => "api-auth-hint-oauth2",
            AuthKind::AwsSigV4 => "api-auth-hint-sigv4",
            _ => "api-auth-hint",
        }),
    );
}

const SNIPPETS: [(&str, &str); 7] = [
    (
        "Status is 200",
        "pm.test(\"status is 200\", () => pm.response.to.have.status(200));",
    ),
    (
        "Response is JSON",
        "pm.test(\"json body\", () => pm.response.to.have.jsonBody());",
    ),
    (
        "Save a value to the environment",
        "const data = pm.response.json();\npm.environment.set(\"token\", data.token);",
    ),
    (
        "Save a value to globals",
        "pm.globals.set(\"id\", pm.response.json().id);",
    ),
    (
        "Check a JSON field",
        "pm.test(\"has id\", () => pm.expect(pm.response.json().id).to.exist);",
    ),
    (
        "Response time under 500 ms",
        "pm.test(\"fast\", () => pm.expect(pm.response.responseTime).to.be.below(500));",
    ),
    (
        "Set a header before sending",
        "pm.request.headers.add({ key: \"X-Trace\", value: pm.variables.get(\"trace\") || \"1\" });",
    ),
];

fn scripts_tab(t: &mut ApiTool, ui: &mut egui::Ui, s: &Services, theme: &Theme) {
    form::hint(ui, theme, &s.t("api-scripts-hint"));
    // The two scripts get the same height whatever is in them: a multiline
    // field grows with its content, so the one that had been written in
    // squeezed the empty one down to nothing. Owner's requirement,
    // 2026-10-17.
    const ROW_CHROME: f32 = 34.0; // the label row and the gap under it
    let each = ((ui.available_height() - ROW_CHROME * 2.0) / 2.0).max(90.0);
    let libraries: Vec<String> = t
        .libraries
        .iter()
        .filter(|l| l.enabled)
        .map(|l| l.name.clone())
        .collect();
    for (label, field, key) in [
        ("api-pre-script", 0usize, "api-pre-script-hint"),
        ("api-post-script", 1usize, "api-post-script-hint"),
    ] {
        let target = if field == 0 {
            &mut t.request.pre_script
        } else {
            &mut t.request.post_script
        };
        script_editor(
            ui,
            s,
            label,
            key,
            ("api-script", field),
            each,
            target,
            &libraries,
        );
    }
}

/// One script field with its Snippets menu (snippets, then the package
/// libraries, which insert the `// @library <name>` line that pulls them
/// in). Shared by the request tab and the collection's Manage page.
#[allow(clippy::too_many_arguments)]
fn script_editor(
    ui: &mut egui::Ui,
    s: &Services,
    label_key: &str,
    hint_key: &str,
    id: impl std::hash::Hash + std::fmt::Debug,
    height: f32,
    target: &mut String,
    libraries: &[String],
) {
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(s.t(label_key)).strong());
        ui.menu_button(format!("{} {}", ph::CODE, s.t("api-snippets")), |ui| {
            for (name, code) in SNIPPETS {
                if ui.button(format!("{} {name}", ph::CODE)).clicked() {
                    if !target.is_empty() && !target.ends_with('\n') {
                        target.push('\n');
                    }
                    target.push_str(code);
                    target.push('\n');
                    ui.close();
                }
            }
            if !libraries.is_empty() {
                ui.separator();
                ui.menu_button(
                    format!("{} {}", ph::PACKAGE, s.t("api-insert-library")),
                    |ui| {
                        for name in libraries {
                            if ui.button(format!("{} {name}", ph::PACKAGE)).clicked() {
                                insert_library_directive(target, name);
                                ui.close();
                            }
                        }
                    },
                );
            }
        });
    });
    // Rows rather than a bare height, so the field itself fills its
    // half instead of sitting at the top of an empty box.
    let line = ui.text_style_height(&egui::TextStyle::Monospace);
    let rows = ((height / line).floor() as usize).max(4);
    egui::ScrollArea::vertical()
        .id_salt(id)
        .max_height(height)
        .show(ui, |ui| {
            let out = egui::TextEdit::multiline(target)
                .hint_text(s.t(hint_key))
                .font(egui::TextStyle::Monospace)
                .desired_width(f32::INFINITY)
                .desired_rows(rows)
                .show(ui);
            hs_ui::varpeek::hover_tip(s, &out, target);
        });
    ui.add_space(6.0);
}

/// Put `// @library <name>` at the top of a script, once.
fn insert_library_directive(target: &mut String, name: &str) {
    let line = format!("{}{name}", crate::model::LIBRARY_DIRECTIVE);
    if target.lines().any(|l| l.trim() == line) {
        return;
    }
    let rest = std::mem::take(target);
    *target = if rest.is_empty() {
        format!("{line}\n")
    } else {
        format!("{line}\n{rest}")
    };
}

/// The response's Compare tab, by its place in the row.
pub(crate) const COMPARE_TAB: usize = 5;

fn response_panel(t: &mut ApiTool, ui: &mut egui::Ui, s: &Services, theme: &Theme) {
    let resp_tab = t.state.resp_tab;
    let mut new_tab = None;
    let mut keep = false;
    let Some(last) = &t.last else {
        if t.pending.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(s.t("api-sending"));
            });
        } else {
            form::hint(ui, theme, &s.t("api-response-empty"));
        }
        return;
    };
    match &last.exchange {
        Err(e) => {
            ui.colored_label(theme.error, format!("{} {e}", hs_ui::icons::ERROR));
            if let Some(err) = &last.script_error {
                ui.colored_label(theme.error, format!("{} {err}", s.t("api-script-error")));
            }
            if !last.logs.is_empty() {
                console(ui, theme, &last.logs, &last.log_levels);
            }
        }
        Ok(ex) => {
            form::centred_row_wrapped(ui, |ui| {
                ui.label(
                    egui::RichText::new(format!("{} {}", ex.status, ex.status_text))
                        .strong()
                        .color(status_colour(theme, ex.status)),
                );
                ui.label(
                    egui::RichText::new(format!(
                        "{} ms · {} · {}{}",
                        ex.millis,
                        human_size(ex.body.len()),
                        ex.version,
                        if ex.remote.is_empty() {
                            String::new()
                        } else {
                            format!(" · {}", ex.remote)
                        }
                    ))
                    .color(theme.text_muted),
                );
                let passed = last.tests.iter().filter(|x| x.passed).count();
                if !last.tests.is_empty() {
                    let all = passed == last.tests.len();
                    ui.label(
                        egui::RichText::new(format!(
                            "{} {passed}/{}",
                            if all {
                                hs_ui::icons::CHECK
                            } else {
                                hs_ui::icons::ERROR
                            },
                            last.tests.len()
                        ))
                        .color(if all {
                            theme.success
                        } else {
                            theme.error
                        }),
                    );
                }
                if last.script_error.is_some() {
                    ui.colored_label(theme.error, s.t("api-script-error"));
                }
                keep = form::button(ui, theme, ph::BOOKMARK_SIMPLE, &s.t("api-save-example"))
                    .tip(s.t("api-save-example-tip"))
                    .clicked();
            });
            // A GraphQL server answers its errors with a 200.
            if !last.gql_errors.is_empty() {
                let shown = last.gql_errors.iter().take(5);
                for e in shown {
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(format!("{} {e}", hs_ui::icons::ERROR))
                                .color(theme.error),
                        )
                        .wrap(),
                    );
                }
                let more = last.gql_errors.len().saturating_sub(5);
                if more > 0 {
                    form::hint(
                        ui,
                        theme,
                        &s.i18n
                            .t_args("api-gql-more-errors", &[("count", &more.to_string())]),
                    );
                }
                ui.add_space(form::PANE_GAP);
            }
            let cookies = ex
                .headers
                .iter()
                .filter(|(k, _)| k.eq_ignore_ascii_case("set-cookie"))
                .count();
            hs_ui::toolbar::sub_strip(ui, |ui| {
                for (i, (icon, key, n)) in [
                    (ph::BRACKETS_CURLY, "api-resp-body", 0usize),
                    (ph::LIST_BULLETS, "api-resp-headers", ex.headers.len()),
                    (ph::COOKIE, "api-resp-cookies", cookies),
                    (ph::CHECK_SQUARE, "api-resp-tests", last.tests.len()),
                    (ph::TERMINAL, "api-resp-console", last.logs.len()),
                    (ph::ARROWS_LEFT_RIGHT, "api-resp-compare", 0),
                ]
                .iter()
                .enumerate()
                {
                    let text = if *n > 0 && i > 0 {
                        format!("{} ({n})", s.t(key))
                    } else {
                        s.t(key)
                    };
                    if hs_ui::toolbar::tab(ui, theme, resp_tab == i, icon, &text).clicked() {
                        new_tab = Some(i);
                    }
                }
            });
            ui.separator();
            match resp_tab {
                0 => t.resp_view.show(ui, s, theme),
                1 => {
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            egui::Grid::new("api-resp-headers")
                                .striped(true)
                                .num_columns(2)
                                .min_row_height(hs_ui::table::row_height())
                                .show(ui, |ui| {
                                    for (k, v) in &ex.headers {
                                        ui.label(egui::RichText::new(k).monospace().strong());
                                        ui.add(
                                            egui::Label::new(egui::RichText::new(v).monospace())
                                                .wrap(),
                                        );
                                        ui.end_row();
                                    }
                                });
                        });
                }
                2 => {
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            if cookies == 0 {
                                form::hint(ui, theme, &s.t("api-no-cookies"));
                            }
                            for (_, v) in ex
                                .headers
                                .iter()
                                .filter(|(k, _)| k.eq_ignore_ascii_case("set-cookie"))
                            {
                                ui.add(egui::Label::new(egui::RichText::new(v).monospace()).wrap());
                            }
                        });
                }
                3 => {
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            if let Some(err) = &last.script_error {
                                ui.colored_label(theme.error, err);
                            }
                            if last.tests.is_empty() {
                                form::hint(ui, theme, &s.t("api-no-tests"));
                            }
                            for tr in &last.tests {
                                ui.horizontal(|ui| {
                                    ui.colored_label(
                                        if tr.passed {
                                            theme.success
                                        } else {
                                            theme.error
                                        },
                                        if tr.passed {
                                            hs_ui::icons::CHECK
                                        } else {
                                            hs_ui::icons::ERROR
                                        },
                                    );
                                    ui.label(&tr.name);
                                    if !tr.passed {
                                        ui.colored_label(theme.text_muted, &tr.message);
                                    }
                                });
                            }
                        });
                }
                COMPARE_TAB => crate::compare_tab::show(&mut t.answers, &t.request, ui, s, theme),
                _ => console(ui, theme, &last.logs, &last.log_levels),
            }
        }
    }
    if let Some(i) = new_tab {
        t.state.resp_tab = i;
    }
    if keep {
        t.save_example(s);
    }
}

fn console(
    ui: &mut egui::Ui,
    theme: &Theme,
    logs: &[String],
    levels: &[Option<hs_ui::loglevel::Span>],
) {
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if logs.is_empty() {
                ui.colored_label(theme.text_muted, "—");
            }
            console_lines(ui, theme, logs, levels);
        });
}

/// What scripts logged, a line each, for a caller that scrolls on its own.
pub(crate) fn console_lines(
    ui: &mut egui::Ui,
    theme: &Theme,
    logs: &[String],
    levels: &[Option<hs_ui::loglevel::Span>],
) {
    let mono = egui::TextStyle::Monospace.resolve(ui.style());
    for (i, l) in logs.iter().enumerate() {
        // The Logs activity's level colours (CR-0077) on the level
        // word only, its span read once when the outcome arrived.
        let span = levels.get(i).and_then(Option::as_ref);
        let job = hs_ui::loglevel::line_job(theme, l, span, mono.clone(), theme.text);
        ui.add(egui::Label::new(job).wrap());
    }
}

fn dialogs(t: &mut ApiTool, ui: &mut egui::Ui, cx: &mut ToolContext, theme: &Theme) {
    let s = cx.services;
    let ctx = ui.ctx().clone();
    // Protected environment confirmation.
    if let Some(env) = t.confirm_send.clone() {
        match hs_ui::dialog::confirm(
            &ctx,
            theme,
            "api-protected",
            &s.t("api-protected-title"),
            &s.i18n.t_args(
                "api-protected-body",
                &[
                    ("env", &env),
                    ("method", &t.request.method),
                    ("url", &t.request.url),
                ],
            ),
            &format!("{} {}", ph::PAPER_PLANE_RIGHT, s.t("api-send")),
            &s.t("cancel"),
            true,
        ) {
            hs_ui::dialog::DialogResult::Ok => {
                t.confirm_send = None;
                t.send(cx);
            }
            hs_ui::dialog::DialogResult::Cancel => t.confirm_send = None,
            hs_ui::dialog::DialogResult::Open => {}
        }
    }
    // Delete confirmation (collection, folder or request).
    if let Some((c, item)) = t.confirm_delete.clone() {
        let (title, body) = match &item {
            None => (
                s.t("api-delete-collection"),
                s.t("api-delete-body-collection"),
            ),
            Some(id) => {
                let is_folder = t
                    .collections
                    .iter()
                    .find(|x| x.id == c)
                    .is_some_and(|col| col.find(id).is_none());
                if is_folder {
                    (s.t("api-delete-folder"), s.t("api-delete-body-folder"))
                } else {
                    (s.t("api-delete-request"), s.t("api-delete-body-request"))
                }
            }
        };
        match hs_ui::dialog::confirm(
            &ctx,
            theme,
            "api-delete",
            &title,
            &body,
            &format!("{} {}", ph::TRASH, s.t("api-delete")),
            &s.t("cancel"),
            true,
        ) {
            hs_ui::dialog::DialogResult::Ok => {
                t.confirm_delete = None;
                delete_now(t, &c, item.as_deref(), cx);
            }
            hs_ui::dialog::DialogResult::Cancel => t.confirm_delete = None,
            hs_ui::dialog::DialogResult::Open => {}
        }
    }
    // Delete a package library.
    if let Some(id) = t.confirm_delete_library.clone() {
        match hs_ui::dialog::confirm(
            &ctx,
            theme,
            "api-delete-library",
            &s.t("api-library-delete"),
            &s.t("api-library-delete-body"),
            &format!("{} {}", ph::TRASH, s.t("api-delete")),
            &s.t("cancel"),
            true,
        ) {
            hs_ui::dialog::DialogResult::Ok => {
                t.confirm_delete_library = None;
                t.delete_library(&id, cx);
                for c in 0..t.collections.len() {
                    let cid = t.collections[c].id.clone();
                    t.save_collection(&cid, cx);
                }
            }
            hs_ui::dialog::DialogResult::Cancel => t.confirm_delete_library = None,
            hs_ui::dialog::DialogResult::Open => {}
        }
    }
    // Remove from History / Clear History (CR-0067).
    if let Some(which) = t.confirm_history {
        let (title, body, ok) = match which {
            Some(_) => (
                s.t("api-history-remove"),
                s.t("api-history-remove-body"),
                s.t("remove"),
            ),
            None => (
                s.t("api-history-clear"),
                s.t("api-history-clear-body"),
                s.t("api-history-clear"),
            ),
        };
        match hs_ui::dialog::confirm(
            &ctx,
            theme,
            "api-history",
            &title,
            &body,
            &ok,
            &s.t("cancel"),
            true,
        ) {
            hs_ui::dialog::DialogResult::Ok => {
                t.confirm_history = None;
                let path = t.api_dir.join("history.jsonl");
                let done = match which {
                    Some(i) => match t.history.get(i).cloned() {
                        Some(entry) => crate::model::remove_history(&path, &entry).map(|()| {
                            t.history.remove(i);
                        }),
                        None => Ok(()),
                    },
                    None => crate::model::clear_history(&path).map(|()| t.history.clear()),
                };
                if let Err(e) = done {
                    cx.toast(ToastLevel::Error, e);
                }
            }
            hs_ui::dialog::DialogResult::Cancel => t.confirm_history = None,
            hs_ui::dialog::DialogResult::Open => {}
        }
    }
    // New collection.
    if let Some(name) = &mut t.new_collection {
        let mut done: Option<bool> = None;
        let modal = egui::Modal::new(egui::Id::new("api-new-collection")).show(&ctx, |ui| {
            ui.set_width(380.0);
            ui.heading(s.t("api-new-collection"));
            ui.add_space(6.0);
            let r = form::text_field(ui, name, &s.t("api-collection-name"));
            r.request_focus();
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                done = Some(true);
            }
            ui.add_space(10.0);
            hs_ui::dialog::button_row(ui, |ui| {
                if form::primary_button(ui, theme, &format!("{} {}", ph::PLUS, s.t("create")))
                    .clicked()
                {
                    done = Some(true);
                }
                if ui.button(format!("{} {}", ph::X, s.t("cancel"))).clicked() {
                    done = Some(false);
                }
            });
        });
        if modal.should_close() && done.is_none() {
            done = Some(false);
        }
        if let Some(ok) = done {
            let name = t.new_collection.take().unwrap_or_default();
            if ok && !name.trim().is_empty() {
                let id = t.add_collection(&name, cx);
                if t.state_request_id().is_none() && !t.request.url.is_empty() {
                    t.save_to = Some(SaveTo {
                        collection: id,
                        folder: None,
                        name: t.request.name.clone(),
                    });
                }
            }
        }
    }
    // Save to a collection / folder.
    if let Some(st) = &mut t.save_to {
        let mut done: Option<bool> = None;
        let cols: Vec<(String, String)> = t
            .collections
            .iter()
            .map(|c| (c.id.clone(), c.name.clone()))
            .collect();
        let folders: Vec<(String, String)> = t
            .collections
            .iter()
            .find(|c| c.id == st.collection)
            .map(|c| {
                fn walk(items: &[Item], prefix: &str, out: &mut Vec<(String, String)>) {
                    for it in items {
                        if let Item::Folder(f) = it {
                            let name = format!("{prefix}{}", f.name);
                            out.push((f.id.clone(), name.clone()));
                            walk(&f.items, &format!("{name} / "), out);
                        }
                    }
                }
                let mut out = Vec::new();
                walk(&c.items, "", &mut out);
                out
            })
            .unwrap_or_default();
        let modal = egui::Modal::new(egui::Id::new("api-save-to")).show(&ctx, |ui| {
            ui.set_width(420.0);
            ui.heading(s.t("api-save-as"));
            ui.add_space(6.0);
            form::field_grid(ui, "api-save-grid", |ui| {
                form::label(ui, &s.t("api-request-name"));
                form::text_field(ui, &mut st.name, "");
                ui.end_row();
                form::label(ui, &s.t("api-collection"));
                hs_ui::form::growing_combo(ui, egui::Id::new("api-save-col"))
                    .selected_text(
                        cols.iter()
                            .find(|c| c.0 == st.collection)
                            .map(|c| c.1.clone())
                            .unwrap_or_default(),
                    )
                    .show_ui(ui, |ui| {
                        for (id, name) in &cols {
                            if hs_ui::form::selectable_label(ui, &st.collection == id, name)
                                .clicked()
                            {
                                st.collection = id.clone();
                                st.folder = None;
                            }
                        }
                    });
                ui.end_row();
                form::label(ui, &s.t("api-folder"));
                hs_ui::form::growing_combo(ui, egui::Id::new("api-save-folder"))
                    .selected_text(
                        st.folder
                            .as_ref()
                            .and_then(|f| folders.iter().find(|x| &x.0 == f).map(|x| x.1.clone()))
                            .unwrap_or_else(|| s.t("api-folder-root")),
                    )
                    .show_ui(ui, |ui| {
                        if form::selectable_label(ui, st.folder.is_none(), s.t("api-folder-root"))
                            .clicked()
                        {
                            st.folder = None;
                        }
                        for (id, name) in &folders {
                            if form::selectable_label(ui, st.folder.as_ref() == Some(id), name)
                                .clicked()
                            {
                                st.folder = Some(id.clone());
                            }
                        }
                    });
                ui.end_row();
            });
            ui.add_space(10.0);
            hs_ui::dialog::button_row(ui, |ui| {
                if form::primary_button(ui, theme, &format!("{} {}", ph::FLOPPY_DISK, s.t("save")))
                    .clicked()
                {
                    done = Some(true);
                }
                if ui.button(format!("{} {}", ph::X, s.t("cancel"))).clicked() {
                    done = Some(false);
                }
            });
        });
        if modal.should_close() && done.is_none() {
            done = Some(false);
        }
        if let Some(ok) = done {
            let st = t.save_to.take().unwrap();
            if ok {
                let name = if st.name.trim().is_empty() {
                    s.t("api-new-request-name")
                } else {
                    st.name.trim().to_string()
                };
                t.save_as(&st.collection, st.folder.as_deref(), &name, cx);
            }
        }
    }
    // Rename.
    if let Some((_target, name)) = &mut t.rename {
        let mut done: Option<bool> = None;
        let modal = egui::Modal::new(egui::Id::new("api-rename")).show(&ctx, |ui| {
            ui.set_width(380.0);
            ui.heading(s.t("api-rename"));
            ui.add_space(6.0);
            let r = form::text_field(ui, name, "");
            r.request_focus();
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                done = Some(true);
            }
            ui.add_space(10.0);
            hs_ui::dialog::button_row(ui, |ui| {
                if form::primary_button(ui, theme, &format!("{} {}", ph::FLOPPY_DISK, s.t("save")))
                    .clicked()
                {
                    done = Some(true);
                }
                if ui.button(format!("{} {}", ph::X, s.t("cancel"))).clicked() {
                    done = Some(false);
                }
            });
        });
        if modal.should_close() && done.is_none() {
            done = Some(false);
        }
        if let Some(ok) = done {
            let (target, name) = t.rename.take().unwrap();
            if ok
                && !name.trim().is_empty()
                && let Some((cid, id)) = target.split_once('/')
            {
                let (cid, id) = (cid.to_string(), id.to_string());
                let typed = name.trim().to_string();
                // Every rename (collection, folder or request) is checked
                // against its own siblings and renumbered " 001", " 002"...
                // on a clash, the same rule New Collection/New Folder/New
                // Request already apply when creating one.
                let mut applied = typed.clone();
                if cid == id {
                    // Renaming the collection itself: dedupe against every
                    // other collection's name.
                    let siblings = t
                        .collections
                        .iter()
                        .filter(|c| c.id != id)
                        .map(|c| c.name.clone());
                    applied = crate::unique_name(&typed, siblings);
                    if let Some(c) = t.collections.iter_mut().find(|c| c.id == cid) {
                        c.name = applied.clone();
                    }
                } else if let Some(c) = t.collections.iter_mut().find(|c| c.id == cid) {
                    // A request or folder anywhere in the tree: dedupe
                    // against its own siblings, not the whole collection, so
                    // renaming "Foo" back to "Foo" is never flagged as a
                    // clash with itself and a name used in a different
                    // folder never gets suffixed needlessly.
                    let parent = c.parent_folder_of(&id).flatten();
                    let siblings = c
                        .items(parent.as_deref())
                        .map(|items| {
                            items
                                .iter()
                                .filter(|i| i.id() != id)
                                .map(|i| i.name().to_string())
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or_default();
                    applied = crate::unique_name(&typed, siblings.into_iter());
                    if let Some(r) = c.find_mut(&id) {
                        r.name = applied.clone();
                    } else {
                        fn rename_folder(items: &mut [Item], id: &str, name: &str) {
                            for it in items {
                                if let Item::Folder(f) = it {
                                    if f.id == id {
                                        f.name = name.to_string();
                                    }
                                    rename_folder(&mut f.items, id, name);
                                }
                            }
                        }
                        rename_folder(&mut c.items, &id, &applied);
                    }
                }
                t.save_collection(&cid, cx);
                if t.state_request_id().as_deref() == Some(&id) {
                    t.request.name = applied.clone();
                    if let Some(saved) = &mut t.saved {
                        saved.name = applied.clone();
                    }
                }
            }
        }
    }
    // Import curl.
    if let Some(text) = &mut t.curl_import {
        let mut done: Option<bool> = None;
        let modal = egui::Modal::new(egui::Id::new("api-curl")).show(&ctx, |ui| {
            ui.set_width(560.0);
            ui.heading(s.t("api-import-curl"));
            ui.add_space(6.0);
            ui.add(
                egui::TextEdit::multiline(text)
                    .hint_text("curl -X POST https://… -H 'Authorization: Bearer …' -d '{…}'")
                    .font(egui::TextStyle::Monospace)
                    .desired_width(f32::INFINITY)
                    .desired_rows(6),
            );
            ui.add_space(10.0);
            hs_ui::dialog::button_row(ui, |ui| {
                if form::primary_button(
                    ui,
                    theme,
                    &format!("{} {}", ph::DOWNLOAD_SIMPLE, s.t("api-import")),
                )
                .clicked()
                {
                    done = Some(true);
                }
                if ui.button(format!("{} {}", ph::X, s.t("cancel"))).clicked() {
                    done = Some(false);
                }
            });
        });
        if modal.should_close() && done.is_none() {
            done = Some(false);
        }
        if let Some(ok) = done {
            let text = t.curl_import.take().unwrap_or_default();
            if ok {
                let handled = t.open(
                    hs_core::tool::OpenRequest::Text {
                        mime: "text/x-curl".into(),
                        body: text,
                    },
                    cx,
                );
                if !handled {
                    cx.toast(ToastLevel::Error, s.t("api-curl-invalid"));
                }
            }
        }
    }
    let _ = Request::default;
}

impl ApiTool {
    pub(crate) fn req_tab(&self) -> usize {
        self.state.req_tab
    }
    pub(crate) fn set_req_tab(&mut self, i: usize) {
        self.state.req_tab = i;
    }
    /// Move a request or folder from one place in the sidebar to another:
    /// the same list, another folder, another collection's root, or a
    /// folder of another collection. `to == usize::MAX` means "at the
    /// end", which is what a drop onto a folder or a collection says.
    ///
    /// Two empty collection ids are the collections themselves, which are
    /// a flat list of their own. Owner's report, 2026-10-18.
    #[allow(clippy::too_many_arguments)]
    pub fn move_item(
        &mut self,
        from_collection: &str,
        from_folder: Option<&str>,
        from: usize,
        to_collection: &str,
        to_folder: Option<&str>,
        to: usize,
        cx: &mut ToolContext,
    ) {
        if from_collection.is_empty() && to_collection.is_empty() {
            hs_ui::reorder::move_item(&mut self.collections, from, to);
            self.save_order(cx);
            return;
        }
        // Inside one collection and one level: a plain reorder, which is
        // the only move where the boundary index means what it says.
        if from_collection == to_collection && from_folder == to_folder {
            if let Some(col) = self
                .collections
                .iter_mut()
                .find(|x| x.id == from_collection)
                && let Some(items) = col.items_mut(to_folder)
            {
                // A drop on the level's own header means "at the end".
                let to = to.min(items.len());
                hs_ui::reorder::move_item(items, from, to);
                self.save_collection(from_collection, cx);
            }
            return;
        }
        // Take it out first, so the insert index is not disturbed by the
        // removal - and so a failed insert can put it back.
        let Some(src) = self
            .collections
            .iter_mut()
            .find(|x| x.id == from_collection)
        else {
            return;
        };
        let Some(mut item) = src
            .items_mut(from_folder)
            .filter(|items| from < items.len())
            .map(|items| items.remove(from))
        else {
            return;
        };
        let moved_ids = request_ids(&item);
        // `None` means it landed; `Some(item)` hands it back untouched.
        let orphan = {
            let dst = self
                .collections
                .iter_mut()
                .find(|x| x.id == to_collection)
                .and_then(|c| c.items_mut(to_folder));
            match dst {
                Some(items) => {
                    // A name already in use where it lands gets the same
                    // numbering a copy would.
                    let names: Vec<String> = items.iter().map(|i| i.name().to_string()).collect();
                    let free = crate::model::free_name(item.name(), &names);
                    if free != item.name() {
                        item.set_name(&free);
                    }
                    let at = to.min(items.len());
                    items.insert(at, item);
                    None
                }
                None => Some(item),
            }
        };
        if let Some(item) = orphan {
            // The target went with it: dropping a folder inside itself
            // takes the whole branch out of the tree, so put it back
            // rather than losing it.
            if let Some(src) = self
                .collections
                .iter_mut()
                .find(|x| x.id == from_collection)
                && let Some(items) = src.items_mut(from_folder)
            {
                let at = from.min(items.len());
                items.insert(at, item);
            }
            return;
        }
        self.save_collection(from_collection, cx);
        if to_collection != from_collection {
            self.save_collection(to_collection, cx);
            // The open request may have just changed collection; the tab
            // saves into the file its state names, so that has to follow.
            if let Some(open) = self.state.request_id.clone()
                && moved_ids.contains(&open)
            {
                self.state.collection = Some(to_collection.to_string());
            }
        }
    }

    pub(crate) fn state_request_id(&self) -> Option<String> {
        self.state.request_id.clone()
    }
    pub(crate) fn state_collection(&self) -> Option<String> {
        self.state.collection.clone()
    }
}

// ---------------------------------------------------------------------------
// Package library tab

/// A package library in its own tab: name, where it came from, the code,
/// and the ways to fill it (type it, read a file, fetch a URL).
pub(crate) fn library_tab(
    t: &mut ApiTool,
    id: &str,
    ui: &mut egui::Ui,
    cx: &mut ToolContext,
    theme: &Theme,
) {
    let s = cx.services;
    let Some(index) = t.libraries.iter().position(|l| l.id == id) else {
        form::page_title(ui, theme, &s.t("api-library"), None);
        form::hint(ui, theme, &s.t("api-libraries-empty"));
        return;
    };
    let fetching = t.library_fetch.as_ref().is_some_and(|(f, _)| f == id);
    let mut save = false;
    let mut import_file = false;
    let mut fetch_url: Option<String> = None;
    let mut delete = false;
    egui::ScrollArea::vertical()
        .id_salt(("api-library-tab", id))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let lib = &mut t.libraries[index];
            // The same mark the library's tab wears in the strip (ui.md, "A
            // page title wears its tab's mark").
            form::page_title_marked(
                ui,
                theme,
                form::Mark::glyph(ph::PACKAGE, crate::library_icon(lib.kind).brand()).sized(26.0),
                &s.t("api-library"),
                Some(&s.t("api-libraries-hint")),
            );
            form::section(ui, theme, &s.t("api-manage-general"), |ui| {
                form::field_grid(ui, ("api-library-general", id), |ui| {
                    form::label(ui, &s.t("api-library-name"));
                    form::text_field(ui, &mut lib.name, "");
                    ui.end_row();
                    form::label(ui, &s.t("api-library-kind"));
                    ui.label(s.t(lib.kind.label_key()));
                    ui.end_row();
                    if !lib.source.is_empty() {
                        form::label(ui, &s.t("api-library-source"));
                        ui.add(egui::Label::new(&lib.source).truncate())
                            .tip(&lib.source);
                        ui.end_row();
                    }
                    form::label(ui, &s.t("api-library-enabled"));
                    ui.checkbox(&mut lib.enabled, "");
                    ui.end_row();
                });
                form::hint(
                    ui,
                    theme,
                    &s.i18n.t_args("api-library-usage", &[("name", &lib.name)]),
                );
            });
            form::section(ui, theme, &s.t("api-library-code"), |ui| {
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .button(format!(
                            "{} {}",
                            ph::DOWNLOAD_SIMPLE,
                            s.t("api-library-import-file")
                        ))
                        .clicked()
                    {
                        import_file = true;
                    }
                    ui.menu_button(
                        format!("{} {}", ph::LINK, s.t("api-library-import-url")),
                        |ui| {
                            ui.set_min_width(320.0);
                            let url_id = ui.id().with("url");
                            let mut url: String =
                                ui.data(|d| d.get_temp(url_id)).unwrap_or_default();
                            let r = ui.add(
                                hs_ui::form::line_edit(&mut url)
                                    .hint_text(s.t("api-library-url-hint"))
                                    .desired_width(f32::INFINITY),
                            );
                            ui.data_mut(|d| d.insert_temp(url_id, url.clone()));
                            let go =
                                r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                            if (ui
                                .add_enabled(
                                    !fetching,
                                    egui::Button::new(format!(
                                        "{} {}",
                                        ph::CLOUD_ARROW_DOWN,
                                        s.t("api-library-fetch")
                                    )),
                                )
                                .clicked()
                                || go)
                                && !url.trim().is_empty()
                            {
                                fetch_url = Some(url.trim().to_string());
                                ui.close();
                            }
                        },
                    );
                    if fetching {
                        ui.spinner();
                    }
                });
                form::hint(ui, theme, &s.t("api-library-code-hint"));
                let rows = ((ui.available_height() - 120.0)
                    / ui.text_style_height(&egui::TextStyle::Monospace))
                .floor()
                .clamp(12.0, 60.0) as usize;
                ui.add(
                    egui::TextEdit::multiline(&mut lib.code)
                        .font(egui::TextStyle::Monospace)
                        .desired_width(f32::INFINITY)
                        .desired_rows(rows),
                );
            });
            ui.horizontal(|ui| {
                if form::primary_button(
                    ui,
                    theme,
                    &format!("{} {}", ph::FLOPPY_DISK, s.t("api-library-save")),
                )
                .clicked()
                {
                    save = true;
                }
                if form::danger_button(
                    ui,
                    theme,
                    &format!("{} {}", ph::TRASH, s.t("api-library-delete")),
                )
                .clicked()
                {
                    delete = true;
                }
            });
        });
    if let Some(p) = hs_core::file_dialog::one(("api-library-import", index), import_file, || {
        hs_core::file_dialog::Dialog::new()
            .add_filter("JavaScript", &["js", "mjs", "txt"])
            .pick_file()
    }) {
        // Read off the UI thread; `poll` keeps the text when it lands
        // (BUG-0164).
        t.library_reading = Some((
            id.to_string(),
            s.runtime.offload(move || {
                std::fs::read_to_string(&p)
                    .map(|text| (p, text))
                    .map_err(|e| e.to_string())
            }),
        ));
    }
    if let Some(url) = fetch_url {
        // The fetch runs on the runtime; `poll` keeps the text when it lands.
        let slot: std::sync::Arc<parking_lot::Mutex<Option<Result<String, String>>>> =
            std::sync::Arc::new(parking_lot::Mutex::new(None));
        let out = slot.clone();
        let waker = s.runtime.waker();
        let target = url.clone();
        s.runtime.spawn(async move {
            let result = async {
                let resp = reqwest::get(&target).await.map_err(|e| e.to_string())?;
                if !resp.status().is_success() {
                    return Err(format!("{} {}", resp.status().as_u16(), target));
                }
                resp.text().await.map_err(|e| e.to_string())
            }
            .await;
            *out.lock() = Some(result);
            waker.request_repaint();
        });
        t.libraries[index].source = url;
        t.library_fetch = Some((id.to_string(), slot));
    }
    if save {
        t.save_library(id, cx);
        cx.toast(ToastLevel::Success, s.t("api-library-saved"));
    }
    if delete {
        t.confirm_delete_library = Some(id.to_string());
    }
}

// ---------------------------------------------------------------------------
// Manage collection tab

/// A collection's own page: name, the variables its scripts saved, the
/// authentication and scripts every request under it inherits, the
/// package libraries it uses, and its documentation.
/// The categories of a Manage Collection tab (owner's request,
/// 2026-10-22: one page per category rather than one long page).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum ManagePage {
    #[default]
    General,
    Variables,
    Globals,
    Auth,
    Scripts,
    Libraries,
    Docs,
}

impl ManagePage {
    const ALL: [ManagePage; 7] = [
        ManagePage::General,
        ManagePage::Variables,
        ManagePage::Globals,
        ManagePage::Auth,
        ManagePage::Scripts,
        ManagePage::Libraries,
        ManagePage::Docs,
    ];

    fn label_key(self) -> &'static str {
        match self {
            ManagePage::General => "api-manage-general",
            ManagePage::Variables => "api-manage-variables",
            ManagePage::Globals => "api-manage-globals",
            ManagePage::Auth => "api-manage-auth",
            ManagePage::Scripts => "api-manage-scripts",
            ManagePage::Libraries => "api-manage-libraries",
            ManagePage::Docs => "api-manage-docs",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            ManagePage::General => ph::SLIDERS,
            ManagePage::Variables => ph::TAG,
            ManagePage::Globals => ph::GLOBE,
            ManagePage::Auth => ph::KEY,
            ManagePage::Scripts => ph::CODE,
            ManagePage::Libraries => ph::PACKAGE,
            ManagePage::Docs => ph::BOOK_OPEN,
        }
    }
}

pub(crate) fn manage_tab(
    t: &mut ApiTool,
    cid: &str,
    ui: &mut egui::Ui,
    cx: &mut ToolContext,
    theme: &Theme,
) {
    let s = cx.services;
    let Some(index) = t.collections.iter().position(|c| c.id == cid) else {
        form::page_title(ui, theme, &s.t("api-manage-title"), None);
        form::hint(ui, theme, &s.t("api-manage-missing"));
        return;
    };
    let libraries: Vec<(String, String, bool)> = t
        .libraries
        .iter()
        .map(|l| (l.id.clone(), l.name.clone(), l.enabled))
        .collect();
    let library_names: Vec<String> = libraries
        .iter()
        .filter(|(_, _, enabled)| *enabled)
        .map(|(_, n, _)| n.clone())
        .collect();
    let mut save = false;
    let mut globals_changed = false;
    let mut variables_changed = false;
    let title = t.collections[index].name.clone();
    // The same mark the Manage tab wears in the strip (owner, 2026-11-07).
    form::page_title_marked(
        ui,
        theme,
        form::Mark::glyph(ph::GEAR_SIX, Some(crate::ACTIVITY_COLOUR)).sized(26.0),
        &format!("{} - {title}", s.t("api-manage-title")),
        Some(&s.t("api-manage-hint")),
    );
    // One row of category tabs, like a request's Params / Headers / Body.
    ui.horizontal_wrapped(|ui| {
        for page in ManagePage::ALL {
            let text = format!("{} {}", page.icon(), s.t(page.label_key()));
            if hs_ui::form::selectable_label(ui, t.manage_page == page, text).clicked() {
                t.manage_page = page;
            }
        }
    });
    ui.separator();
    let page = t.manage_page;
    egui::ScrollArea::vertical()
        .id_salt(("api-manage-tab", cid))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_space(6.0);
            match page {
                ManagePage::General => {
                    let c = &mut t.collections[index];
                    form::section(ui, theme, &s.t("api-manage-general"), |ui| {
                        form::field_grid(ui, ("api-manage-general", cid), |ui| {
                            form::label(ui, &s.t("api-library-name"));
                            form::text_field(ui, &mut c.name, "");
                            ui.end_row();
                        });
                    });
                }
                ManagePage::Variables => {
                    let c = &mut t.collections[index];
                    form::section(ui, theme, &s.t("api-manage-variables"), |ui| {
                        form::hint(ui, theme, &s.t("api-manage-variables-hint"));
                        let before = c.variables.clone();
                        kv_table(ui, theme, s, &mut c.variables, "api-manage-vars");
                        if c.variables != before {
                            variables_changed = true;
                        }
                    });
                }
                ManagePage::Globals => {
                    form::section(ui, theme, &s.t("api-manage-globals"), |ui| {
                        form::hint(ui, theme, &s.t("api-manage-globals-hint"));
                        let before = t.globals.values.clone();
                        kv_table(ui, theme, s, &mut t.globals.values, "api-manage-globals");
                        if t.globals.values != before {
                            globals_changed = true;
                        }
                    });
                }
                ManagePage::Auth => {
                    let c = &mut t.collections[index];
                    form::section(ui, theme, &s.t("api-manage-auth"), |ui| {
                        form::hint(ui, theme, &s.t("api-manage-auth-hint"));
                        auth_editor(&mut c.auth, ui, s, theme, "api-manage-auth");
                    });
                }
                ManagePage::Scripts => {
                    let c = &mut t.collections[index];
                    form::section(ui, theme, &s.t("api-manage-scripts"), |ui| {
                        form::hint(ui, theme, &s.t("api-manage-scripts-hint"));
                        script_editor(
                            ui,
                            s,
                            "api-pre-script",
                            "api-pre-script-hint",
                            ("api-manage-pre", cid),
                            200.0,
                            &mut c.pre_script,
                            &library_names,
                        );
                        script_editor(
                            ui,
                            s,
                            "api-post-script",
                            "api-post-script-hint",
                            ("api-manage-post", cid),
                            200.0,
                            &mut c.post_script,
                            &library_names,
                        );
                    });
                }
                ManagePage::Libraries => {
                    let c = &mut t.collections[index];
                    form::section(ui, theme, &s.t("api-manage-libraries"), |ui| {
                        form::hint(ui, theme, &s.t("api-manage-libraries-hint"));
                        if libraries.is_empty() {
                            form::hint(ui, theme, &s.t("api-libraries-empty"));
                        }
                        for (id, name, enabled) in &libraries {
                            let mut on = c.library_refs.contains(id);
                            let label = if *enabled {
                                name.clone()
                            } else {
                                format!("{name} ({})", s.t("disabled"))
                            };
                            if ui.checkbox(&mut on, label).changed() {
                                if on {
                                    c.library_refs.push(id.clone());
                                } else {
                                    c.library_refs.retain(|r| r != id);
                                }
                            }
                        }
                    });
                }
                ManagePage::Docs => {
                    let c = &mut t.collections[index];
                    form::section(ui, theme, &s.t("api-manage-docs"), |ui| {
                        ui.add(
                            egui::TextEdit::multiline(&mut c.docs)
                                .desired_width(f32::INFINITY)
                                .desired_rows(12),
                        );
                    });
                }
            }
            if page != ManagePage::Globals && page != ManagePage::Variables {
                if form::primary_button(
                    ui,
                    theme,
                    &format!("{} {}", ph::FLOPPY_DISK, s.t("api-manage-save")),
                )
                .clicked()
                {
                    save = true;
                }
            } else {
                form::hint(ui, theme, &s.t("api-manage-autosave-hint"));
            }
            ui.add_space(12.0);
        });
    if globals_changed && let Err(e) = t.save_globals(cx.services) {
        cx.toast(ToastLevel::Error, e.to_string());
    }
    // Variables are written as they are typed (owner's request): the
    // collection file is small and the other tabs learn of it at once.
    if variables_changed {
        t.save_collection(cid, cx);
    }
    if save && t.save_collection(cid, cx) {
        cx.toast(ToastLevel::Success, s.t("api-manage-saved"));
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    /// BUG-0164: Save Response Body and a library's Import File neither
    /// write nor read the file in the frame.
    #[test]
    fn the_body_save_and_library_import_use_no_file_in_the_frame() {
        let src = include_str!("ui.rs");
        for (from, to) in [
            (
                "fn show(&mut self, ui: &mut egui::Ui, s: &Services",
                "BodyMode::Pretty => {",
            ),
            ("pub(crate) fn library_tab(", "// Manage collection tab"),
        ] {
            let start = src.find(from).expect(from);
            let end = start + src[start..].find(to).expect(to);
            let body = &src[start..end];
            for call in [
                "let _ = std::fs::write",
                "match std::fs::read_to_string",
                "File::open",
                "File::create",
            ] {
                assert!(!body.contains(call), "{from} calls {call} in the frame");
            }
        }
    }

    /// Every button carries a glyph before its label, and every text field
    /// is `form::line_edit` (CR-0063, CR-0061).
    #[test]
    fn no_label_only_button_or_bare_field_in_the_api_ui() {
        for src in [include_str!("ui.rs")] {
            for bad in [
                concat!("ui.button(s.", "t("),
                concat!("small_button(s.", "t("),
                concat!("Button::new(s.", "t("),
                concat!("TextEdit::", "singleline"),
                concat!(".selectable", "_label("),
                concat!(".selectable", "_value("),
            ] {
                assert!(!src.contains(bad), "found {bad}");
            }
        }
    }

    #[test]
    fn sizes_and_colours() {
        assert_eq!(human_size(10), "10 B");
        assert_eq!(human_size(2048), "2.0 KB");
        let th = Theme::dark();
        assert_eq!(status_colour(&th, 404), th.warning);
        assert_eq!(grouped(999), "999");
        assert_eq!(grouped(PREVIEW_CHARS), "20,000");
        assert_eq!(grouped(1_234_567), "1,234,567");
    }

    fn exchange(content_type: &str, body: &str) -> Exchange {
        Exchange {
            status: 200,
            status_text: "OK".into(),
            version: "HTTP/1.1".into(),
            headers: vec![("Content-Type".into(), content_type.into())],
            body: body.as_bytes().to_vec(),
            millis: 1,
            remote: String::new(),
        }
    }

    /// What each view of a response shows is made once, where the
    /// response is read (BUG-0128, BUG-0129).
    #[test]
    fn a_body_is_read_once_for_each_of_its_views() {
        // Laid out again: Pretty has the lines, Raw the text as it came.
        let json = r#"{"a":1,"b":[2,3]}"#;
        let shown = BodyShown::of(&exchange("application/json", json));
        assert!(shown.buf.len_lines() > 1, "Pretty is laid out");
        assert_eq!(
            shown.raw_buf.as_ref().map(Buffer::text).as_deref(),
            Some(json)
        );
        assert_eq!(&*shown.raw, json.as_bytes());
        assert!(!shown.plain_cut);

        // Not laid out again: one buffer is both views' text.
        let shown = BodyShown::of(&exchange("text/plain", "plain words"));
        assert_eq!(shown.buf.text(), "plain words");
        assert!(shown.raw_buf.is_none());
        assert_eq!(shown.plain, "plain words");
        assert!(!shown.plain_cut);

        // The plain Preview keeps the first part of a long text.
        let long = "word ".repeat(PREVIEW_CHARS);
        let shown = BodyShown::of(&exchange("text/plain", &long));
        assert_eq!(shown.plain.chars().count(), PREVIEW_CHARS);
        assert!(shown.plain_cut);
        assert!(long.starts_with(&shown.plain));
    }

    #[test]
    fn a_method_has_its_own_colour_and_the_rest_are_muted() {
        // The five that carry meaning are fixed colours, the same in both
        // themes, so a reader picks the verb out before reading the word.
        let th = Theme::dark();
        for m in ["GET", "POST", "PUT", "PATCH", "DELETE"] {
            let c = method_rgb(m).unwrap_or_else(|| panic!("{m} has a colour"));
            assert_eq!(method_colour(&th, m), c, "{m}");
            assert_ne!(c, th.text_muted, "{m} is not the muted fallback");
        }
        // All five differ from one another.
        let mut seen = std::collections::HashSet::new();
        for m in ["GET", "POST", "PUT", "PATCH", "DELETE"] {
            assert!(seen.insert(method_rgb(m).unwrap()), "{m} repeats a colour");
        }
        for m in ["HEAD", "OPTIONS", "TRACE", "WHAT"] {
            assert_eq!(method_rgb(m), None, "{m}");
            assert_eq!(method_colour(&th, m), th.text_muted, "{m}");
        }
    }
}
