//! The message beside the list (`docs/tools/email.md` §3.3, §4.3): the
//! structured header, the header facts, the sub-tabs Text, HTML, Headers,
//! Raw and Attachments, each keeping its own state, and the action row.
//! What is shown is built when the message arrives, not per frame (§7);
//! the raw source and a part are read only when their tab or their Save
//! asks. Nothing of a message is written to disk but what the user saves.

use hs_core::i18n::I18n;
use hs_editor::view::EditorTheme;
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::table::{ColumnSpec, DataTable, TableState};
use hs_ui::theme::Theme;
use hs_ui::tip::TipExt;

use super::list::{addresses_text, size_text};
use crate::provider::{Caps, MailError, Message};
use crate::runner::Read;

/// The sub-tabs of §4.3, in their order.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Sub {
    #[default]
    Text,
    Html,
    Headers,
    Raw,
    Attachments,
}

impl Sub {
    const ALL: [Sub; 5] = [
        Sub::Text,
        Sub::Html,
        Sub::Headers,
        Sub::Raw,
        Sub::Attachments,
    ];
}

/// What the column asks of its tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ask {
    /// Read the message again.
    Retry,
    /// Read the raw source (the Raw tab was opened).
    Raw,
    /// Read a part's bytes for its preview.
    Part(String),
    /// Save the source as `.eml` (a Job, then the save dialog).
    SaveRaw,
    /// Save the attachment at this index of `Message::attachments`.
    SavePart(usize),
    /// The server's rendering, in the Browser activity.
    Browser,
    /// One of the message's links, in the Browser activity.
    OpenLink(String),
}

/// A read-only editor over a text: the HTML source and the raw source.
pub struct Source {
    buf: hs_editor::Buffer,
    cursors: hs_editor::Cursors,
    view: hs_editor::EditorView,
}

impl Source {
    pub fn new(salt: &str, file: &str, text: &str, dark: bool, font_size: f32) -> Source {
        let mut view = hs_editor::EditorView::new(
            egui::Id::new(("email-source", salt.to_string())),
            hs_editor::languages::detect(file),
            dark,
            font_size,
        );
        view.read_only = true;
        Source {
            buf: hs_editor::Buffer::from_text(text),
            cursors: hs_editor::Cursors::single(0),
            view,
        }
    }

    fn show(&mut self, ui: &mut egui::Ui, theme: &Theme, height: f32) {
        let ed = EditorTheme::for_theme(theme);
        ui.allocate_ui(egui::vec2(ui.available_width(), height), |ui| {
            self.view.show(ui, &mut self.buf, &mut self.cursors, &ed)
        });
    }
}

/// Something read on demand.
pub enum Lazy<T> {
    Idle,
    Loading,
    Ready(T),
    Failed(MailError),
}

pub struct MessageView {
    pub id: String,
    /// Asked of the session (a full queue is asked again next frame).
    pub asked: bool,
    pub load: Lazy<()>,
    pub message: Option<Message>,
    /// Share Body with AI: off for every message when it is opened, and
    /// never remembered (§4.6).
    pub share_body: bool,
    /// A verb asked from the palette (Open in Browser, Save .eml), done on
    /// the column's next frame.
    pub queued: Option<Ask>,
    sub: Sub,
    /// The Text tab's text, and whether it was derived from the HTML.
    text: String,
    derived: bool,
    /// The HTML tab: the sanitised preview, the links, the one picked
    /// (for Copy Link), and the source.
    preview: String,
    pub links: Vec<String>,
    pub picked_link: Option<usize>,
    html_source: Option<Source>,
    header_rows: Vec<Vec<String>>,
    header_table: TableState,
    pub raw: Lazy<Source>,
    attach_rows: Vec<Vec<String>>,
    attach_table: TableState,
    /// The picked attachment's preview: its part and its image's URI.
    pub image: Option<(String, Lazy<String>)>,
    dark: bool,
    font_size: f32,
}

impl MessageView {
    pub fn new(id: &str, dark: bool, font_size: f32) -> MessageView {
        MessageView {
            id: id.to_string(),
            asked: false,
            load: Lazy::Loading,
            message: None,
            share_body: false,
            queued: None,
            sub: Sub::Text,
            text: String::new(),
            derived: false,
            preview: String::new(),
            links: Vec::new(),
            picked_link: None,
            html_source: None,
            header_rows: Vec::new(),
            header_table: TableState::default(),
            raw: Lazy::Idle,
            attach_rows: Vec::new(),
            attach_table: TableState::default(),
            image: None,
            dark,
            font_size,
        }
    }

    /// The message arrived (or failed). One for another message is dropped.
    pub fn accept(&mut self, id: &str, r: Result<Read, MailError>, i18n: &I18n) {
        if id != self.id {
            return;
        }
        let (m, headers) = match r {
            Ok(x) => x,
            Err(e) => {
                self.load = Lazy::Failed(e);
                return;
            }
        };
        self.derived = m.text.trim().is_empty() && !m.html.trim().is_empty();
        self.preview = hs_core::html::to_text(&m.html);
        self.text = if self.derived {
            self.preview.clone()
        } else {
            m.text.clone()
        };
        self.links = hs_core::html::links(&m.html);
        self.picked_link = None;
        self.html_source = (!m.html.trim().is_empty())
            .then(|| Source::new(&m.id, "message.html", &m.html, self.dark, self.font_size));
        self.header_rows = headers.into_iter().map(|(k, v)| vec![k, v]).collect();
        self.attach_rows = m
            .attachments
            .iter()
            .map(|a| {
                vec![
                    a.file_name.clone(),
                    a.content_type.clone(),
                    size_text(a.size),
                    if a.inline {
                        i18n.t("email-attach-inline")
                    } else {
                        i18n.t("email-attach-attached")
                    },
                ]
            })
            .collect();
        self.message = Some(m);
        self.load = Lazy::Ready(());
    }

    /// The raw source arrived.
    pub fn accept_raw(&mut self, id: &str, r: Result<Vec<u8>, MailError>) {
        if id != self.id {
            return;
        }
        self.raw = match r {
            Ok(bytes) => Lazy::Ready(Source::new(
                &format!("{id}-raw"),
                "message.eml",
                &String::from_utf8_lossy(&bytes),
                self.dark,
                self.font_size,
            )),
            Err(e) => Lazy::Failed(e),
        };
    }

    /// A part arrived for its preview: its bytes go to egui under a URI
    /// that names the message and the part by id, nothing else.
    pub fn accept_part(
        &mut self,
        ctx: &egui::Context,
        id: &str,
        part: &str,
        r: Result<Vec<u8>, MailError>,
    ) {
        if id != self.id {
            return;
        }
        let Some((want, slot)) = &mut self.image else {
            return;
        };
        if want != part {
            return;
        }
        *slot = match r {
            Ok(bytes) => {
                let uri = format!("bytes://email/{id}/{part}");
                ctx.include_bytes(uri.clone(), bytes);
                Lazy::Ready(uri)
            }
            Err(e) => Lazy::Failed(e),
        };
    }

    /// Forget the preview's image bytes (when the message is left).
    pub fn forget(&self, ctx: &egui::Context) {
        if let Some((_, Lazy::Ready(uri))) = &self.image {
            ctx.forget_image(uri);
        }
    }

    /// The link Copy Link copies: the one picked on the HTML tab.
    pub fn picked(&self) -> Option<&str> {
        self.picked_link
            .and_then(|i| self.links.get(i))
            .map(String::as_str)
    }

    /// Draw the column. `server` names the server in a failure's sentence;
    /// `preview_limit` is Largest Attachment Previewed, in bytes.
    #[allow(clippy::too_many_arguments)] // one call site, the tab's
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        i18n: &I18n,
        caps: Caps,
        [product, server]: [&str; 2],
        colour: egui::Color32,
        preview_limit: u64,
    ) -> Option<Ask> {
        let mut ask = None;
        match &self.load {
            Lazy::Idle | Lazy::Loading => {
                form::centred_row(ui, |ui| {
                    ui.spinner();
                    ui.label(i18n.t("email-reading"));
                });
                return None;
            }
            Lazy::Failed(e) => {
                form::note(ui, theme, ph::WARNING, &e.sentence(i18n, product, server));
                ui.add_space(form::ROW_GAP);
                if form::button(ui, theme, ph::ARROWS_CLOCKWISE, &i18n.t("email-retry")).clicked() {
                    ask = Some(Ask::Retry);
                }
                return ask;
            }
            Lazy::Ready(()) => {}
        }
        let m = self.message.clone()?;
        // The structured header: the subject led by a coloured envelope.
        form::centred_row(ui, |ui| {
            ui.label(egui::RichText::new(ph::ENVELOPE).color(colour).size(18.0));
            ui.add(egui::Label::new(egui::RichText::new(&m.subject).strong().size(16.0)).wrap());
        });
        ui.add_space(form::PANE_GAP);
        ui.separator();
        ui.add_space(form::PANE_GAP);
        let mut facts = vec![
            (i18n.t("email-fact-from"), m.from.shown().to_string()),
            (i18n.t("email-fact-to"), addresses_text(&m.to)),
        ];
        for (key, list) in [
            ("email-fact-cc", &m.cc),
            ("email-fact-bcc", &m.bcc),
            ("email-fact-reply-to", &m.reply_to),
        ] {
            if !list.is_empty() {
                facts.push((i18n.t(key), addresses_text(list)));
            }
        }
        facts.push((
            i18n.t("email-fact-date"),
            m.date
                .map(|d| {
                    d.with_timezone(&chrono::Local)
                        .format("%Y-%m-%d %H:%M:%S")
                        .to_string()
                })
                .unwrap_or_default(),
        ));
        facts.push((i18n.t("email-fact-size"), size_text(m.size)));
        if caps.tags && !m.tags.is_empty() {
            facts.push((i18n.t("email-fact-tags"), m.tags.join(", ")));
        }
        form::detail_table(
            ui,
            theme,
            "email-message-facts",
            facts.iter().map(|(k, v)| (k.as_str(), v.as_str())),
        );
        ui.add_space(form::PANE_GAP);
        // A source that would not decode is shown by its headers and its
        // raw source, with the reason (§4.4).
        if let Some(why) = &m.undecoded {
            form::note(
                ui,
                theme,
                ph::WARNING,
                &i18n.t_args("email-undecoded", &[("reason", why)]),
            );
            ui.add_space(form::PANE_GAP);
        }
        // The sub-tabs; Attachments with its count.
        let names = sub_names(i18n, m.attachments.len());
        let labels: Vec<&str> = names.iter().map(String::as_str).collect();
        let none = [None, None, None, None, None];
        let glyphs = sub_glyphs(theme.accent);
        let current = Sub::ALL.iter().position(|s| *s == self.sub).unwrap_or(0);
        if let Some(i) = hs_ui::tabs::segmented(ui, theme, &labels, &none, &glyphs, current) {
            self.sub = Sub::ALL[i];
        }
        ui.add_space(form::PANE_GAP);
        // The content, above the action row. The row wraps in a narrow
        // column, so the room kept for it is its height on the frame
        // before, one row until it has been drawn (BUG-0124).
        let actions = ui
            .data(|d| d.get_temp::<f32>(actions_height_id()))
            .unwrap_or_else(|| form::field_height(ui));
        let footer = actions + form::ROW_GAP * 2.0 + 4.0;
        let height = (ui.available_height() - footer).max(160.0);
        ui.allocate_ui(egui::vec2(ui.available_width(), height), |ui| {
            ui.set_min_height(height);
            let inner = match self.sub {
                Sub::Text => {
                    self.text_tab(ui, theme, i18n);
                    None
                }
                // Preview, Links and Source are taller together than a
                // short pane: they scroll in the body's room, so the action
                // row under them is never pushed off the pane (BUG-0124).
                Sub::Html => {
                    egui::ScrollArea::vertical()
                        .id_salt("email-html-tab")
                        .max_height(height)
                        .auto_shrink([false, false])
                        .show(ui, |ui| self.html_tab(ui, theme, i18n, height))
                        .inner
                }
                Sub::Headers => {
                    self.headers_tab(ui, theme, i18n);
                    None
                }
                Sub::Raw => self.raw_tab(ui, theme, i18n, [product, server]),
                Sub::Attachments => {
                    self.attachments_tab(ui, theme, i18n, [product, server], preview_limit)
                }
            };
            if inner.is_some() {
                ask = inner;
            }
        });
        ui.add_space(form::ROW_GAP);
        if let Some(a) = self.actions(ui, theme, i18n, caps, &m) {
            ask = Some(a);
        }
        ask
    }

    fn text_tab(&self, ui: &mut egui::Ui, theme: &Theme, i18n: &I18n) {
        if self.text.trim().is_empty() {
            form::note(ui, theme, ph::INFO, &i18n.t("email-no-text"));
            return;
        }
        if self.derived {
            form::hint(ui, theme, &i18n.t("email-text-derived"));
            ui.add_space(form::ROW_GAP);
        }
        form::scroll_well(ui, theme, "email-text", None, |ui| {
            ui.add(egui::Label::new(&self.text).wrap().selectable(true));
        });
    }

    /// `room` is the height the tab has before it scrolls: the source takes
    /// what the preview and the links leave of it.
    fn html_tab(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        i18n: &I18n,
        room: f32,
    ) -> Option<Ask> {
        let top = ui.cursor().top();
        if self.html_source.is_none() {
            form::note(ui, theme, ph::INFO, &i18n.t("email-no-html"));
            return None;
        }
        let mut ask = None;
        form::subsection(ui, theme, &i18n.t("email-html-preview"));
        ui.add_space(form::PANE_GAP);
        form::scroll_well(ui, theme, "email-html-preview", Some(140.0), |ui| {
            ui.add(egui::Label::new(&self.preview).wrap().selectable(true));
        });
        ui.add_space(form::ROW_GAP);
        form::subsection(ui, theme, &i18n.t("email-html-links"));
        ui.add_space(form::PANE_GAP);
        if self.links.is_empty() {
            form::hint(ui, theme, &i18n.t("email-no-links"));
        } else {
            let rows = (self.links.len() as f32).min(4.0);
            let well = rows * (form::field_height(ui) + 4.0) + 8.0;
            form::scroll_well(ui, theme, "email-html-links", Some(well), |ui| {
                for (i, link) in self.links.iter().enumerate() {
                    form::centred_row(ui, |ui| {
                        if form::icon_button(ui, theme, ph::COPY, 14.0, false)
                            .tip(i18n.t("email-link-copy"))
                            .clicked()
                        {
                            ui.ctx().copy_text(link.clone());
                        }
                        if form::icon_button(ui, theme, ph::ARROW_SQUARE_OUT, 14.0, false)
                            .tip(i18n.t("email-link-open"))
                            .clicked()
                        {
                            ask = Some(Ask::OpenLink(link.clone()));
                        }
                        let picked = self.picked_link == Some(i);
                        if form::selectable_label(ui, picked, link)
                            .tip(i18n.t("email-link-pick"))
                            .clicked()
                        {
                            self.picked_link = Some(i);
                        }
                    });
                }
            });
        }
        ui.add_space(form::ROW_GAP);
        form::subsection(ui, theme, &i18n.t("email-html-source"));
        ui.add_space(form::PANE_GAP);
        let height = (room - (ui.cursor().top() - top)).max(120.0);
        if let Some(src) = &mut self.html_source {
            form::well(ui, theme, Some(height), |ui| {
                src.show(ui, theme, height - 8.0)
            });
        }
        ask
    }

    fn headers_tab(&mut self, ui: &mut egui::Ui, theme: &Theme, i18n: &I18n) {
        let columns = [
            ColumnSpec::new(i18n.t("email-col-header"), 200.0),
            ColumnSpec::new(i18n.t("email-col-value"), 420.0),
        ];
        let copy = i18n.t("email-copy-row");
        let empty = i18n.t("email-no-headers");
        DataTable {
            theme,
            columns: &columns,
            rows: &self.header_rows,
            row_height: hs_ui::table::ROW_HEIGHT,
            show_filter: true,
            copy_row_label: &copy,
            built_in_menu: true,
            row_icons: None,
            empty_hint: Some(&empty),
        }
        .show(ui, &mut self.header_table);
    }

    fn raw_tab(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        i18n: &I18n,
        [product, server]: [&str; 2],
    ) -> Option<Ask> {
        match &mut self.raw {
            Lazy::Idle => {
                spinner(ui, i18n);
                Some(Ask::Raw)
            }
            Lazy::Loading => {
                spinner(ui, i18n);
                None
            }
            Lazy::Failed(e) => {
                form::note(ui, theme, ph::WARNING, &e.sentence(i18n, product, server));
                ui.add_space(form::ROW_GAP);
                form::button(ui, theme, ph::ARROWS_CLOCKWISE, &i18n.t("email-retry"))
                    .clicked()
                    .then_some(Ask::Raw)
            }
            Lazy::Ready(src) => {
                let height = ui.available_height().max(120.0);
                form::well(ui, theme, Some(height), |ui| {
                    src.show(ui, theme, height - 8.0)
                });
                None
            }
        }
    }

    fn attachments_tab(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        i18n: &I18n,
        [product, server]: [&str; 2],
        preview_limit: u64,
    ) -> Option<Ask> {
        let Some(m) = &self.message else {
            return None;
        };
        if m.attachments.is_empty() {
            form::note(ui, theme, ph::PAPERCLIP, &i18n.t("email-no-attachments"));
            return None;
        }
        let mut ask = None;
        // The table fits its pane (ui.md): the three short columns keep
        // their width and the name takes what the message column has left,
        // so Disposition is not cut off at the pane's edge.
        let columns = attachment_columns(i18n, ui.available_width());
        let copy = i18n.t("email-copy-row");
        let height = (hs_ui::table::ROW_HEIGHT * (self.attach_rows.len() as f32 + 1.0)
            + hs_ui::table::HEADER_HEIGHT
            + 16.0)
            .min(220.0);
        ui.allocate_ui(egui::vec2(ui.available_width(), height), |ui| {
            DataTable {
                theme,
                columns: &columns,
                rows: &self.attach_rows,
                row_height: hs_ui::table::ROW_HEIGHT,
                show_filter: false,
                copy_row_label: &copy,
                built_in_menu: true,
                row_icons: None,
                empty_hint: None,
            }
            .show(ui, &mut self.attach_table)
        });
        ui.add_space(form::ROW_GAP);
        let Some(i) = self.attach_table.selected else {
            form::hint(ui, theme, &i18n.t("email-attach-pick"));
            return None;
        };
        let a = m.attachments.get(i).cloned()?;
        form::centred_row(ui, |ui| {
            if form::button(ui, theme, ph::DOWNLOAD_SIMPLE, &i18n.t("email-attach-save")).clicked()
            {
                ask = Some(Ask::SavePart(i));
            }
        });
        ui.add_space(form::ROW_GAP);
        if !a.is_image() {
            form::hint(ui, theme, &i18n.t("email-attach-no-preview"));
            return ask;
        }
        if a.size > preview_limit {
            form::hint(ui, theme, &i18n.t("email-attach-too-large"));
            return ask;
        }
        let want = !matches!(&self.image, Some((p, _)) if *p == a.part_id);
        if want {
            self.image = Some((a.part_id.clone(), Lazy::Idle));
        }
        match &mut self.image {
            Some((part, state @ Lazy::Idle)) => {
                *state = Lazy::Loading;
                spinner(ui, i18n);
                ask = Some(Ask::Part(part.clone()));
            }
            Some((_, Lazy::Loading)) => spinner(ui, i18n),
            Some((_, Lazy::Failed(e))) => {
                form::note(ui, theme, ph::WARNING, &e.sentence(i18n, product, server))
            }
            Some((_, Lazy::Ready(uri))) => {
                let w = ui.available_width();
                let h = ui.available_height().max(80.0);
                ui.add(
                    egui::Image::from_uri(uri.clone())
                        .max_size(egui::vec2(w, h))
                        .maintain_aspect_ratio(true),
                );
            }
            None => {}
        }
        ask
    }

    /// The action row (§4.3).
    fn actions(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        i18n: &I18n,
        caps: Caps,
        m: &Message,
    ) -> Option<Ask> {
        let mut ask = None;
        // Each button is added to the row itself (`add_enabled`, never
        // `add_enabled_ui`): a button inside a `Ui` of its own does not
        // move to the next row, it runs past the column (BUG-0124).
        let row = form::centred_row_wrapped(ui, |ui| {
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
            let browser = ui.add_enabled(
                caps.rendered_html && !m.html.trim().is_empty(),
                |ui: &mut egui::Ui| {
                    form::button(
                        ui,
                        theme,
                        ph::ARROW_SQUARE_OUT,
                        &i18n.t("email-open-browser"),
                    )
                },
            );
            let tip = if !caps.rendered_html {
                i18n.t("email-open-browser-none")
            } else if m.html.trim().is_empty() {
                i18n.t("email-open-browser-no-html")
            } else {
                i18n.t("email-open-browser-tip")
            };
            if browser.tip(tip).clicked() {
                ask = Some(Ask::Browser);
            }
            if form::button(ui, theme, ph::DOWNLOAD_SIMPLE, &i18n.t("email-save-eml"))
                .tip(i18n.t("email-save-eml-tip"))
                .clicked()
            {
                ask = Some(Ask::SaveRaw);
            }
            let link = self.picked().map(String::from);
            let copy_link = ui.add_enabled(link.is_some(), |ui: &mut egui::Ui| {
                form::button(ui, theme, ph::LINK, &i18n.t("email-copy-link"))
            });
            if copy_link.tip(i18n.t("email-copy-link-tip")).clicked()
                && let Some(l) = link
            {
                ui.ctx().copy_text(l);
            }
            let id_button = ui.add_enabled(!m.message_id.is_empty(), |ui: &mut egui::Ui| {
                form::button(ui, theme, ph::IDENTIFICATION_CARD, &i18n.t("email-copy-id"))
            });
            if id_button.clicked() {
                ui.ctx().copy_text(m.message_id.clone());
            }
            ui.add_space(form::OPTION_GAP);
            ui.checkbox(&mut self.share_body, i18n.t("email-share-body"))
                .on_hover_text(i18n.t("email-share-body-tip"));
        });
        // What the content above leaves for this row on the next frame.
        let height = row.response.rect.height();
        let before = ui.data(|d| d.get_temp::<f32>(actions_height_id()));
        ui.data_mut(|d| d.insert_temp(actions_height_id(), height));
        if before.is_none_or(|b| (b - height).abs() > 0.5) {
            ui.ctx().request_repaint();
        }
        ask
    }
}

/// Where the action row's height is kept from one frame to the next, for
/// every message of the session alike.
fn actions_height_id() -> egui::Id {
    egui::Id::new("email-message-actions-height")
}

/// The five sub-tabs' labels, Attachments with its count.
fn sub_names(i18n: &I18n, attachments: usize) -> Vec<String> {
    Sub::ALL
        .iter()
        .map(|s| match s {
            Sub::Text => i18n.t("email-sub-text"),
            Sub::Html => i18n.t("email-sub-html"),
            Sub::Headers => i18n.t("email-sub-headers"),
            Sub::Raw => i18n.t("email-sub-raw"),
            Sub::Attachments => i18n.t_args(
                "email-sub-attachments",
                &[("count", &attachments.to_string())],
            ),
        })
        .collect()
}

/// The glyph each sub-tab leads with.
fn sub_glyphs(colour: egui::Color32) -> [Option<(&'static str, egui::Color32)>; 5] {
    [
        Some((ph::TEXT_ALIGN_LEFT, colour)),
        Some((ph::CODE, colour)),
        Some((ph::LIST_BULLETS, colour)),
        Some((ph::FILE_TEXT, colour)),
        Some((ph::PAPERCLIP, colour)),
    ]
}

/// The narrowest the message column may be: its five sub-tabs with glyph
/// and label whole, Attachments counted in two digits, inside the pane's
/// margins (ui.md, "a pane is never narrower than its tabs"; BUG-0124).
pub fn min_width(ui: &egui::Ui, i18n: &I18n) -> f32 {
    let names = sub_names(i18n, 99);
    let labels: Vec<&str> = names.iter().map(String::as_str).collect();
    let glyphs = sub_glyphs(egui::Color32::WHITE);
    hs_ui::tabs::segmented_min_width(ui, &labels, &[], &glyphs) + 2.0 * form::PANE_MARGIN
}

fn spinner(ui: &mut egui::Ui, i18n: &I18n) {
    form::centred_row(ui, |ui| {
        ui.spinner();
        ui.label(i18n.t("email-reading"));
    });
}

/// The Attachments table's columns for a message column `available`
/// wide: Type, Size and Disposition at their own widths, Name with the
/// rest (never under [`ATTACH_NAME_MIN`], where the table scrolls
/// sideways instead).
fn attachment_columns(i18n: &I18n, available: f32) -> [ColumnSpec; 4] {
    let name = (available - ATTACH_FIXED - ATTACH_SLACK).clamp(ATTACH_NAME_MIN, 320.0);
    [
        ColumnSpec::new(i18n.t("email-col-name"), name),
        ColumnSpec::new(i18n.t("email-col-type"), ATTACH_TYPE),
        ColumnSpec::new(i18n.t("email-col-size"), ATTACH_SIZE).numeric(),
        ColumnSpec::new(i18n.t("email-col-disposition"), ATTACH_DISPOSITION),
    ]
}

const ATTACH_TYPE: f32 = 130.0;
const ATTACH_SIZE: f32 = 76.0;
const ATTACH_DISPOSITION: f32 = 104.0;
const ATTACH_FIXED: f32 = ATTACH_TYPE + ATTACH_SIZE + ATTACH_DISPOSITION;
/// The gaps between four columns and the scroll bar's room.
const ATTACH_SLACK: f32 = 44.0;
const ATTACH_NAME_MIN: f32 = 120.0;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::{Address, Attachment};
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    /// ui.md, "a table fits its pane": at the message column's usual
    /// width (about 524 px at the default window) the four columns and
    /// their gaps stay inside it - 220 + 160 + 80 + 90 did not, and cut
    /// Disposition off - and a narrower column keeps a readable Name.
    #[test]
    fn the_attachments_table_fits_the_message_column() {
        let i = I18n::load("en");
        for available in [524.0_f32, 620.0, 900.0] {
            let width: f32 = attachment_columns(&i, available)
                .iter()
                .map(|c| c.width)
                .sum();
            assert!(
                width + ATTACH_SLACK <= available,
                "{width} + gaps in {available}"
            );
        }
        let narrow = attachment_columns(&i, 300.0);
        assert_eq!(narrow[0].width, ATTACH_NAME_MIN);
    }

    fn read() -> Read {
        (
            Message {
                id: "m1".into(),
                message_id: "reset-1@shop.test".into(),
                from: Address {
                    name: "Shop".into(),
                    address: "app@shop.test".into(),
                },
                to: vec![Address {
                    name: String::new(),
                    address: "ada@bench.test".into(),
                }],
                subject: "Reset your password".into(),
                text: String::new(),
                html: r#"<p>Hello <b>Ada</b></p><script>alert(1)</script>
                    <a href="https://shop.test/reset?t=1&amp;u=ada">Reset</a>"#
                    .into(),
                attachments: vec![Attachment {
                    part_id: "2".into(),
                    file_name: "logo.png".into(),
                    content_type: "image/png".into(),
                    size: 120,
                    inline: true,
                    ..Default::default()
                }],
                ..Default::default()
            },
            vec![("Subject".into(), "Reset your password".into())],
        )
    }

    #[test]
    fn a_message_is_laid_out_once_when_it_arrives() {
        let i = I18n::load("en");
        let mut v = MessageView::new("m1", true, 13.0);
        v.accept("m1", Ok(read()), &i);
        assert!(v.derived, "no text part: derived from the HTML");
        assert_eq!(v.text, "Hello Ada\n\nReset");
        assert!(!v.preview.contains("alert") && !v.preview.contains('<'));
        assert_eq!(
            v.links,
            vec!["https://shop.test/reset?t=1&u=ada".to_string()]
        );
        assert_eq!(
            v.header_rows,
            vec![vec![
                "Subject".to_string(),
                "Reset your password".to_string()
            ]]
        );
        assert_eq!(v.attach_rows[0][3], "Inline");
        assert!(!v.share_body, "off for every message when it is opened");
        // An answer for another message is dropped.
        let mut w = MessageView::new("m2", true, 13.0);
        w.accept("m1", Ok(read()), &i);
        assert!(w.message.is_none());
    }

    /// F2 of the FEAT-0149 screen check: the report's preview ran its
    /// blocks into one line. Each block starts a line, a paragraph is set
    /// apart by one blank line, inline markup stays in its line.
    #[test]
    fn the_preview_keeps_the_blocks_apart() {
        let i = I18n::load("en");
        let mut r = read();
        r.0.html = concat!(
            "<html><head><title>T</title></head><body><h1>Weekly report</h1>\n",
            "<p>Orders: <b>42</b></p><p><img src=\"cid:c\" alt=\"chart\"></p>",
            "<p><a href=\"https://bench.test/reports/weekly\">Open the report</a></p>",
            "<ul><li>One</li><li>Two &amp; three</li></ul>Line<br>break</body></html>"
        )
        .into();
        let mut v = MessageView::new("m1", true, 13.0);
        v.accept("m1", Ok(r), &i);
        assert_eq!(
            v.preview,
            "Weekly report\n\nOrders: 42\n\nOpen the report\n\n• One\n• Two & three\n\nLine\nbreak"
        );
        assert_eq!(v.text, v.preview, "the derived text reads the same");
    }

    fn harness(v: MessageView, caps: Caps) -> Harness<'static, (MessageView, Option<Ask>)> {
        harness_sized(v, caps, egui::vec2(900.0, 900.0))
    }

    fn harness_sized(
        v: MessageView,
        caps: Caps,
        size: egui::Vec2,
    ) -> Harness<'static, (MessageView, Option<Ask>)> {
        let i18n = I18n::load("en");
        let mut fonts_ready = false;
        Harness::builder().with_size(size).build_ui_state(
            move |ui, st: &mut (MessageView, Option<Ask>)| {
                if !fonts_ready {
                    // The app's fonts, as it installs them at start-up: the
                    // HTML tab's source draws in the "hs-editor" family, and
                    // the widths measured here are then the app's own.
                    hs_ui::icons::install_fonts(ui.ctx());
                    fonts_ready = true;
                    return;
                }
                let theme = Theme::dark();
                if let Some(a) = st.0.show(
                    ui,
                    &theme,
                    &i18n,
                    caps,
                    ["Mailpit", "127.0.0.1:8025"],
                    egui::Color32::GREEN,
                    5 * 1024 * 1024,
                ) {
                    st.1 = Some(a);
                }
            },
            (v, None),
        )
    }

    /// The header facts, the five sub-tabs and the action row; a server
    /// with no rendered-HTML address draws Open in Browser disabled.
    #[test]
    fn the_column_shows_the_facts_the_tabs_and_the_actions() {
        let i = I18n::load("en");
        let mut v = MessageView::new("m1", true, 13.0);
        v.accept("m1", Ok(read()), &i);
        let mut h = harness(v, crate::provider::Product::Mailpit.caps());
        h.run();
        for label in [
            "Reset your password",
            "app@shop.test",
            "ada@bench.test",
            "Open in Browser",
            "Save .eml",
            "Copy Link",
            "Copy Message ID",
            "Share Body with AI",
        ] {
            assert!(h.query_by_label_contains(label).is_some(), "{label}");
        }
        assert!(
            h.query_by_label_contains("derived with the tags stripped")
                .is_some(),
            "the Text tab says its text is derived"
        );
        h.get_by_label_contains("Open in Browser").click();
        h.run();
        assert_eq!(h.state().1, Some(Ask::Browser));
        let mut v = MessageView::new("m1", true, 13.0);
        v.accept("m1", Ok(read()), &i);
        let mut h = harness(v, crate::provider::Product::MailHog.caps());
        h.run();
        h.get_by_label_contains("Open in Browser").click();
        h.run();
        assert_eq!(
            h.state().1,
            None,
            "disabled where the server has no rendering"
        );
    }

    /// BUG-0124, seen at the smallest window: Copy Message ID ran past the
    /// column's right edge and the wrapped Share Body with AI sat on the
    /// pane's bottom edge. At the column's usual width every action is
    /// inside the column, on as many rows as it takes, with room below.
    #[test]
    fn the_action_row_wraps_inside_the_message_column() {
        let i = I18n::load("en");
        let size = egui::vec2(524.0, 620.0);
        for product in [
            crate::provider::Product::Mailpit,
            crate::provider::Product::MailHog,
        ] {
            let mut v = MessageView::new("m1", true, 13.0);
            v.accept("m1", Ok(read()), &i);
            let mut h = harness_sized(v, product.caps(), size);
            h.run();
            let margin = h.get_by_label_contains("Open in Browser").rect().left();
            for label in [
                "Open in Browser",
                "Save .eml",
                "Copy Link",
                "Copy Message ID",
                "Share Body with AI",
            ] {
                let r = h.get_by_label_contains(label).rect();
                assert!(
                    r.right() <= size.x - margin + 0.5,
                    "{label} runs past the column: {r:?}"
                );
                assert!(
                    r.bottom() + form::ROW_GAP <= size.y,
                    "{label} sits on the pane's bottom edge: {r:?}"
                );
            }
        }
    }

    /// The HTML tab's preview, links and source are taller together than
    /// a short pane; they scroll in the body's room and the action row
    /// stays on screen under them.
    #[test]
    fn the_html_tab_scrolls_above_the_action_row_in_a_short_pane() {
        let i = I18n::load("en");
        let size = egui::vec2(690.0, 560.0);
        let mut v = MessageView::new("m1", true, 13.0);
        v.accept("m1", Ok(read()), &i);
        v.sub = Sub::Html;
        let mut h = harness_sized(v, crate::provider::Product::Mailpit.caps(), size);
        h.run();
        for label in ["Open in Browser", "Copy Message ID", "Share Body with AI"] {
            let r = h.get_by_label_contains(label).rect();
            assert!(
                r.bottom() + form::ROW_GAP <= size.y,
                "{label} is pushed off the pane: {r:?}"
            );
        }
    }

    #[test]
    fn a_failure_is_said_and_can_be_retried() {
        let mut v = MessageView::new("m1", true, 13.0);
        v.load = Lazy::Failed(MailError::Refused);
        let mut h = harness(v, crate::provider::Product::Mailpit.caps());
        h.run();
        assert!(
            h.query_by_label(
                "Mailpit at 127.0.0.1:8025 did not answer: the connection was refused."
            )
            .is_some()
        );
        h.get_by_label_contains("Retry").click();
        h.run();
        assert_eq!(h.state().1, Some(Ask::Retry));
    }
}
