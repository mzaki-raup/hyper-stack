//! The Import dialog (docs/tools/nosql.md §10): where the file's documents
//! go, what a CSV column becomes, and what happens to a row that cannot be
//! written - with the first documents as they would be.

use std::path::PathBuf;
use std::sync::Arc;

use hs_core::Services;
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::table::EditColumn;
use hs_ui::theme::Theme;
use parking_lot::Mutex;

use crate::import::{Column, ColumnType, Preview};
use crate::index_ui::Answer;
use crate::runner::Load;
use crate::store::{ContainerRef, StoreKind, WriteMode};
use crate::transfer::{BATCH, Import};

/// The most documents one write takes: a MongoDB message and a CouchDB
/// request both have a size they do not go over.
const MAX_BATCH: usize = 10_000;

pub(crate) struct ImportForm {
    kind: StoreKind,
    container: ContainerRef,
    path: PathBuf,
    /// The collection to write to: this one, or a new one by its name.
    target: String,
    preview: Arc<Mutex<Load<Preview>>>,
    /// A CSV's columns, once the file has been looked at.
    columns: Vec<Column>,
    /// The columns the preview was last read with.
    read_with: Vec<Column>,
    upsert: bool,
    key: String,
    batch: String,
    skip_bad: bool,
    dry_run: bool,
}

impl ImportForm {
    pub fn new(kind: StoreKind, container: ContainerRef, path: PathBuf) -> Self {
        Self {
            kind,
            target: container.name.clone(),
            container,
            path,
            preview: Arc::default(),
            columns: Vec::new(),
            read_with: Vec::new(),
            upsert: false,
            key: "_id".into(),
            batch: BATCH.to_string(),
            skip_bad: true,
            dry_run: false,
        }
    }

    /// Where the documents go. A CouchDB database is its own container.
    pub fn target(&self) -> ContainerRef {
        let name = self.target.trim();
        match self.kind {
            StoreKind::Couch => ContainerRef::new(name, name),
            _ => ContainerRef::new(self.container.database.clone(), name),
        }
    }

    /// The target is one the tree does not have open.
    pub fn is_new_target(&self) -> bool {
        self.target() != self.container
    }

    /// What to run; `None` while the form does not say.
    pub fn import(&self) -> Option<Import> {
        let batch = self.batch.trim().parse().ok()?;
        let key = self.key.trim();
        if !(1..=MAX_BATCH).contains(&batch) || (self.upsert && key.is_empty()) {
            return None;
        }
        Some(Import {
            path: self.path.clone(),
            columns: self.columns.clone(),
            mode: if self.upsert {
                WriteMode::Upsert { key: key.into() }
            } else {
                WriteMode::Insert
            },
            batch,
            skip_bad: self.skip_bad,
            dry_run: self.dry_run,
        })
    }

    /// Read the first documents, at the start and after a type is changed.
    fn read(&mut self, s: &Services) {
        let columns = match &*self.preview.lock() {
            Load::Idle => None,
            Load::Ready(_) if self.columns != self.read_with => Some(self.columns.clone()),
            _ => return,
        };
        self.read_with.clone_from(&self.columns);
        *self.preview.lock() = Load::Loading;
        let (to, path) = (self.preview.clone(), self.path.clone());
        let typed = self.kind == StoreKind::Mongo;
        let title = s.t("nosql-import-reading");
        s.jobs.spawn(title, "nosql", move |_| async move {
            let r =
                tokio::task::spawn_blocking(move || crate::import::preview(&path, columns, typed))
                    .await
                    .unwrap_or_else(|e| Err(e.to_string()));
            let end = r.as_ref().map(|_| ()).map_err(Clone::clone);
            *to.lock() = match r {
                Ok(p) => Load::Ready(p),
                Err(e) => Load::Failed(e),
            };
            end
        });
    }

    pub fn show(&mut self, ctx: &egui::Context, s: &Services, theme: &Theme) -> Answer {
        self.read(s);
        let mut answer = Answer::Open;
        let csv = crate::import::is_csv(&self.path);
        // A CSV's form has a table more (BUG-0136).
        let id = egui::Id::new(("nosql-import", self.kind.label(), csv));
        egui::Modal::new(id).show(ctx, |ui| {
            ui.set_width(680.0);
            ui.heading(s.t("nosql-import-title"));
            form::hint(ui, theme, &self.path.display().to_string());
            ui.add_space(form::ROW_GAP);
            let room = (ctx.content_rect().height() - 220.0).max(160.0);
            egui::ScrollArea::vertical()
                .max_height(room)
                .show(ui, |ui| self.fields(ui, s, theme));
            ui.add_space(form::ROW_GAP);
            let ready = self.import().is_some()
                && crate::store::container_name_ok(self.kind, self.target.trim())
                && self.preview.lock().ready().is_some();
            hs_ui::dialog::button_row(ui, |ui| {
                let word = if self.dry_run {
                    "nosql-import-check"
                } else {
                    "nosql-import-run"
                };
                let label = format!("{} {}", ph::DOWNLOAD_SIMPLE, s.t(word));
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
            });
        });
        answer
    }

    fn fields(&mut self, ui: &mut egui::Ui, s: &Services, theme: &Theme) {
        let names = match &*self.preview.lock() {
            Load::Ready(p) => {
                if self.columns.is_empty() {
                    self.columns.clone_from(&p.columns);
                    self.read_with.clone_from(&p.columns);
                }
                p.fields.clone()
            }
            _ => Vec::new(),
        };
        form::field_grid(ui, "nosql-import-form", |ui| {
            form::label(ui, &s.t("nosql-import-target"));
            form::text_field(ui, &mut self.target, &self.container.name);
            ui.end_row();
            if crate::store::container_name_ok(self.kind, self.target.trim()) {
                form::row_hint(ui, theme, &s.t("nosql-import-target-hint"));
            } else {
                form::row_hint(ui, theme, &s.t("nosql-import-target-bad"));
            }
            form::label(ui, &s.t("nosql-import-mode"));
            ui.horizontal(|ui| {
                ui.radio_value(&mut self.upsert, false, s.t("nosql-import-insert"));
                ui.add_space(form::OPTION_GAP);
                ui.radio_value(&mut self.upsert, true, s.t("nosql-import-upsert"));
            });
            ui.end_row();
            if self.upsert && self.kind == StoreKind::Mongo {
                form::sub_label(ui, &s.t("nosql-import-key"));
                form::pick_field(ui, theme, &mut self.key, &names, "_id");
                ui.end_row();
            }
            let hint = match (self.upsert, self.kind) {
                (false, _) => "nosql-import-insert-hint",
                (true, StoreKind::Couch) => "nosql-import-upsert-couch-hint",
                (true, _) => "nosql-import-upsert-hint",
            };
            form::row_hint(ui, theme, &s.t(hint));
            form::label(ui, &s.t("nosql-import-bad"));
            ui.horizontal(|ui| {
                ui.radio_value(&mut self.skip_bad, true, s.t("nosql-import-skip"));
                ui.add_space(form::OPTION_GAP);
                ui.radio_value(&mut self.skip_bad, false, s.t("nosql-import-stop"));
            });
            ui.end_row();
            form::label(ui, &s.t("nosql-import-batch"));
            form::text_field(ui, &mut self.batch, "500");
            ui.end_row();
            if self
                .batch
                .trim()
                .parse()
                .is_ok_and(|n| (1..=MAX_BATCH).contains(&n))
            {
                form::row_hint(ui, theme, &s.t("nosql-import-batch-hint"));
            } else {
                form::row_hint(ui, theme, &s.t("nosql-import-batch-bad"));
            }
        });
        ui.add_space(form::ROW_GAP);
        form::checkbox_with_description(
            ui,
            &mut self.dry_run,
            &s.t("nosql-import-dry"),
            &s.t("nosql-import-dry-hint"),
        );
        if !self.columns.is_empty() {
            ui.add_space(form::ROW_GAP);
            self.column_table(ui, s, theme);
        }
        ui.add_space(form::ROW_GAP);
        form::subsection(ui, theme, &s.t("nosql-import-preview"));
        ui.add_space(form::ROW_GAP);
        match &*self.preview.lock() {
            Load::Ready(p) if p.rows.is_empty() => {
                form::hint(ui, theme, &s.t("nosql-import-empty"));
            }
            Load::Ready(p) => {
                for r in &p.rows {
                    let text = match r {
                        Ok(t) => egui::RichText::new(t).monospace(),
                        Err(e) => egui::RichText::new(e).color(theme.error),
                    };
                    ui.add(egui::Label::new(text).truncate());
                }
            }
            Load::Failed(e) => {
                ui.colored_label(theme.error, e);
            }
            _ => {
                ui.spinner();
            }
        }
    }

    fn column_table(&mut self, ui: &mut egui::Ui, s: &Services, theme: &Theme) {
        let (field, becomes) = (s.t("nosql-schema-field"), s.t("nosql-import-becomes"));
        let columns = [
            EditColumn::new(&field, 260.0),
            EditColumn::new(&becomes, 220.0),
        ];
        let mongo = self.kind == StoreKind::Mongo;
        let n = self.columns.len();
        let id = "nosql-import-columns";
        hs_ui::table::edit_table(ui, theme, id, &columns, n, None, |ui, i, col| {
            let c = &mut self.columns[i];
            if col == 0 {
                ui.add(egui::Label::new(&c.name).truncate());
                return;
            }
            let combo = egui::ComboBox::from_id_salt((id, i)).width(ui.available_width() - 6.0);
            form::mark_combo(ui, combo, mark(c.kind), s.t(name(c.kind)), |ui| {
                for k in [
                    ColumnType::Text,
                    ColumnType::Number,
                    ColumnType::Boolean,
                    ColumnType::Json,
                    ColumnType::Date,
                    ColumnType::ObjectId,
                    ColumnType::Skip,
                ] {
                    if !mongo && matches!(k, ColumnType::Date | ColumnType::ObjectId) {
                        continue;
                    }
                    form::mark_selectable_value(ui, &mut c.kind, k, mark(k), s.t(name(k)));
                }
            });
        });
    }
}

fn mark(k: ColumnType) -> form::Mark {
    let (glyph, place) = match k {
        ColumnType::Text => (ph::TEXT_T, 0),
        ColumnType::Number => (ph::HASH, 1),
        ColumnType::Boolean => (ph::CHECK_SQUARE, 2),
        ColumnType::Json => (ph::BRACKETS_CURLY, 3),
        ColumnType::Date => (ph::CALENDAR_BLANK, 4),
        ColumnType::ObjectId => (ph::KEY, 5),
        ColumnType::Skip => (ph::PROHIBIT, 6),
    };
    form::Mark::glyph(glyph, Some(hs_ui::palette8::by_index(place)))
}

fn name(k: ColumnType) -> &'static str {
    match k {
        ColumnType::Text => "nosql-column-text",
        ColumnType::Number => "nosql-column-number",
        ColumnType::Boolean => "nosql-column-boolean",
        ColumnType::Json => "nosql-column-json",
        ColumnType::Date => "nosql-column-date",
        ColumnType::ObjectId => "nosql-column-object-id",
        ColumnType::Skip => "nosql-column-skip",
    }
}
