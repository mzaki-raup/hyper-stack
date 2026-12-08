//! An item's detail (docs/tools/etl.md §4.4, §4.5, §4.6): its facts and its
//! own fields as rows of a detail table. A value whose key names a secret
//! is masked until Show Secrets; Hop's encoded password was dropped in
//! parsing and has nothing to reveal (§6). A `${variable}` shows its value
//! on hover; a long value sits in a well, and SQL in the read-only editor.

use hs_ui::form;
use hs_ui::theme::Theme;

use super::Words;
use crate::fields::{Field, Fields, Value};
use crate::project::Variable;
use crate::{secrets, vars};

/// What a masked value is drawn as.
pub(crate) const MASK: &str = "••••••••";
/// A value longer than this, or of several lines, sits in a well.
const LONG: usize = 120;
/// The SQL editor's height: a line's, times the statement's lines, between
/// these.
const SQL_HEIGHT: std::ops::RangeInclusive<f32> = 64.0..=220.0;
const SQL_LINE: f32 = 18.0;

/// Whether a field holds SQL: its key ends in `sql` on its own or after an
/// underscore (`sql`, `lookup_sql`).
fn is_sql(key: &str) -> bool {
    let leaf = key.rsplit('.').next().unwrap_or(key).to_ascii_lowercase();
    leaf == "sql" || leaf.ends_with("_sql")
}

/// One SQL value in the read-only editor engine.
struct Sql {
    buf: hs_editor::buffer::Buffer,
    cursors: hs_editor::cursor::Cursors,
    view: hs_editor::view::EditorView,
    height: f32,
}

/// The detail of one item on screen: what is revealed, and its SQL
/// editors, both dropped when another item is shown.
#[derive(Default)]
pub(crate) struct FieldsView {
    /// The item this state belongs to.
    item: String,
    reveal: bool,
    /// The SQL fields' editors, by the field's place in the list.
    sql: Vec<(usize, Sql)>,
}

/// What the hover of a value naming variables says: each with its value,
/// a secret one masked, an unset one said.
fn variables_tip(words: Words, text: &str, variables: &[Variable]) -> Option<String> {
    let names = vars::references(text);
    if names.is_empty() {
        return None;
    }
    Some(
        names
            .iter()
            .map(|name| match variables.iter().find(|v| v.name == *name) {
                Some(v) if v.withheld => {
                    format!("{name} = {}", words("etl-value-withheld", &[]))
                }
                Some(_) if secrets::is_secret_key(name) => format!("{name} = {MASK}"),
                Some(v) => format!("{name} = {}", v.value),
                None => words("etl-variable-unset", &[("name", name)]),
            })
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

impl FieldsView {
    /// Whether the secrets of the item on screen are revealed.
    #[cfg(test)]
    pub fn revealed(&self) -> bool {
        self.reveal
    }

    /// Draw `head` (plain facts: name, type, file) and then `fields`.
    /// `item` names what is shown; a change of it hides what was revealed.
    #[allow(clippy::too_many_arguments)] // one table's parts, all of them needed
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        words: Words,
        theme: &Theme,
        editor: (bool, f32),
        item: &str,
        head: &[(String, String)],
        fields: &Fields,
        variables: &[Variable],
    ) {
        if self.item != item {
            self.item = item.to_string();
            self.reveal = false;
            let (dark, font) = editor;
            self.sql = fields
                .list
                .iter()
                .enumerate()
                .filter_map(|(i, f)| match &f.value {
                    Value::Text(text) if is_sql(&f.key) && !f.secret => {
                        let mut view = hs_editor::view::EditorView::new(
                            egui::Id::new(("etl-sql", item, i)),
                            hs_editor::languages::detect("field.sql"),
                            dark,
                            font,
                        );
                        view.read_only = true;
                        let lines = text.lines().count().max(1) as f32;
                        Some((
                            i,
                            Sql {
                                buf: hs_editor::buffer::Buffer::from_text(text),
                                cursors: hs_editor::cursor::Cursors::default(),
                                view,
                                height: (lines * SQL_LINE + 12.0)
                                    .clamp(*SQL_HEIGHT.start(), *SQL_HEIGHT.end()),
                            },
                        ))
                    }
                    _ => None,
                })
                .collect();
        }
        let masked = fields
            .list
            .iter()
            .any(|f| f.secret && matches!(f.value, Value::Text(_)));
        if masked {
            let (icon, key) = if self.reveal {
                (hs_ui::icons::EYE_SLASH, "etl-hide-secrets")
            } else {
                (hs_ui::icons::EYE, "etl-show-secrets")
            };
            if form::button(ui, theme, icon, &words(key, &[])).clicked() {
                self.reveal = !self.reveal;
            }
            ui.add_space(form::ROW_GAP);
        }
        let reveal = self.reveal;
        let sql = &mut self.sql;
        form::detail_grid(ui, ("etl-detail", item), |ui| {
            for (name, value) in head {
                form::detail_name(ui, theme, name);
                ui.add(egui::Label::new(value.as_str()).wrap());
                ui.end_row();
            }
            for (i, field) in fields.list.iter().enumerate() {
                form::detail_name(ui, theme, &field.key);
                let editor = sql.iter_mut().find(|(at, _)| *at == i).map(|(_, e)| e);
                value_cell(ui, words, theme, field, reveal, editor, variables);
                ui.end_row();
            }
        });
        if fields.left_out > 0 {
            ui.add_space(form::ROW_GAP);
            form::hint(
                ui,
                theme,
                &words("etl-fields-more", &[("n", &fields.left_out.to_string())]),
            );
        }
    }
}

fn value_cell(
    ui: &mut egui::Ui,
    words: Words,
    theme: &Theme,
    field: &Field,
    reveal: bool,
    editor: Option<&mut Sql>,
    variables: &[Variable],
) {
    let text = match &field.value {
        Value::Withheld => {
            ui.label(
                egui::RichText::new(words("etl-value-withheld", &[]))
                    .italics()
                    .color(theme.text_muted),
            )
            .on_hover_text(words("etl-value-withheld-tip", &[]));
            return;
        }
        Value::Text(_) if field.secret && !reveal => {
            ui.label(MASK)
                .on_hover_text(words("etl-value-masked-tip", &[]));
            return;
        }
        Value::Text(text) => text,
    };
    // Built only while the pointer is on a value that names a variable.
    let hover = |r: egui::Response| {
        if text.contains("${") {
            r.on_hover_ui(|ui| {
                if let Some(tip) = variables_tip(words, text, variables) {
                    ui.label(tip);
                }
            });
        }
    };
    if let Some(sql) = editor {
        let ed = hs_editor::view::EditorTheme::for_theme(theme);
        form::well(ui, theme, Some(sql.height), |ui| {
            sql.view.show(ui, &mut sql.buf, &mut sql.cursors, &ed);
        });
    } else if text.len() > LONG || text.contains('\n') {
        form::well(ui, theme, None, |ui| {
            hover(ui.add(egui::Label::new(egui::RichText::new(text).monospace()).wrap()));
        });
    } else {
        hover(ui.add(egui::Label::new(text.as_str()).wrap()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    fn words(key: &str, args: &[(&str, &str)]) -> String {
        match args.first() {
            Some((_, v)) => format!("{key}:{v}"),
            None => key.to_string(),
        }
    }

    fn fields() -> Fields {
        Fields {
            list: vec![
                Field {
                    key: "hostname".into(),
                    value: Value::Text("${DB_HOST}".into()),
                    secret: false,
                },
                Field {
                    key: "proxy_password".into(),
                    value: Value::Text("hunter2-plain".into()),
                    secret: true,
                },
                Field {
                    key: "password".into(),
                    value: Value::Withheld,
                    secret: true,
                },
            ],
            left_out: 3,
        }
    }

    #[test]
    fn sql_is_told_by_the_keys_last_name() {
        assert!(is_sql("sql"));
        assert!(is_sql("lookup.lookup_sql"));
        assert!(is_sql("SQL"));
        assert!(!is_sql("sqlite_file"));
        assert!(!is_sql("mysql"));
    }

    #[test]
    fn a_variables_hover_gives_its_value_masks_a_secret_and_says_unset() {
        let variables = [
            Variable {
                name: "DB_HOST".into(),
                value: "db.example.com".into(),
                ..Variable::default()
            },
            Variable {
                name: "DB_PASSWORD".into(),
                value: "hunter2".into(),
                ..Variable::default()
            },
        ];
        let tip =
            variables_tip(&words, "${DB_HOST} ${DB_PASSWORD} ${NOPE}", &variables).expect("a tip");
        assert!(tip.contains("DB_HOST = db.example.com"), "{tip}");
        assert!(tip.contains(&format!("DB_PASSWORD = {MASK}")), "{tip}");
        assert!(!tip.contains("hunter2"), "{tip}");
        assert!(tip.contains("etl-variable-unset:NOPE"), "{tip}");
        assert_eq!(variables_tip(&words, "plain", &variables), None);
    }

    #[test]
    fn a_secret_is_masked_until_shown_and_a_withheld_value_never_is() {
        let theme = Theme::dark();
        let fields = fields();
        let mut view = FieldsView::default();
        let mut harness = Harness::builder()
            .with_size(egui::vec2(700.0, 400.0))
            .build_ui(|ui| {
                view.show(
                    ui,
                    &words,
                    &theme,
                    (true, 13.0),
                    "node",
                    &[("Name".to_string(), "Read".to_string())],
                    &fields,
                    &[],
                );
            });
        harness.run();
        assert!(harness.query_by_label("hunter2-plain").is_none());
        assert!(harness.query_by_label(MASK).is_some());
        assert!(harness.query_by_label("etl-value-withheld").is_some());
        assert!(harness.query_by_label("etl-fields-more:3").is_some());
        harness.get_by_label_contains("etl-show-secrets").click();
        harness.run();
        assert!(harness.query_by_label("hunter2-plain").is_some());
        // Nothing to reveal where the value was never kept.
        assert!(harness.query_by_label("etl-value-withheld").is_some());
        drop(harness);
        assert!(view.revealed());
    }
}
