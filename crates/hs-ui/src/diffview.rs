//! Two answers, documents or messages beside each other, as a table of
//! what differs (docs/04, FEAT-0236, FEAT-0238, FEAT-0241). The comparing
//! is `hs_core::fielddiff`'s, done off the UI thread.

use std::sync::Arc;

use hs_core::Services;
use hs_core::fielddiff::{self, Kind, Report, Side};
use hs_core::runtime::Offload;

use crate::form;
use crate::icons::ph;
use crate::table::{ColumnSpec, DataTable, TableState};
use crate::theme::Theme;

/// The height of the picked row's two values, under the table.
const DETAIL: f32 = 120.0;

#[derive(Default)]
pub struct DiffView {
    /// What the two sides are called.
    names: (String, String),
    coming: Option<Offload<Report>>,
    done: Option<Report>,
    rows: Vec<Vec<String>>,
    table: TableState,
}

impl DiffView {
    /// Compare two sides. Both are masked first with the secrets the app
    /// knows, in what is shown and in what is copied.
    pub fn start(
        &mut self,
        s: &Services,
        names: (String, String),
        before: Arc<Side>,
        after: Arc<Side>,
    ) {
        let redactor = s.audit.redactor().clone();
        *self = DiffView {
            names,
            coming: Some(s.runtime.offload(move || {
                let mut r = fielddiff::compare(&before, &after);
                for row in &mut r.rows {
                    row.before = redactor.apply(&row.before);
                    row.after = redactor.apply(&row.after);
                }
                r
            })),
            ..Default::default()
        };
    }

    pub fn is_empty(&self) -> bool {
        self.coming.is_none() && self.done.is_none()
    }

    pub fn clear(&mut self) {
        *self = DiffView::default();
    }

    /// Whether the table of differences is drawn. Only then does a dialog
    /// give the view its full height: before a choice, while it compares
    /// and when the two are the same it is a line of text (BUG-0236).
    /// [`Self::take`] first, so the frame the answer comes in counts.
    pub fn has_table(&self) -> bool {
        self.done.as_ref().is_some_and(|d| !d.is_same())
    }

    /// Take the comparison when it has come back.
    pub fn take(&mut self, s: &Services) {
        if let Some(r) = self.coming.as_ref().and_then(Offload::take) {
            self.rows = r
                .rows
                .iter()
                .map(|r| {
                    let kind = match r.kind {
                        Kind::Added => "diff-added",
                        Kind::Removed => "diff-removed",
                        Kind::Changed => "diff-changed",
                    };
                    let flat = |t: &str| t.replace(['\n', '\r'], " ");
                    vec![s.t(kind), r.at.clone(), flat(&r.before), flat(&r.after)]
                })
                .collect();
            self.done = Some(r);
            self.coming = None;
        }
    }

    pub fn show(&mut self, ui: &mut egui::Ui, s: &Services, theme: &Theme) {
        self.take(s);
        let Some(done) = &self.done else {
            if self.coming.is_some() {
                form::centred_row(ui, |ui| {
                    ui.spinner();
                    ui.label(s.t("diff-working"));
                });
            }
            return;
        };
        if done.is_same() {
            form::note(ui, theme, ph::CHECK_CIRCLE, &s.t("diff-same"));
            return;
        }
        let mut line = s.i18n.t_args(
            "diff-count",
            &[("n", &(done.rows.len() + done.more).to_string())],
        );
        if done.more > 0 {
            let n = done.rows.len().to_string();
            line = format!("{line} {}", s.i18n.t_args("diff-cut", &[("n", &n)]));
        }
        if done.too_large {
            line = format!("{line} {}", s.t("diff-too-large"));
        }
        form::hint(ui, theme, &line);
        ui.add_space(form::ROW_GAP);
        let picked = self.table.selected.and_then(|i| done.rows.get(i));
        let below = if picked.is_some() {
            DETAIL + form::PANE_GAP
        } else {
            0.0
        };
        let columns = [
            ColumnSpec::new(s.t("diff-col-kind"), 100.0),
            ColumnSpec::new(s.t("diff-col-at"), 240.0),
            ColumnSpec::new(self.names.0.clone(), 330.0),
            ColumnSpec::new(self.names.1.clone(), 330.0),
        ];
        let table = DataTable {
            theme,
            columns: &columns,
            rows: &self.rows,
            row_height: crate::table::row_height(),
            show_filter: false,
            copy_row_label: &s.t("diff-copy-row"),
            built_in_menu: true,
            row_icons: None,
            empty_hint: None,
        };
        let height = (ui.available_height() - below).max(80.0);
        ui.allocate_ui(egui::vec2(ui.available_width(), height), |ui| {
            ui.set_min_height(height);
            table.show_coloured(ui, &mut self.table, &|row, col| {
                let kind = done.rows.get(row)?.kind;
                (col == 0).then_some(match kind {
                    Kind::Added => theme.success,
                    Kind::Removed => theme.error,
                    Kind::Changed => theme.warning,
                })
            });
        });
        let Some(row) = picked else {
            return;
        };
        ui.add_space(form::PANE_GAP);
        form::scroll_well(ui, theme, "diff-detail", Some(DETAIL), |ui| {
            for (name, text) in [(&self.names.0, &row.before), (&self.names.1, &row.after)] {
                if text.is_empty() {
                    continue;
                }
                form::hint(ui, theme, name);
                ui.add(egui::Label::new(egui::RichText::new(text).monospace()).wrap());
                ui.add_space(form::ROW_GAP);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// BUG-0236: the Compare dialogs held the table's height with nothing
    /// to show in it.
    #[test]
    fn only_a_list_of_differences_takes_the_table_s_room() {
        let mut v = DiffView::default();
        assert!(!v.has_table(), "nothing chosen");
        v.done = Some(Report::default());
        assert!(!v.has_table(), "the two are the same");
        let side = |text: &str| Side {
            facts: Vec::new(),
            text: Some(text.into()),
        };
        v.done = Some(fielddiff::compare(&side("a"), &side("b")));
        assert!(v.has_table());
    }
}
