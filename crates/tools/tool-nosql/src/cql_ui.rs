//! The CQL console sub-tab of a Cassandra connection (docs/tools/nosql.md,
//! *Cassandra / ScyllaDB*: the CQL console): one statement in the editor
//! engine with completion from the schema, Run, the rows in the shared
//! grid a page at a time, and History. What a statement may do is decided
//! by the tab ([`crate::ui`]), which classifies it and asks first; this
//! pane says what the user asked for through [`Request`].

use std::sync::Arc;

use hs_core::Services;
use hs_editor::buffer::EditKind;
use hs_editor::cursor::{byte_to_char, char_to_byte};
use hs_editor::view::EditorTheme;
use hs_editor::{Buffer, Cursor, Cursors, EditorView, languages};
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::table::{ColumnSpec, DataTable, TableState};
use hs_ui::theme::Theme;
use hs_ui::tip::TipExt;
use parking_lot::Mutex;

use crate::cassandra::console::{self, Completion, Kind};
use crate::cassandra::value;
use crate::runner::Shared;

/// How many statements History keeps.
const HISTORY_MAX: usize = 100;

/// What the console asks the tab to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// Run this statement from its first page (the tab classifies it).
    Run(String),
    /// The next page of the read on screen.
    Next,
    /// The page before, read again from where it started.
    Previous,
    Cancel,
    /// Read the schema for completion.
    Catalog,
}

/// One statement History keeps: the text (a password masked) and how many
/// rows it returned - never the rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub statement: String,
    pub rows: usize,
    pub ok: bool,
}

struct Popup {
    completion: Completion,
    selected: usize,
}

pub struct CqlConsole {
    buf: Buffer,
    cursors: Cursors,
    view: EditorView,
    popup: Option<Popup>,
    table: TableState,
    /// The last run's rows as text, made once for it (BUG-0218).
    rows: Vec<Vec<String>>,
    rows_of: u64,
    seen_run: u64,
    pub history: Vec<Entry>,
    /// Clear History is asked first.
    confirm_clear: bool,
    asked_catalog: bool,
}

impl CqlConsole {
    pub fn new(s: &Services) -> CqlConsole {
        let st = s.settings.read();
        let dark = Theme::from_settings(&st.appearance).dark;
        let mut view = EditorView::new(
            egui::Id::new(("nosql-cql", hs_core::new_id())),
            languages::by_extension("sql"),
            dark,
            st.editor.font_size,
        );
        view.right_click_copy_paste = st.editor.right_click_copy_paste;
        CqlConsole {
            buf: Buffer::from_text(""),
            cursors: Cursors::default(),
            view,
            popup: None,
            table: TableState::default(),
            rows: Vec::new(),
            rows_of: 0,
            seen_run: 0,
            history: Vec::new(),
            confirm_clear: false,
            asked_catalog: false,
        }
    }

    pub fn statement(&self) -> String {
        self.buf.text()
    }

    /// The schema changed (a DDL ran, a reconnect): read it again.
    pub fn schema_changed(&mut self) {
        self.asked_catalog = false;
    }

    /// Record a run that ended, keeping the newest first and History
    /// bounded.
    pub fn record(&mut self, statement: &str, rows: usize, ok: bool) {
        let entry = Entry {
            statement: console::for_history(statement, &[]),
            rows,
            ok,
        };
        self.history.retain(|e| e.statement != entry.statement);
        self.history.insert(0, entry);
        self.history.truncate(HISTORY_MAX);
    }

    /// The pane. `keyspace` is the connection's default keyspace, for
    /// completion; `paging` the page on screen and whether a walked page
    /// is behind it.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        s: &Services,
        shared: &Arc<Mutex<Shared>>,
        keyspace: &str,
        paging: (usize, bool),
    ) -> Vec<Request> {
        let (page_no, can_back) = paging;
        let mut out = Vec::new();
        if !self.asked_catalog {
            self.asked_catalog = true;
            out.push(Request::Catalog);
        }
        let (c, catalog) = {
            let sh = shared.lock();
            (sh.console.clone(), sh.catalog.clone().unwrap_or_default())
        };
        if c.run_id != self.seen_run {
            self.seen_run = c.run_id;
            self.table = TableState::default();
            if let Some((stmt, rows, ok)) = &c.last {
                self.record(stmt, *rows, *ok);
            }
        }
        ui.add_space(form::PANE_GAP);
        // The toolbar of the sub-tab: Run, Cancel, paging, the summary.
        hs_ui::toolbar::sub_strip(ui, |ui| {
            let key = s
                .shortcuts
                .read()
                .get("run")
                .map(|k| k.display())
                .unwrap_or_default();
            // The accent button, as Find's Run is.
            if form::primary_button(ui, theme, &format!("{} {}", ph::PLAY, s.t("nosql-cql-run")))
                .tip(s.i18n.t_args("nosql-cql-run-tip", &[("key", &key)]))
                .clicked()
            {
                out.push(Request::Run(self.statement()));
            }
            if c.running {
                ui.spinner();
                if hs_ui::toolbar::btn(ui, theme, ph::X, &s.t("cancel"))
                    .tip(s.t("nosql-cancel-tip"))
                    .clicked()
                {
                    out.push(Request::Cancel);
                }
            }
            let next = c.summary.as_ref().is_some_and(|s| s.next_page.is_some());
            if ui
                .add_enabled(can_back, |ui: &mut egui::Ui| {
                    hs_ui::toolbar::btn(ui, theme, ph::CARET_LEFT, &s.t("nosql-previous-page"))
                })
                .clicked()
            {
                out.push(Request::Previous);
            }
            hs_ui::toolbar::label(
                ui,
                s.i18n
                    .t_args("nosql-page-number", &[("n", &page_no.to_string())]),
            );
            if ui
                .add_enabled(next, |ui: &mut egui::Ui| {
                    hs_ui::toolbar::btn(ui, theme, ph::CARET_RIGHT, &s.t("nosql-next-page"))
                })
                .clicked()
            {
                out.push(Request::Next);
            }
            if let Some(sum) = &c.summary {
                ui.label(
                    egui::RichText::new(s.i18n.t_args(
                        "nosql-cql-summary",
                        &[
                            ("n", &sum.returned.to_string()),
                            ("ms", &sum.elapsed.as_millis().to_string()),
                        ],
                    ))
                    .color(theme.text_muted),
                );
            }
        });
        ui.add_space(form::PANE_GAP);
        // Ctrl+Space opens completion; the open list takes its keys first.
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Space)) {
            self.update_completion(&catalog, keyspace, true);
        }
        self.completion_keys(ui);
        let ed = EditorTheme::for_theme(theme);
        let version = self.buf.version();
        let head = self.cursors.primary().head;
        let resp = form::well(ui, theme, Some(140.0), |ui| {
            self.view.show(ui, &mut self.buf, &mut self.cursors, &ed)
        });
        if self.buf.version() != version {
            self.update_completion(&catalog, keyspace, false);
        } else if self.cursors.primary().head != head {
            self.popup = None;
        }
        if !resp.focused && ui.input(|i| i.pointer.any_pressed()) {
            self.popup = None;
        }
        self.completion_popup(ui, theme);
        ui.add_space(form::PANE_GAP);
        self.history_list(ui, theme, s);
        ui.add_space(form::PANE_GAP);
        // The result: an error state, the rows, or what to do.
        if let Some(e) = &c.error {
            form::note(ui, theme, ph::WARNING, &hs_core::fmt::sentence(e));
        } else if c.summary.is_none() {
            form::hint(ui, theme, &s.t("nosql-cql-console-hint"));
        } else if c.summary.as_ref().is_some_and(|s| s.columns.is_empty()) {
            // A write or a schema change: no rows to show.
            form::hint(ui, theme, &s.t("nosql-cql-done"));
        } else {
            let columns = c
                .summary
                .as_ref()
                .map(|s| s.columns.clone())
                .unwrap_or_default();
            let specs: Vec<ColumnSpec> = columns
                .iter()
                .map(|n| ColumnSpec::new(n.clone(), 160.0))
                .collect();
            if self.rows_of != c.run_id {
                self.rows_of = c.run_id;
                self.rows = c
                    .docs
                    .iter()
                    .map(|d| {
                        let cell = |n| d.json.get(n).unwrap_or(&serde_json::Value::Null);
                        columns.iter().map(|n| value::display(cell(n))).collect()
                    })
                    .collect();
            }
            let hint = s.t("nosql-cql-empty-table");
            let table = DataTable {
                theme,
                columns: &specs,
                rows: &self.rows,
                row_height: hs_ui::table::row_height(),
                show_filter: false,
                copy_row_label: &s.t("nosql-copy-row"),
                built_in_menu: true,
                row_icons: None,
                empty_hint: Some(&hint),
            };
            egui::ScrollArea::both()
                .id_salt("nosql-cql-rows")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let r = table.show(ui, &mut self.table);
                    if let Some(text) = r.copied {
                        ui.ctx().copy_text(text);
                    }
                });
        }
        self.clear_dialog(ui, theme, s);
        out
    }

    /// History: the statements run here, newest first, each with its row
    /// count; a click puts one back in the editor. Its heading and rows
    /// have a right-click menu (Remove, Clear History), and Clear asks
    /// first (ui.md: history lists can be cleared).
    fn history_list(&mut self, ui: &mut egui::Ui, theme: &Theme, s: &Services) {
        let mut load: Option<String> = None;
        let mut remove: Option<usize> = None;
        let heading = egui::CollapsingHeader::new(s.i18n.t_args(
            "nosql-cql-history",
            &[("n", &self.history.len().to_string())],
        ))
        .id_salt("nosql-cql-history")
        .default_open(false)
        .show(ui, |ui| {
            if self.history.is_empty() {
                form::hint(ui, theme, &s.t("nosql-cql-history-empty"));
            }
            egui::ScrollArea::vertical()
                .id_salt("nosql-cql-history-rows")
                .max_height(160.0)
                .show(ui, |ui| {
                    for (i, e) in self.history.iter().enumerate() {
                        let first = e.statement.lines().next().unwrap_or("");
                        let (glyph, colour) = if e.ok {
                            (ph::CHECK, theme.success)
                        } else {
                            (ph::WARNING, theme.error)
                        };
                        let r = form::centred_row(ui, |ui| {
                            ui.colored_label(colour, glyph);
                            let r = form::selectable_label(ui, false, first);
                            ui.label(
                                egui::RichText::new(s.i18n.t_args(
                                    "nosql-cql-history-rows",
                                    &[("n", &e.rows.to_string())],
                                ))
                                .color(theme.text_muted),
                            );
                            r
                        })
                        .inner;
                        let r = r.tip(e.statement.clone());
                        if r.clicked() {
                            load = Some(e.statement.clone());
                        }
                        r.context_menu(|ui| {
                            if form::menu_item(
                                ui,
                                ph::ARROW_SQUARE_OUT,
                                &s.t("nosql-cql-history-open"),
                            )
                            .clicked()
                            {
                                load = Some(e.statement.clone());
                                ui.close();
                            }
                            if form::menu_item(ui, ph::TRASH, &s.t("nosql-cql-history-remove"))
                                .clicked()
                            {
                                remove = Some(i);
                                ui.close();
                            }
                        });
                    }
                });
        });
        let empty = self.history.is_empty();
        heading.header_response.context_menu(|ui| {
            if ui
                .add_enabled_ui(!empty, |ui| {
                    form::menu_item(ui, ph::BROOM, &s.t("nosql-cql-history-clear"))
                })
                .inner
                .clicked()
            {
                self.confirm_clear = true;
                ui.close();
            }
        });
        if let Some(i) = remove
            && i < self.history.len()
        {
            self.history.remove(i);
        }
        if let Some(text) = load {
            self.buf = Buffer::from_text(&text);
            self.cursors = Cursors::default();
        }
    }

    fn clear_dialog(&mut self, ui: &mut egui::Ui, theme: &Theme, s: &Services) {
        if !self.confirm_clear {
            return;
        }
        egui::Modal::new(egui::Id::new("nosql-cql-history-clear")).show(ui.ctx(), |ui| {
            ui.set_width(420.0);
            ui.heading(s.t("nosql-cql-history-clear"));
            ui.add_space(form::ROW_GAP);
            ui.label(s.t("nosql-cql-history-clear-body"));
            ui.add_space(form::ROW_GAP);
            hs_ui::dialog::button_row(ui, |ui| {
                if form::danger_button(
                    ui,
                    theme,
                    &format!("{} {}", ph::BROOM, s.t("nosql-cql-history-clear")),
                )
                .clicked()
                {
                    self.history.clear();
                    self.confirm_clear = false;
                }
                if ui.button(format!("{} {}", ph::X, s.t("cancel"))).clicked() {
                    self.confirm_clear = false;
                }
            });
        });
    }

    fn update_completion(&mut self, catalog: &console::Catalog, keyspace: &str, force: bool) {
        let text = self.buf.text();
        let cursor = char_to_byte(&text, self.cursors.primary().head);
        let before = &text[..cursor];
        let word = before
            .chars()
            .rev()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .count();
        if !force && !before.ends_with('.') && word < 2 {
            self.popup = None;
            return;
        }
        let c = console::complete(&text, cursor, catalog, keyspace);
        if c.items.is_empty() {
            self.popup = None;
        } else {
            let selected = self
                .popup
                .as_ref()
                .map_or(0, |p| p.selected.min(c.items.len() - 1));
            self.popup = Some(Popup {
                completion: c,
                selected,
            });
        }
    }

    fn accept_completion(&mut self) {
        let Some(p) = self.popup.take() else {
            return;
        };
        let Some(item) = p.completion.items.get(p.selected) else {
            return;
        };
        let text = self.buf.text();
        let a = byte_to_char(&text, p.completion.start);
        let b = byte_to_char(&text, p.completion.end);
        self.cursors.set_single(Cursor {
            head: b,
            anchor: a,
            goal_col: None,
        });
        self.view.insert_at_cursors(
            &mut self.buf,
            &mut self.cursors,
            &item.insert,
            EditKind::Other,
        );
    }

    fn completion_keys(&mut self, ui: &mut egui::Ui) {
        let Some(n) = self.popup.as_ref().map(|p| p.completion.items.len()) else {
            return;
        };
        let (down, up, accept, close) = ui.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
                i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)
                    || i.consume_key(egui::Modifiers::NONE, egui::Key::Tab),
                i.consume_key(egui::Modifiers::NONE, egui::Key::Escape),
            )
        });
        if let Some(p) = &mut self.popup {
            if down {
                p.selected = (p.selected + 1) % n.max(1);
            }
            if up {
                p.selected = (p.selected + n.max(1) - 1) % n.max(1);
            }
        }
        if accept {
            self.accept_completion();
        }
        if close {
            self.popup = None;
            ui.memory_mut(|m| m.request_focus(self.view.id));
        }
    }

    fn completion_popup(&mut self, ui: &mut egui::Ui, theme: &Theme) {
        let (Some(p), Some(rect)) = (&self.popup, self.view.cursor_rect) else {
            return;
        };
        let mut clicked = None;
        egui::Area::new(self.view.id.with("completion"))
            .order(egui::Order::Foreground)
            .fixed_pos(rect.left_bottom() + egui::vec2(0.0, 2.0))
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_min_width(260.0);
                    egui::ScrollArea::vertical()
                        .max_height(220.0)
                        .show(ui, |ui| {
                            for (i, it) in p.completion.items.iter().enumerate() {
                                let icon = match it.kind {
                                    Kind::Column => ph::COLUMNS,
                                    Kind::Table => ph::TABLE,
                                    Kind::Keyspace => ph::DATABASE,
                                    Kind::Function => ph::FUNCTION,
                                    Kind::Keyword => ph::TEXT_AA,
                                };
                                let r = ui.horizontal(|ui| {
                                    let r = form::selectable_label(
                                        ui,
                                        i == p.selected,
                                        format!("{icon} {}", it.label),
                                    );
                                    if !it.detail.is_empty() {
                                        ui.label(
                                            egui::RichText::new(&it.detail)
                                                .small()
                                                .color(theme.text_muted),
                                        );
                                    }
                                    r
                                });
                                if i == p.selected {
                                    r.inner.scroll_to_me(None);
                                }
                                if r.inner.clicked() {
                                    clicked = Some(i);
                                }
                            }
                        });
                });
            });
        if let Some(i) = clicked {
            if let Some(p) = &mut self.popup {
                p.selected = i;
            }
            self.accept_completion();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// History keeps the statement and its row count, never the rows, the
    /// newest first, one entry per statement, a password masked.
    #[test]
    fn history_keeps_statements_and_counts_but_no_rows() {
        let mut h: Vec<Entry> = Vec::new();
        let mut push = |stmt: &str, rows: usize| {
            let e = Entry {
                statement: console::for_history(stmt, &[]),
                rows,
                ok: true,
            };
            h.retain(|x| x.statement != e.statement);
            h.insert(0, e);
        };
        push("SELECT * FROM shop.products", 36);
        push("ALTER ROLE ops WITH PASSWORD 'secret-77'", 0);
        push("SELECT * FROM shop.products", 36);
        assert_eq!(h.len(), 2);
        assert_eq!(h[0].statement, "SELECT * FROM shop.products");
        assert!(!h[1].statement.contains("secret-77"));
        // An entry is a statement and a count: there is no field for rows.
        let Entry {
            statement,
            rows,
            ok,
        } = h[0].clone();
        assert!(!statement.is_empty() && rows == 36 && ok);
    }
}
