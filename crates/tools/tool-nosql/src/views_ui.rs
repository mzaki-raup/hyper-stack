//! The Views tab of a CouchDB connection and its dialog
//! (docs/tools/nosql.md, *CouchDB views*, FEAT-0213).

use hs_core::Services;
use hs_editor::view::EditorTheme;
use hs_editor::{Buffer, Cursors, EditorView, languages};
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::table::{ColumnSpec, DataTable, TableState};
use hs_ui::theme::Theme;
use hs_ui::tip::TipExt;

use crate::couch_run::{CouchCmd, CouchShared, ViewRef};
use crate::index_ui::Answer;
use crate::runner::Load;
use crate::views::{self, Design, View, ViewPage, ViewQuery};

/// The server's own reduce functions.
const BUILT_IN: [&str; 4] = ["_sum", "_count", "_stats", "_approx_count_distinct"];

const NEW_MAP: &str = "function (doc) {\n  emit(doc._id, 1);\n}";
const NEW_REDUCE: &str = "function (keys, values, rereduce) {\n  return sum(values);\n}";

/// What the tab asks of the tool, which has the session and the dialogs.
pub enum Ask {
    Send(CouchCmd),
    Cancel,
    New,
    Edit(Design, View),
    Delete(Design, View),
}

pub struct ViewsTab {
    pub picked: Option<ViewRef>,
    query: ViewQuery,
    table: TableState,
    seen_run: u64,
    /// The rows as the table draws them, made once per answer.
    rows: Vec<Vec<String>>,
    /// The document of the clicked row.
    open: Option<String>,
    doc_text: Option<String>,
}

impl Default for ViewsTab {
    fn default() -> Self {
        Self {
            picked: None,
            query: ViewQuery {
                limit: 50,
                ..Default::default()
            },
            table: TableState::default(),
            seen_run: 0,
            rows: Vec::new(),
            open: None,
            doc_text: None,
        }
    }
}

impl ViewsTab {
    /// Show this view, and give what reads it. Another view's keys mean
    /// nothing to it, so the query starts afresh.
    pub fn pick(&mut self, view: ViewRef, has_reduce: bool) -> CouchCmd {
        let limit = self.query.limit;
        *self = Self {
            picked: Some(view),
            seen_run: self.seen_run,
            ..Default::default()
        };
        self.query.limit = limit;
        self.run(has_reduce).expect("just picked")
    }

    fn run(&mut self, has_reduce: bool) -> Option<CouchCmd> {
        self.open = None;
        self.doc_text = None;
        Some(CouchCmd::Query {
            view: self.picked.clone()?,
            query: self.query.clone(),
            has_reduce,
        })
    }

    /// `refusal`: why nothing may be written, in words.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        s: &Services,
        shared: &CouchShared,
        db: &str,
        refusal: Option<&str>,
    ) -> Option<Ask> {
        if self.picked.as_ref().is_some_and(|p| p.db != db) {
            self.picked = None;
        }
        let designs = match shared.designs.get(db) {
            Some(Load::Ready(d)) => d.as_slice(),
            _ => &[],
        };
        // A view that is gone from the server is no longer picked.
        let found = self.picked.as_ref().and_then(|p| {
            let d = designs.iter().find(|d| d.name == p.design)?;
            Some((d, d.views.iter().find(|v| v.name == p.view)?))
        });
        let has_reduce = found.is_some_and(|(_, v)| !v.reduce.is_empty());
        let page = found
            .filter(|_| shared.page_of == self.picked)
            .map(|_| &shared.page);
        self.take(shared, page);
        let mut ask = None;
        ui.add_space(form::PANE_GAP);
        hs_ui::toolbar::sub_strip(ui, |ui| {
            let why = |r: egui::Response, tip: &str| {
                let text = refusal.map_or_else(|| s.t(tip), str::to_string);
                r.tip_disabled(text.clone()).tip(text)
            };
            let on = refusal.is_none();
            let editable = found.filter(|(d, _)| d.javascript && on);
            let r =
                hs_ui::toolbar::btn_enabled(ui, theme, on, ph::PLUS_SQUARE, &s.t("nosql-view-new"));
            if why(r, "nosql-view-new-tip").clicked() {
                ask = Some(Ask::New);
            }
            let some = editable.is_some();
            let r = hs_ui::toolbar::btn_enabled(
                ui,
                theme,
                some,
                ph::PENCIL_SIMPLE,
                &s.t("nosql-view-edit"),
            );
            if why(r, "nosql-view-edit-tip").clicked()
                && let Some((d, v)) = editable
            {
                ask = Some(Ask::Edit(d.clone(), v.clone()));
            }
            let r =
                hs_ui::toolbar::btn_enabled(ui, theme, some, ph::TRASH, &s.t("nosql-view-delete"));
            if why(r, "nosql-view-delete-tip").clicked()
                && let Some((d, v)) = editable
            {
                ask = Some(Ask::Delete(d.clone(), v.clone()));
            }
            if hs_ui::toolbar::btn(ui, theme, ph::ARROWS_CLOCKWISE, &s.t("nosql-view-reload"))
                .clicked()
            {
                ask = Some(Ask::Send(CouchCmd::Designs { db: db.into() }));
            }
        });
        ui.add_space(form::PANE_GAP);
        if found.is_none() {
            match shared.designs.get(db) {
                Some(Load::Failed(e)) => {
                    form::note(ui, theme, ph::WARNING, &hs_core::fmt::sentence(e))
                }
                Some(Load::Ready(d)) if d.iter().all(|d| d.views.is_empty()) => {
                    form::hint(ui, theme, &s.t("nosql-views-none"))
                }
                Some(Load::Ready(_)) => form::hint(ui, theme, &s.t("nosql-views-pick")),
                _ => {
                    ui.spinner();
                }
            }
            return ask;
        }
        let more = page.and_then(Load::ready).is_some_and(|p| p.more);
        let reading = matches!(page, Some(Load::Loading));
        if let Some(a) = self.query_rows(ui, theme, s, has_reduce, more, reading) {
            ask = Some(a);
        }
        ui.add_space(form::PANE_GAP);
        match page {
            Some(Load::Ready(p)) => {
                if let Some(cmd) = self.answer(ui, theme, s, p, shared, db) {
                    ask = Some(Ask::Send(cmd));
                }
            }
            Some(Load::Failed(e)) if e == crate::runner::CANCELLED => {
                form::hint(ui, theme, &s.t("nosql-view-cancelled"))
            }
            Some(Load::Failed(e)) => form::note(ui, theme, ph::WARNING, &hs_core::fmt::sentence(e)),
            _ => form::hint(ui, theme, &s.t("nosql-view-reading")),
        }
        ask
    }

    /// Make the table's rows and the document's text once per answer.
    fn take(&mut self, shared: &CouchShared, page: Option<&Load<std::sync::Arc<ViewPage>>>) {
        if shared.page_run != self.seen_run {
            self.seen_run = shared.page_run;
            self.table = TableState::default();
            self.rows = page
                .and_then(Load::ready)
                .map(|p| {
                    p.rows
                        .iter()
                        .map(|r| {
                            vec![
                                r.id.clone().unwrap_or_default(),
                                crate::flatten::scalar(&r.key),
                                crate::flatten::scalar(&r.value),
                            ]
                        })
                        .collect()
                })
                .unwrap_or_default();
        }
        if self.open.is_some() && self.doc_text.is_none() {
            self.doc_text = shared.doc.ready().map(crate::flatten::pretty);
        }
    }

    fn query_rows(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        s: &Services,
        has_reduce: bool,
        more: bool,
        reading: bool,
    ) -> Option<Ask> {
        let mut run = false;
        let mut cancel = false;
        form::centred_row_wrapped(ui, |ui| {
            for (key, text, hint) in [
                ("nosql-view-key", &mut self.query.key, "\"open\""),
                ("nosql-view-start", &mut self.query.start, "[\"a\", 1]"),
                ("nosql-view-end", &mut self.query.end, "[\"a\", {}]"),
            ] {
                hs_ui::toolbar::label(ui, s.t(key));
                let r = ui.add(
                    form::line_edit(text)
                        .font(egui::TextStyle::Monospace)
                        .hint_text(hint)
                        .desired_width(170.0),
                );
                run |= r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                ui.add_space(form::PANE_GAP);
            }
        });
        ui.add_space(form::PANE_GAP);
        form::centred_row_wrapped(ui, |ui| {
            let label = format!("{} {}", ph::PLAY, s.t("nosql-run"));
            run |= form::primary_button(ui, theme, &label).clicked();
            ui.add_space(form::OPTION_GAP);
            if has_reduce {
                run |= ui
                    .checkbox(&mut self.query.reduce, s.t("nosql-view-reduce"))
                    .tip(s.t("nosql-view-reduce-tip"))
                    .changed();
                ui.add_space(form::OPTION_GAP);
                if self.query.reduce {
                    run |= ui
                        .checkbox(&mut self.query.group, s.t("nosql-view-group"))
                        .tip(s.t("nosql-view-group-tip"))
                        .changed();
                    ui.add_space(form::OPTION_GAP);
                }
            }
            run |= ui
                .checkbox(&mut self.query.descending, s.t("nosql-view-descending"))
                .changed();
            ui.add_space(form::OPTION_GAP);
            hs_ui::toolbar::label(ui, s.t("nosql-limit"));
            ui.add(hs_ui::scroll::Wheel(
                egui::DragValue::new(&mut self.query.limit).range(1..=1_000),
            ));
        });
        // Anything but the two below starts at the first page.
        if run {
            self.query.skip = 0;
        }
        ui.add_space(form::PANE_GAP);
        form::centred_row_wrapped(ui, |ui| {
            let step = self.query.limit.max(1);
            let back = self.query.skip > 0 && !reading;
            if ui
                .add_enabled(back, |ui: &mut egui::Ui| {
                    form::button(ui, theme, ph::CARET_LEFT, &s.t("nosql-previous-page"))
                })
                .clicked()
            {
                self.query.skip = (self.query.skip - step).max(0);
                run = true;
            }
            if ui
                .add_enabled(more && !reading, |ui: &mut egui::Ui| {
                    form::button(ui, theme, ph::CARET_RIGHT, &s.t("nosql-next-page"))
                })
                .clicked()
            {
                self.query.skip += step;
                run = true;
            }
            if reading {
                ui.spinner();
                cancel = form::button(ui, theme, ph::X, &s.t("cancel"))
                    .tip(s.t("nosql-view-cancel-tip"))
                    .clicked();
            }
        });
        if cancel {
            return Some(Ask::Cancel);
        }
        run.then(|| self.run(has_reduce)).flatten().map(Ask::Send)
    }

    /// The rows, and the clicked one's document beside them.
    fn answer(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        s: &Services,
        page: &ViewPage,
        shared: &CouchShared,
        db: &str,
    ) -> Option<CouchCmd> {
        let mut cmd = None;
        if let Some(id) = self.open.clone() {
            let mut close = false;
            egui::Panel::right("nosql-view-doc")
                .resizable(true)
                .default_size(380.0)
                .min_size(240.0)
                .show(ui, |ui| {
                    // A heading, a rule, the document with its picture, a
                    // rule, as S3's preview has them.
                    let rule = |ui: &mut egui::Ui| {
                        ui.add_space(form::PANE_GAP);
                        ui.separator();
                        ui.add_space(form::PANE_GAP);
                    };
                    form::centred_row(ui, |ui| {
                        let title = format!("{} {}", ph::EYE, s.t("nosql-view-col-doc"));
                        ui.label(egui::RichText::new(title).strong());
                        close = ui.button(ph::X).tip(s.t("nosql-view-doc-close")).clicked();
                    });
                    rule(ui);
                    let material = s.settings.read().appearance.material_icons("nosql");
                    form::centred_row(ui, |ui| {
                        if material {
                            let picture = hs_ui::fileicons::for_file("document.json");
                            ui.add(
                                egui::Image::new(picture).fit_to_exact_size(egui::vec2(18.0, 18.0)),
                            );
                        } else {
                            ui.label(egui::RichText::new(ph::FILE).color(theme.text_muted));
                        }
                        ui.add(egui::Label::new(&id).truncate());
                    });
                    rule(ui);
                    match (&self.doc_text, &shared.doc) {
                        (Some(text), _) => {
                            let mut text = text.as_str();
                            egui::ScrollArea::both()
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    ui.add(
                                        egui::TextEdit::multiline(&mut text)
                                            .code_editor()
                                            .frame(egui::Frame::NONE)
                                            .desired_width(f32::INFINITY),
                                    );
                                });
                        }
                        (None, Load::Failed(e)) => {
                            form::note(ui, theme, ph::WARNING, &hs_core::fmt::sentence(e))
                        }
                        _ => {
                            ui.spinner();
                        }
                    }
                });
            if close {
                self.open = None;
            }
        }
        let shown = page.rows.len().to_string();
        let text = match page.total {
            Some(n) => s.i18n.t_args(
                "nosql-view-summary",
                &[("shown", &shown), ("total", &n.to_string())],
            ),
            None => s.i18n.t_args("nosql-view-reduced", &[("shown", &shown)]),
        };
        ui.label(egui::RichText::new(text).color(theme.text_muted));
        ui.add_space(form::PANE_GAP);
        let columns = [
            ColumnSpec::new(s.t("nosql-view-col-doc"), 200.0),
            ColumnSpec::new(s.t("nosql-view-col-key"), 240.0),
            ColumnSpec::new(s.t("nosql-view-col-value"), 260.0),
        ];
        let empty = s.t("nosql-view-no-rows");
        let table = DataTable {
            theme,
            columns: &columns,
            rows: &self.rows,
            row_height: hs_ui::table::row_height(),
            show_filter: false,
            copy_row_label: &s.t("nosql-copy-row"),
            built_in_menu: true,
            row_icons: None,
            empty_hint: Some(&empty),
        };
        let before = self.table.selected;
        let r = ui
            .push_id("nosql-view-rows", |ui| table.show(ui, &mut self.table))
            .inner;
        if let Some(text) = r.copied {
            ui.ctx().copy_text(text);
        }
        if self.table.selected != before
            && let Some(id) = self
                .table
                .selected
                .and_then(|i| page.rows.get(i))
                .and_then(|r| r.id.clone())
        {
            self.doc_text = None;
            self.open = Some(id.clone());
            cmd = Some(CouchCmd::Doc { db: db.into(), id });
        }
        cmd
    }
}

/// A function's text in the editor engine.
struct Code {
    buf: Buffer,
    cursors: Cursors,
    view: EditorView,
}

impl Code {
    fn new(s: &Services, text: &str) -> Self {
        let st = s.settings.read();
        let mut view = EditorView::new(
            egui::Id::new(("nosql-view-code", hs_core::new_id())),
            languages::by_extension("js"),
            Theme::from_settings(&st.appearance).dark,
            st.editor.font_size,
        );
        view.right_click_copy_paste = st.editor.right_click_copy_paste;
        Self {
            buf: Buffer::from_text(text),
            cursors: Cursors::default(),
            view,
        }
    }

    fn show(&mut self, ui: &mut egui::Ui, theme: &Theme, height: f32) {
        let ed = EditorTheme::for_theme(theme);
        form::well(ui, theme, Some(height), |ui| {
            self.view.show(ui, &mut self.buf, &mut self.cursors, &ed)
        });
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Reduce {
    None,
    BuiltIn(&'static str),
    Function,
}

/// New View and Edit View.
pub(crate) struct ViewForm {
    pub db: String,
    /// The design document as it was read; `None` for a new view, whose
    /// document is looked up by its name when it is saved.
    design: Option<Design>,
    was: Option<String>,
    design_name: String,
    name: String,
    map: Code,
    reduce: Reduce,
    function: Code,
    error: Option<String>,
}

impl ViewForm {
    pub fn new(s: &Services, db: String, design_name: String) -> Self {
        Self {
            db,
            design: None,
            was: None,
            design_name,
            name: String::new(),
            map: Code::new(s, NEW_MAP),
            reduce: Reduce::None,
            function: Code::new(s, NEW_REDUCE),
            error: None,
        }
    }

    pub fn edit(s: &Services, db: String, design: Design, view: View) -> Self {
        let built_in = BUILT_IN.iter().find(|b| **b == view.reduce.trim());
        let (reduce, text) = match built_in {
            _ if view.reduce.trim().is_empty() => (Reduce::None, NEW_REDUCE),
            Some(b) => (Reduce::BuiltIn(b), NEW_REDUCE),
            None => (Reduce::Function, view.reduce.as_str()),
        };
        Self {
            function: Code::new(s, text),
            map: Code::new(s, &view.map),
            reduce,
            db,
            design_name: design.name.clone(),
            was: Some(view.name.clone()),
            name: view.name,
            design: Some(design),
            error: None,
        }
    }

    pub fn saved_as(&self) -> ViewRef {
        ViewRef {
            db: self.db.clone(),
            design: self.design_name.trim().into(),
            view: self.name.trim().into(),
        }
    }

    pub fn has_reduce(&self) -> bool {
        match &self.reduce {
            Reduce::None => false,
            Reduce::BuiltIn(_) => true,
            Reduce::Function => !self.function.buf.text().trim().is_empty(),
        }
    }

    pub fn failed(&mut self, error: String) {
        self.error = Some(error);
    }

    /// The write, or what stands in its way.
    pub fn command(&mut self, designs: &[Design]) -> Option<CouchCmd> {
        self.error = None;
        let at = self.saved_as();
        let base = self
            .design
            .as_ref()
            .or_else(|| designs.iter().find(|d| d.name == at.design));
        let view = View {
            name: at.view,
            map: self.map.buf.text(),
            reduce: match &self.reduce {
                Reduce::None => String::new(),
                Reduce::BuiltIn(b) => (*b).into(),
                Reduce::Function => self.function.buf.text(),
            },
        };
        match views::with_view(base, &at.design, self.was.as_deref(), &view) {
            Ok(doc) => Some(CouchCmd::SaveDesign {
                rev: base.map(|d| d.rev.clone()).unwrap_or_default(),
                db: at.db,
                design: at.design,
                doc: Some(doc),
            }),
            Err(e) => {
                self.error = Some(e.to_string());
                None
            }
        }
    }

    pub fn show(
        &mut self,
        ctx: &egui::Context,
        s: &Services,
        theme: &Theme,
        designs: &[Design],
        busy: bool,
    ) -> Answer {
        let mut answer = Answer::Open;
        let new = self.was.is_none();
        egui::Modal::new(egui::Id::new(("nosql-view-form", new))).show(ctx, |ui| {
            ui.set_width(680.0);
            ui.heading(s.t(if new {
                "nosql-view-new"
            } else {
                "nosql-view-edit"
            }));
            ui.add_space(form::ROW_GAP);
            let room = (ctx.content_rect().height() - 220.0).max(160.0);
            egui::ScrollArea::vertical()
                .max_height(room)
                .show(ui, |ui| self.fields(ui, s, theme, designs));
            let (design, name) = (self.design_name.trim(), self.name.trim());
            let ok = views::name_ok(design) && views::name_ok(name);
            // Always there, so the buttons do not move as the form fills.
            let hint = if ok || (design.is_empty() || name.is_empty()) {
                " ".to_string()
            } else {
                s.t("nosql-view-bad-name")
            };
            ui.add_space(form::ROW_GAP);
            match &self.error {
                Some(e) => {
                    let text = hs_core::fmt::sentence(e);
                    ui.add(egui::Label::new(egui::RichText::new(text).color(theme.error)).wrap());
                }
                None => form::hint(ui, theme, &hint),
            }
            ui.add_space(form::ROW_GAP);
            hs_ui::dialog::button_row(ui, |ui| {
                let label = format!("{} {}", ph::FLOPPY_DISK, s.t("save"));
                if ui
                    .add_enabled(ok && !busy, |ui: &mut egui::Ui| {
                        form::primary_button(ui, theme, &label)
                    })
                    .clicked()
                {
                    answer = Answer::Create;
                }
                if form::button(ui, theme, ph::X, &s.t("cancel")).clicked() {
                    answer = Answer::Cancel;
                }
                if busy {
                    ui.spinner();
                }
            });
        });
        answer
    }

    fn fields(&mut self, ui: &mut egui::Ui, s: &Services, theme: &Theme, designs: &[Design]) {
        form::field_grid(ui, "nosql-view-form", |ui| {
            form::label(ui, &s.t("nosql-view-design"));
            if self.was.is_some() {
                ui.label(&self.design_name);
                ui.end_row();
            } else {
                let known: Vec<String> = designs
                    .iter()
                    .filter(|d| d.javascript)
                    .map(|d| d.name.clone())
                    .collect();
                form::pick_field(ui, theme, &mut self.design_name, &known, "orders");
                ui.end_row();
                form::row_hint(ui, theme, &s.t("nosql-view-design-hint"));
            }
            form::label(ui, &s.t("nosql-view-name"));
            form::text_field(ui, &mut self.name, "by_status");
            ui.end_row();
        });
        ui.add_space(form::ROW_GAP);
        ui.label(s.t("nosql-view-map"));
        ui.add_space(form::ROW_GAP);
        self.map.show(ui, theme, 170.0);
        ui.add_space(form::ROW_GAP);
        form::field_grid(ui, "nosql-view-reduce", |ui| {
            form::label(ui, &s.t("nosql-view-reduce"));
            let word = |r: &Reduce| match r {
                Reduce::None => s.t("nosql-view-reduce-none"),
                Reduce::BuiltIn(b) => (*b).to_string(),
                Reduce::Function => s.t("nosql-view-reduce-function"),
            };
            egui::ComboBox::from_id_salt("nosql-view-reduce-pick")
                .width(form::FIELD_MIN_WIDTH)
                .selected_text(word(&self.reduce))
                .show_ui(ui, |ui| {
                    let all = std::iter::once(Reduce::None)
                        .chain(BUILT_IN.map(Reduce::BuiltIn))
                        .chain([Reduce::Function]);
                    for r in all {
                        let text = word(&r);
                        form::selectable_value(ui, &mut self.reduce, r, text);
                    }
                });
            ui.end_row();
        });
        if self.reduce == Reduce::Function {
            ui.add_space(form::ROW_GAP);
            self.function.show(ui, theme, 110.0);
        }
    }
}

/// A view waiting for a yes before it is deleted.
pub(crate) struct ViewDrop {
    pub db: String,
    pub design: Design,
    pub view: View,
}

impl ViewDrop {
    pub fn command(&self) -> Result<CouchCmd, crate::store::Error> {
        Ok(CouchCmd::SaveDesign {
            db: self.db.clone(),
            design: self.design.name.clone(),
            rev: self.design.rev.clone(),
            doc: views::without_view(&self.design, &self.view.name)?,
        })
    }

    pub fn show(&self, ctx: &egui::Context, s: &Services, theme: &Theme) -> Answer {
        let mut answer = Answer::Open;
        egui::Modal::new(egui::Id::new("nosql-view-drop")).show(ctx, |ui| {
            ui.set_width(460.0);
            ui.heading(s.t("nosql-view-delete"));
            ui.add_space(form::ROW_GAP);
            let name = format!("{}/{}", self.design.name, self.view.name);
            let body = s.i18n.t_args(
                "nosql-view-delete-body",
                &[("name", &name), ("db", &self.db)],
            );
            ui.add(egui::Label::new(body).wrap());
            ui.add_space(form::ROW_GAP);
            hs_ui::dialog::button_row(ui, |ui| {
                let label = format!("{} {}", ph::TRASH, s.t("nosql-view-delete"));
                if form::danger_button(ui, theme, &label).clicked() {
                    answer = Answer::Create;
                }
                if form::button(ui, theme, ph::X, &s.t("cancel")).clicked() {
                    answer = Answer::Cancel;
                }
            });
        });
        answer
    }
}
