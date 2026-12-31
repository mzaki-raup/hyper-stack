//! The Variables page (docs/tools/etl.md §4.6): the project's variables as
//! a table, a value masked when its name is a secret by the whole-word
//! rule (§6), and the clicked variable's detail below it.

use hs_core::Services;
use hs_ui::form;
use hs_ui::table::{ColumnSpec, DataTable, TableState};
use hs_ui::theme::Theme;

use super::detail::{FieldsView, MASK};
use super::{Project, Words};
use crate::fields::{Field, Fields, Value};
use crate::project::Variable;
use crate::secrets;

const DETAIL_DEFAULT: f32 = 250.0;
const DETAIL_MIN: f32 = 180.0;
const TABLE_MIN: f32 = 150.0;

/// Where every variable listed here comes from (the owner's choice,
/// 2026-12-08: Hop keeps the list of environment files outside the
/// project's folder, so they are not read).
const SOURCE: &str = "project-config.json";

#[derive(Default)]
pub(crate) struct VarsPage {
    built: bool,
    rows: Vec<Vec<String>>,
    table: TableState,
    view: FieldsView,
    /// The selected variable's value as a field, built when the row
    /// changes: `(row, field)`.
    detail: Option<(usize, Fields)>,
}

impl VarsPage {
    pub fn reset(&mut self) {
        self.built = false;
    }
}

/// The table's rows: a secret's value is never put in a cell.
fn rows(variables: &[Variable], withheld: &str) -> Vec<Vec<String>> {
    variables
        .iter()
        .map(|v| {
            let value = if v.withheld {
                withheld.to_string()
            } else if secrets::is_secret_key(&v.name) && !v.value.is_empty() {
                MASK.to_string()
            } else {
                v.value.clone()
            };
            vec![
                v.name.clone(),
                value,
                v.description.clone(),
                SOURCE.to_string(),
            ]
        })
        .collect()
}

pub(crate) fn show(
    ui: &mut egui::Ui,
    s: &Services,
    theme: &Theme,
    page: &mut VarsPage,
    project: &Project,
    material: bool,
) {
    let words: Words = &|key, args| s.i18n.t_args(key, args);
    let variables = &project.walk.config.variables;
    form::page_title_marked(
        ui,
        theme,
        super::variables_art(material, theme).mark(),
        &s.t("etl-section-variables"),
        Some(&s.t("etl-variables-sub")),
    );
    let facts = [
        (
            s.t("etl-fact-config"),
            s.t(if project.walk.config.found {
                "etl-fact-config-found"
            } else {
                "etl-fact-config-assumed"
            }),
        ),
        (
            s.t("etl-section-variables"),
            s.i18n.t_args(
                "etl-count-variables",
                &[("n", &variables.len().to_string())],
            ),
        ),
    ];
    form::detail_table(
        ui,
        theme,
        "etl-variables-facts",
        facts.iter().map(|(k, v)| (k.as_str(), v.as_str())),
    );
    ui.add_space(form::PANE_GAP);
    ui.separator();
    ui.add_space(form::PANE_GAP);
    if !page.built {
        page.rows = rows(variables, &s.t("etl-value-withheld"));
        page.table = TableState::default();
        page.detail = None;
        page.built = true;
    }
    let selected = page
        .table
        .selected
        .and_then(|row| variables.get(row).map(|v| (row, v)));
    if let Some((row, variable)) = selected {
        if page.detail.as_ref().is_none_or(|(at, _)| *at != row) {
            let field = Field {
                key: s.t("etl-col-value"),
                value: if variable.withheld {
                    Value::Withheld
                } else {
                    Value::Text(variable.value.clone())
                },
                secret: secrets::is_secret_key(&variable.name),
            };
            page.detail = Some((
                row,
                Fields {
                    list: if variable.value.is_empty() && !variable.withheld {
                        Vec::new()
                    } else {
                        vec![field]
                    },
                    left_out: 0,
                },
            ));
        }
        let most = (ui.available_height() - TABLE_MIN).max(DETAIL_MIN);
        egui::Panel::bottom(ui.id().with("etl-vars-detail"))
            .resizable(true)
            .default_size(DETAIL_DEFAULT.min(most))
            .size_range(DETAIL_MIN..=most)
            .frame(egui::Frame::NONE)
            .show_separator_line(false)
            .show(ui, |ui| {
                ui.add_space(form::PANE_GAP);
                ui.separator();
                ui.add_space(form::PANE_GAP);
                form::subsection(ui, theme, &s.t("etl-detail"));
                ui.add_space(form::PANE_GAP);
                ui.separator();
                ui.add_space(form::PANE_GAP);
                let art = super::variables_art(material, theme);
                form::centred_row(ui, |ui| {
                    ui.label(egui::RichText::new(art.glyph).color(art.colour).size(16.0));
                    ui.label(egui::RichText::new(&variable.name).strong());
                });
                ui.add_space(form::PANE_GAP);
                ui.separator();
                ui.add_space(form::PANE_GAP);
                egui::ScrollArea::both()
                    .id_salt("etl-vars-detail-scroll")
                    .auto_shrink([false; 2])
                    .show(ui, |ui| {
                        let mut head = vec![(s.t("etl-col-name"), variable.name.clone())];
                        if !variable.description.is_empty() {
                            head.push((s.t("etl-col-description"), variable.description.clone()));
                        }
                        head.push((s.t("etl-col-source"), SOURCE.to_string()));
                        let editor = (theme.dark, s.settings.read().editor.font_size);
                        if let Some((_, fields)) = &page.detail {
                            page.view.show(
                                ui,
                                words,
                                theme,
                                editor,
                                &format!("variable/{}", variable.name),
                                &head,
                                fields,
                                variables,
                            );
                        }
                    });
            });
    }
    let columns = [
        ColumnSpec::new(s.t("etl-col-name"), 240.0),
        ColumnSpec::new(s.t("etl-col-value"), 300.0),
        ColumnSpec::new(s.t("etl-col-description"), 300.0),
        ColumnSpec::new(s.t("etl-col-source"), 180.0),
    ];
    let table = DataTable {
        theme,
        columns: &columns,
        rows: &page.rows,
        row_height: hs_ui::table::row_height(),
        show_filter: false,
        copy_row_label: &s.t("table-copy-row"),
        built_in_menu: true,
        row_icons: None,
        empty_hint: Some(&s.t("etl-empty-variables")),
    };
    table.show(ui, &mut page.table);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_variables_value_is_never_put_in_a_cell() {
        let v = |name: &str, value: &str| Variable {
            name: name.into(),
            value: value.into(),
            ..Variable::default()
        };
        let kept_out = Variable {
            name: "HOP_DB_PW".into(),
            withheld: true,
            ..Variable::default()
        };
        let rows = rows(
            &[
                v("SMTP_PASS", "hunter2"),
                v("dbPassword", "s3cret"),
                v("AUTH_LOCKOUT_THRESHOLD", "5"),
                v("API_TOKEN", ""),
                kept_out,
            ],
            "Not shown",
        );
        assert_eq!(
            rows[4][1], "Not shown",
            "an encoded value is said, not shown"
        );
        assert_eq!(rows[0][1], MASK);
        assert_eq!(rows[1][1], MASK);
        assert_eq!(rows[2][1], "5", "a setting about auth is no secret");
        assert_eq!(rows[3][1], "", "nothing to mask");
        assert!(!format!("{rows:?}").contains("hunter2"));
        assert_eq!(rows[0][3], SOURCE);
    }
}
