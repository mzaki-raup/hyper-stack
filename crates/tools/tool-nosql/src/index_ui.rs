//! The New Index and Drop dialogs of the Indexes tab
//! (docs/tools/nosql.md, the FEAT-0207 addendum).

use hs_core::Services;
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::table::EditColumn;
use hs_ui::theme::Theme;

use crate::indexes::{IndexField, IndexSpec, Problem};
use crate::store::{ContainerRef, StoreKind};

/// The New Index form while it is open.
pub(crate) struct IndexForm {
    pub kind: StoreKind,
    pub container: ContainerRef,
    pub spec: IndexSpec,
    /// Expire documents, and after how many seconds as typed.
    expire: bool,
    ttl: String,
    /// The fields of the documents on screen, to pick from.
    known: Vec<String>,
    /// What the server said to the last Create.
    pub error: Option<String>,
}

pub(crate) enum Answer {
    Open,
    Cancel,
    Create,
}

impl IndexForm {
    pub fn new(kind: StoreKind, container: ContainerRef, known: Vec<String>) -> Self {
        Self {
            kind,
            container,
            spec: IndexSpec {
                fields: vec![IndexField::default()],
                ..Default::default()
            },
            expire: false,
            ttl: "3600".into(),
            known,
            error: None,
        }
    }

    /// Take the typed seconds into the spec; false for what is no number.
    fn take_ttl(&mut self) -> bool {
        self.spec.ttl_secs = None;
        if !self.expire {
            return true;
        }
        self.spec.ttl_secs = self.ttl.trim().parse().ok();
        self.spec.ttl_secs.is_some()
    }

    pub fn show(&mut self, ctx: &egui::Context, s: &Services, theme: &Theme, busy: bool) -> Answer {
        let mut answer = Answer::Open;
        // One modal per store: each form has its own height (BUG-0136).
        let id = egui::Id::new(("nosql-new-index", self.kind.label()));
        egui::Modal::new(id).show(ctx, |ui| {
            ui.set_width(600.0);
            ui.heading(s.t("nosql-index-new"));
            form::hint(
                ui,
                theme,
                &s.i18n.t_args(
                    "nosql-index-new-hint",
                    &[("container", &self.container.display())],
                ),
            );
            ui.add_space(form::ROW_GAP);
            let ttl_ok = self.take_ttl();
            let made = self.spec.preview(self.kind, &self.container);
            let room = (ctx.content_rect().height() - 220.0).max(160.0);
            egui::ScrollArea::vertical()
                .max_height(room)
                .show(ui, |ui| self.fields(ui, s, theme, &made, ttl_ok));
            ui.add_space(form::ROW_GAP);
            hs_ui::dialog::button_row(ui, |ui| {
                let label = format!("{} {}", ph::PLUS_SQUARE, s.t("nosql-index-create"));
                let ready = made.is_ok() && ttl_ok && !busy;
                if ui
                    .add_enabled(ready, |ui: &mut egui::Ui| {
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

    fn fields(
        &mut self,
        ui: &mut egui::Ui,
        s: &Services,
        theme: &Theme,
        made: &Result<String, Problem>,
        ttl_ok: bool,
    ) {
        let cql = self.kind == StoreKind::Cassandra;
        form::field_grid(ui, "nosql-index-name", |ui| {
            form::label(ui, &s.t("nosql-index-name"));
            form::text_field(ui, &mut self.spec.name, &s.t("nosql-index-name-auto"));
            ui.end_row();
            if cql {
                form::label(ui, &s.t("nosql-index-column"));
                form::pick_field(
                    ui,
                    theme,
                    &mut self.spec.fields[0].name,
                    &self.known,
                    "status",
                );
                ui.end_row();
            }
        });
        ui.add_space(form::ROW_GAP);
        if !cql {
            self.field_table(ui, s, theme);
            ui.add_space(form::ROW_GAP);
            if form::button(ui, theme, ph::PLUS_SQUARE, &s.t("nosql-index-add-field")).clicked() {
                self.spec.fields.push(IndexField::default());
            }
            ui.add_space(form::ROW_GAP);
        }
        if self.kind == StoreKind::Mongo {
            form::checkbox_with_description(
                ui,
                &mut self.spec.unique,
                &s.t("nosql-index-unique"),
                &s.t("nosql-index-unique-hint"),
            );
            form::checkbox_with_description(
                ui,
                &mut self.spec.sparse,
                &s.t("nosql-index-sparse"),
                &s.t("nosql-index-sparse-hint"),
            );
            form::checkbox_with_description(
                ui,
                &mut self.expire,
                &s.t("nosql-index-ttl"),
                &s.t("nosql-index-ttl-hint"),
            );
            if self.expire {
                form::field_grid(ui, "nosql-index-ttl", |ui| {
                    form::sub_label(ui, &s.t("nosql-index-ttl-secs"));
                    form::text_field(ui, &mut self.ttl, "3600");
                    ui.end_row();
                });
                if !ttl_ok {
                    ui.colored_label(theme.error, s.t("nosql-index-ttl-number"));
                }
                ui.add_space(form::ROW_GAP);
            }
        }
        if !cql {
            ui.label(s.t("nosql-index-partial"));
            form::code_field_width(ui, &mut self.spec.partial, 2, ui.available_width());
            form::hint(
                ui,
                theme,
                &s.i18n.t_args(
                    "nosql-index-partial-hint",
                    &[("example", self.kind.filter_example())],
                ),
            );
            ui.add_space(form::ROW_GAP);
        }
        // Always there and always as tall, so the form does not move under
        // the pointer when the first field is typed.
        ui.label(s.t("nosql-index-command"));
        form::well(ui, theme, Some(52.0), |ui| match made {
            Ok(command) => {
                let mut text = command.as_str();
                egui::ScrollArea::vertical()
                    .min_scrolled_height(0.0)
                    .show(ui, |ui| {
                        ui.add(
                            egui::TextEdit::multiline(&mut text)
                                .code_editor()
                                .frame(egui::Frame::NONE)
                                .margin(egui::Margin::ZERO)
                                .desired_rows(1)
                                .desired_width(f32::INFINITY),
                        );
                    });
            }
            // An empty form is not a mistake yet.
            Err(Problem::NoField) => form::hint(ui, theme, &s.t(Problem::NoField.key())),
            Err(p) => {
                let detail = match p {
                    Problem::Partial(e) => e.as_str(),
                    _ => "",
                };
                let text = s.i18n.t_args(p.key(), &[("detail", detail)]);
                ui.add(egui::Label::new(egui::RichText::new(text).color(theme.error)).wrap());
            }
        });
        if let Some(e) = &self.error {
            ui.add_space(form::ROW_GAP);
            ui.add(egui::Label::new(egui::RichText::new(e).color(theme.error)).wrap());
        }
    }

    fn field_table(&mut self, ui: &mut egui::Ui, s: &Services, theme: &Theme) {
        let (field, order) = (s.t("nosql-index-field"), s.t("nosql-index-order"));
        let columns = [
            EditColumn::new(&field, 260.0),
            EditColumn::new(&order, 150.0),
            EditColumn::new("", 0.0),
        ];
        let n = self.spec.fields.len();
        let (mut swap, mut remove) = (None, None);
        hs_ui::table::edit_table(
            ui,
            theme,
            "nosql-index-fields",
            &columns,
            n,
            None,
            |ui, i, col| {
                let f = &mut self.spec.fields[i];
                match col {
                    0 => {
                        let w = ui.available_width() - 6.0;
                        form::pick_field_width(ui, theme, &mut f.name, &self.known, "status", w);
                    }
                    1 => {
                        let words = [s.t("nosql-index-asc"), s.t("nosql-index-desc")];
                        egui::ComboBox::from_id_salt(("nosql-index-order", i))
                            .width(ui.available_width() - 6.0)
                            .selected_text(&words[usize::from(f.descending)])
                            .show_ui(ui, |ui| {
                                for (down, word) in [false, true].into_iter().zip(&words) {
                                    form::selectable_value(ui, &mut f.descending, down, word);
                                }
                            });
                    }
                    _ => {
                        use hs_ui::tip::TipExt;
                        let mut act = |on: bool, icon: &str, tip: &str| {
                            ui.add_enabled(on, egui::Button::new(icon))
                                .tip(s.t(tip))
                                .clicked()
                        };
                        if act(i > 0, ph::ARROW_UP, "nosql-index-field-up") {
                            swap = Some((i, i - 1));
                        }
                        if act(i + 1 < n, ph::ARROW_DOWN, "nosql-index-field-down") {
                            swap = Some((i, i + 1));
                        }
                        if act(n > 1, ph::TRASH, "nosql-index-field-remove") {
                            remove = Some(i);
                        }
                    }
                }
            },
        );
        if let Some((a, b)) = swap {
            self.spec.fields.swap(a, b);
        }
        if let Some(i) = remove {
            self.spec.fields.remove(i);
        }
    }
}

/// An index waiting for its name to be typed before it is dropped.
pub(crate) struct DropAsk {
    pub container: ContainerRef,
    pub name: String,
    pub handle: String,
    typed: String,
}

impl DropAsk {
    pub fn new(container: ContainerRef, name: String, handle: String) -> Self {
        Self {
            container,
            name,
            handle,
            typed: String::new(),
        }
    }

    /// `Create` is the answer that drops it.
    pub fn show(&mut self, ctx: &egui::Context, s: &Services, theme: &Theme) -> Answer {
        let mut answer = Answer::Open;
        egui::Modal::new(egui::Id::new("nosql-drop-index")).show(ctx, |ui| {
            ui.set_width(460.0);
            ui.heading(s.t("nosql-index-drop"));
            ui.add_space(form::ROW_GAP);
            let container = self.container.display();
            ui.add(
                egui::Label::new(s.i18n.t_args(
                    "nosql-index-drop-body",
                    &[("name", &self.name), ("container", &container)],
                ))
                .wrap(),
            );
            ui.add_space(form::ROW_GAP);
            ui.label(
                s.i18n
                    .t_args("nosql-cql-type-name", &[("name", &self.name)]),
            );
            let w = ui.available_width();
            form::text_field_width(ui, &mut self.typed, &self.name, w);
            ui.add_space(form::ROW_GAP);
            hs_ui::dialog::button_row(ui, |ui| {
                let label = format!("{} {}", ph::TRASH, s.t("nosql-index-drop"));
                if ui
                    .add_enabled(
                        self.typed.trim() == self.name.trim(),
                        |ui: &mut egui::Ui| form::danger_button(ui, theme, &label),
                    )
                    .clicked()
                {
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
