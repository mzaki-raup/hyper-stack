//! The Schema tab (docs/tools/nosql.md §9): the fields a sample of the
//! collection has, and their JSON Schema as a file.

use std::collections::HashMap;
use std::sync::Arc;

use hs_core::Services;
use hs_core::jobs::JobId;
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::table::{ColumnSpec, DataTable, TableState};
use hs_ui::theme::Theme;
use hs_ui::tip::TipExt;
use parking_lot::Mutex;

use crate::runner::Load;
use crate::sample::Sampled;
use crate::store::{ContainerRef, StoreKind};

pub const DEFAULT_SAMPLE: usize = 1_000;
const MAX_SAMPLE: usize = 50_000;

/// What the tab asks of the tool, which has the session and the dialogs.
pub enum Ask {
    /// Read a sample into this container's slot.
    Read,
    /// Write the JSON Schema to a file.
    Export(Arc<Sampled>),
}

/// The tab's state. Each container keeps its sample until Refresh.
pub struct SchemaTab {
    pub size: usize,
    pub random: bool,
    samples: HashMap<ContainerRef, Slot>,
    table: TableState,
    shown: Option<ContainerRef>,
}

#[derive(Default)]
pub struct Slot {
    pub load: Arc<Mutex<Load<Arc<Sampled>>>>,
    pub job: Option<JobId>,
}

impl Default for SchemaTab {
    fn default() -> Self {
        Self {
            size: DEFAULT_SAMPLE,
            random: true,
            samples: HashMap::new(),
            table: TableState::default(),
            shown: None,
        }
    }
}

impl SchemaTab {
    pub fn slot(&mut self, c: &ContainerRef) -> &mut Slot {
        self.samples.entry(c.clone()).or_default()
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        s: &Services,
        kind: StoreKind,
        c: &ContainerRef,
    ) -> Option<Ask> {
        if self.shown.as_ref() != Some(c) {
            self.shown = Some(c.clone());
            self.table = TableState::default();
        }
        let slot = self.slot(c);
        let load = slot.load.lock().clone();
        let job = slot.job;
        // The first look at a container reads it.
        let mut ask = matches!(load, Load::Idle).then_some(Ask::Read);
        let reading = matches!(load, Load::Loading);
        ui.add_space(form::PANE_GAP);
        hs_ui::toolbar::sub_strip(ui, |ui| {
            hs_ui::toolbar::label(ui, s.t("nosql-schema-size"));
            ui.add(hs_ui::scroll::Wheel(
                egui::DragValue::new(&mut self.size).range(1..=MAX_SAMPLE),
            ));
            if kind.samples_at_random() {
                ui.checkbox(&mut self.random, s.t("nosql-schema-random"))
                    .tip(s.t("nosql-schema-random-tip"));
            }
            if hs_ui::toolbar::btn_enabled(
                ui,
                theme,
                !reading,
                ph::ARROWS_CLOCKWISE,
                &s.t("nosql-schema-refresh"),
            )
            .clicked()
            {
                ask = Some(Ask::Read);
            }
            let ready = load.ready().filter(|r| !r.rows.is_empty());
            if hs_ui::toolbar::btn_enabled(
                ui,
                theme,
                ready.is_some(),
                ph::EXPORT,
                &s.t("nosql-schema-export"),
            )
            .tip(s.t("nosql-schema-export-tip"))
            .clicked()
                && let Some(r) = ready
            {
                ask = Some(Ask::Export(r.clone()));
            }
            if reading {
                ui.spinner();
                if hs_ui::toolbar::btn(ui, theme, ph::X, &s.t("cancel"))
                    .tip(s.t("nosql-cancel-tip"))
                    .clicked()
                    && let Some(id) = job
                {
                    s.jobs.cancel(id);
                }
            }
            if let Some(r) = load.ready() {
                let text = s.i18n.t_args(
                    "nosql-schema-summary",
                    &[
                        ("docs", &r.schema.docs.to_string()),
                        ("fields", &r.rows.len().to_string()),
                    ],
                );
                ui.label(egui::RichText::new(text).color(theme.text_muted));
                if r.schema.cut {
                    ui.label(egui::RichText::new(s.t("nosql-schema-cut")).color(theme.warning));
                }
            }
        });
        ui.add_space(form::PANE_GAP);
        match &load {
            Load::Ready(r) => {
                let columns = [
                    ColumnSpec::new(s.t("nosql-schema-field"), 240.0),
                    ColumnSpec::new(s.t("nosql-schema-types"), 260.0),
                    ColumnSpec::new(s.t("nosql-schema-present"), 90.0),
                    ColumnSpec::new(s.t("nosql-schema-example"), 300.0),
                ];
                let empty = s.t("nosql-schema-empty");
                let table = DataTable {
                    theme,
                    columns: &columns,
                    rows: &r.rows,
                    row_height: hs_ui::table::row_height(),
                    show_filter: r.rows.len() > 10,
                    copy_row_label: &s.t("nosql-copy-row"),
                    built_in_menu: true,
                    row_icons: None,
                    empty_hint: Some(&empty),
                };
                let shown = ui
                    .push_id("nosql-schema", |ui| table.show(ui, &mut self.table))
                    .inner;
                if let Some(text) = shown.copied {
                    ui.ctx().copy_text(text);
                }
            }
            Load::Failed(e) => form::note(ui, theme, ph::WARNING, &hs_core::fmt::sentence(e)),
            _ => form::hint(ui, theme, &s.t("nosql-schema-reading")),
        }
        ask
    }
}
