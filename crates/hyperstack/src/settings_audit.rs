//! Settings → Audit Log (docs/06-security.md, the addendum of 2026-12-28):
//! what this app changed, newest first, with its filters, one record's
//! detail, Export and Clear, and how many months are kept. The files are
//! read off the UI thread, again whenever a record was added.

use std::path::Path;
use std::sync::Arc;

use hs_core::Services;
use hs_core::audit::{Outcome, Record};
use hs_core::file_dialog::{Dialog, FileAsk};
use hs_core::tool::ToastLevel;
use hs_ui::dialog::{self, DialogResult, TypedConfirm};
use hs_ui::form::{self, Mark};
use hs_ui::icons::ph;
use hs_ui::palette8;
use hs_ui::table::{ColumnSpec, DataTable, TableState};
use hs_ui::theme::Theme;
use parking_lot::Mutex;

use crate::settings_ui::SettingsEffect;

/// The table's height: the page scrolls, and a table inside it needs one.
const TABLE_HEIGHT: f32 = 340.0;

/// What a read brought: the records, newest first, and how many lines were
/// not records.
type Read = Result<(Vec<Record>, usize), String>;

#[derive(Default)]
pub struct AuditPageState {
    /// The answer of the read in flight, and which revision it was for.
    reading: Option<(u64, Arc<Mutex<Option<Read>>>)>,
    revision: Option<u64>,
    records: Arc<Vec<Record>>,
    bad: usize,
    error: Option<String>,
    filters: Filters,
    /// The rows drawn: positions in `records`, and their cells, for the
    /// filters they were made with.
    shown: Option<(Filters, Vec<usize>, Vec<Vec<String>>)>,
    table: TableState,
    export: FileAsk<Vec<Record>>,
    /// What an export or a Clear came to.
    done: Arc<Mutex<Option<Result<String, String>>>>,
    clearing: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Since {
    #[default]
    Any,
    Day,
    Week,
    Month,
}

impl Since {
    const ALL: [Since; 4] = [Since::Any, Since::Day, Since::Week, Since::Month];

    fn key(self) -> &'static str {
        match self {
            Since::Any => "audit-any-time",
            Since::Day => "audit-last-day",
            Since::Week => "audit-last-week",
            Since::Month => "audit-last-month",
        }
    }

    /// The oldest time kept, as the records write theirs.
    fn from(self, now: chrono::DateTime<chrono::Utc>) -> Option<String> {
        let days = match self {
            Since::Any => return None,
            Since::Day => 1,
            Since::Week => 7,
            Since::Month => 30,
        };
        let from = now - chrono::Duration::days(days);
        Some(from.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
    }
}

/// What the list is narrowed to; `None` is all of them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Filters {
    tool: Option<String>,
    connection: Option<String>,
    environment: Option<String>,
    outcome: Option<Outcome>,
    since: Since,
}

impl Filters {
    /// The positions of the records that pass.
    fn pass(&self, records: &[Record], now: chrono::DateTime<chrono::Utc>) -> Vec<usize> {
        let from = self.since.from(now);
        let is = |want: &Option<String>, got: &str| want.as_ref().is_none_or(|w| w == got);
        records
            .iter()
            .enumerate()
            .filter(|(_, r)| {
                is(&self.tool, &r.tool)
                    && is(&self.connection, &r.connection)
                    && is(&self.environment, &r.environment)
                    && self.outcome.is_none_or(|o| o == r.outcome)
                    && from.as_ref().is_none_or(|f| r.at >= *f)
            })
            .map(|(i, _)| i)
            .collect()
    }
}

fn outcome_key(o: Outcome) -> &'static str {
    match o {
        Outcome::Ok => "audit-outcome-ok",
        Outcome::Failed => "audit-outcome-failed",
        Outcome::Refused => "audit-outcome-refused",
    }
}

fn outcome_colour(theme: &Theme, o: Outcome) -> egui::Color32 {
    match o {
        Outcome::Ok => theme.success,
        Outcome::Failed => theme.error,
        Outcome::Refused => theme.warning,
    }
}

/// A tool's name as the rail has it; its id for one that is gone.
fn tool_name(s: &Services, id: &str) -> String {
    if id == "app" {
        return s.t("audit-tool-app");
    }
    let key = format!("tool-{id}");
    let name = s.t(&key);
    if name == key { id.to_string() } else { name }
}

/// A record's time on this computer's clock.
fn local_time(at: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(at).map_or_else(
        |_| at.to_string(),
        |t| {
            t.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M:%S")
                .to_string()
        },
    )
}

pub fn page(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    icons: &[(&'static str, &'static str)],
    state: &mut AuditPageState,
    effects: &mut Vec<SettingsEffect>,
) {
    form::page_title(
        ui,
        theme,
        &s.t("settings-audit"),
        Some(&s.t("settings-audit-sub")),
    );
    state.follow(ui.ctx(), s);
    if let Some(r) = state.done.lock().take() {
        effects.push(match r {
            Ok(text) => SettingsEffect::Toast(ToastLevel::Success, text),
            Err(e) => SettingsEffect::Toast(ToastLevel::Error, e),
        });
    }
    form::section_max(ui, theme, &s.t("audit-records"), f32::INFINITY, |ui| {
        state.filter_row(ui, theme, s, icons);
        ui.add_space(form::PANE_GAP);
        state.actions(ui, theme, s);
        ui.add_space(form::PANE_GAP);
        state.list(ui, theme, s);
    });
    let mut settings = s.settings.write();
    form::section(ui, theme, &s.t("audit-keeping"), |ui| {
        form::field_grid(ui, "audit-keeping", |ui| {
            form::label(ui, &s.t("settings-audit-months"));
            let months = hs_ui::scroll::Wheel(
                egui::DragValue::new(&mut settings.security.audit_months).range(0..=120),
            );
            if ui.add(months).changed() {
                effects.push(SettingsEffect::SettingsChanged);
            }
            ui.end_row();
            form::row_hint(ui, theme, &s.t("settings-audit-months-hint"));
        });
    });
    drop(settings);
    state.confirm_clear(ui.ctx(), theme, s);
}

impl AuditPageState {
    /// Take a finished read, and start one when records were added since.
    fn follow(&mut self, ctx: &egui::Context, s: &Services) {
        let answer = match &self.reading {
            Some((rev, slot)) => slot.lock().take().map(|r| (*rev, r)),
            None => None,
        };
        if let Some((rev, r)) = answer {
            self.reading = None;
            self.revision = Some(rev);
            self.shown = None;
            match r {
                Ok((records, bad)) => {
                    self.records = Arc::new(records);
                    self.bad = bad;
                    self.error = None;
                }
                Err(e) => self.error = Some(e),
            }
        }
        let now = s.audit.revision();
        if self.reading.is_none() && self.revision != Some(now) {
            let slot = Arc::new(Mutex::new(None));
            self.reading = Some((now, slot.clone()));
            let audit = s.audit.clone();
            // An idle window draws no frame, so the end of the work asks
            // for the one that shows it.
            let ctx = ctx.clone();
            s.runtime.spawn_blocking(move || {
                let r = audit.read().map_err(|e| e.to_string()).map(|(mut r, bad)| {
                    r.reverse();
                    (r, bad)
                });
                *slot.lock() = Some(r);
                ctx.request_repaint();
            });
        }
        if let Some((records, path)) = self.export.take_one() {
            let (done, ctx) = (self.done.clone(), ctx.clone());
            let n = records.len().to_string();
            let ok = s.i18n.t_args(
                "audit-exported",
                &[("n", &n), ("path", &path.display().to_string())],
            );
            s.runtime.spawn_blocking(move || {
                let r = export(&path, &records);
                *done.lock() = Some(r.map(|()| ok).map_err(|e| e.to_string()));
                ctx.request_repaint();
            });
        }
    }

    fn filter_row(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        s: &Services,
        icons: &[(&'static str, &'static str)],
    ) {
        let records = self.records.clone();
        let tools = distinct(&records, |r| &r.tool);
        let connections = distinct(&records, |r| &r.connection);
        let environments = distinct(&records, |r| &r.environment);
        let f = &mut self.filters;
        form::centred_row_wrapped(ui, |ui| {
            let glyph = |id: &str| {
                let icon = icons.iter().find(|(i, _)| *i == id).map(|(_, g)| *g);
                Mark::glyph(
                    icon.unwrap_or(ph::APP_WINDOW),
                    Some(crate::app::activity_colour(id)),
                )
            };
            let all = Mark::glyph(ph::FUNNEL, Some(theme.text_muted));
            choice(
                ui,
                "audit-tool",
                &mut f.tool,
                &tools,
                (s.t("audit-any-tool"), all.clone()),
                |id| (tool_name(s, id), glyph(id)),
            );
            choice(
                ui,
                "audit-connection",
                &mut f.connection,
                &connections,
                (s.t("audit-any-connection"), all.clone()),
                |name| {
                    let mark = Mark::glyph(ph::PLUGS_CONNECTED, Some(palette8::by_name(name)));
                    (name.to_string(), mark)
                },
            );
            choice(
                ui,
                "audit-environment",
                &mut f.environment,
                &environments,
                (s.t("audit-any-environment"), all.clone()),
                |name| {
                    let mark =
                        Mark::glyph(ph::GLOBE_HEMISPHERE_WEST, Some(palette8::by_name(name)));
                    (name.to_string(), mark)
                },
            );
            let outcomes = [Outcome::Ok, Outcome::Failed, Outcome::Refused];
            choice(
                ui,
                "audit-outcome",
                &mut f.outcome,
                &outcomes,
                (s.t("audit-any-outcome"), all),
                |o| {
                    let mark = Mark::glyph(ph::CIRCLE, Some(outcome_colour(theme, *o)));
                    (s.t(outcome_key(*o)), mark)
                },
            );
            let clock = || Mark::glyph(ph::CLOCK, Some(theme.secondary));
            form::mark_combo(
                ui,
                egui::ComboBox::from_id_salt("audit-since"),
                clock(),
                s.t(f.since.key()),
                |ui| {
                    for since in Since::ALL {
                        form::mark_selectable_value(
                            ui,
                            &mut f.since,
                            since,
                            clock(),
                            s.t(since.key()),
                        );
                    }
                },
            );
        });
    }

    fn list(&mut self, ui: &mut egui::Ui, theme: &Theme, s: &Services) {
        if self.shown.as_ref().is_none_or(|(f, ..)| *f != self.filters) {
            let shown = self.filters.pass(&self.records, chrono::Utc::now());
            let rows = shown
                .iter()
                .map(|&i| {
                    let r = &self.records[i];
                    vec![
                        local_time(&r.at),
                        s.t(outcome_key(r.outcome)),
                        tool_name(s, &r.tool),
                        r.connection.clone(),
                        r.environment.clone(),
                        r.verb.clone(),
                        // A statement names its own table.
                        if r.target.is_empty() {
                            r.detail.clone()
                        } else {
                            r.target.clone()
                        },
                    ]
                })
                .collect();
            self.shown = Some((self.filters.clone(), shown, rows));
            self.table.selected = None;
        }
        let Some((_, shown, rows)) = &self.shown else {
            return;
        };
        if let Some(e) = &self.error {
            form::note(ui, theme, ph::WARNING, &hs_core::fmt::sentence(e));
            ui.add_space(form::ROW_GAP);
        }
        for (n, key) in [
            (s.audit.lost(), "audit-lost"),
            (self.bad as u64, "audit-bad-lines"),
        ] {
            if n > 0 {
                let text = s.i18n.t_args(key, &[("n", &n.to_string())]);
                form::note(ui, theme, ph::WARNING, &text);
                ui.add_space(form::ROW_GAP);
            }
        }
        let columns = [
            ("audit-col-time", 160.0),
            ("audit-col-outcome", 90.0),
            ("audit-col-tool", 110.0),
            ("audit-col-connection", 150.0),
            ("audit-col-environment", 110.0),
            ("audit-col-verb", 120.0),
            ("audit-col-target", 440.0),
        ]
        .map(|(key, w)| ColumnSpec::new(s.t(key), w));
        let empty = if self.revision.is_none() {
            s.t("audit-reading")
        } else if self.records.is_empty() {
            s.t("audit-empty")
        } else {
            s.t("audit-none-match")
        };
        let copy = s.t("table-copy-row");
        let table = DataTable {
            theme,
            columns: &columns,
            rows,
            row_height: hs_ui::table::row_height(),
            show_filter: true,
            copy_row_label: &copy,
            built_in_menu: true,
            row_icons: None,
            empty_hint: Some(&empty),
        };
        let height = if rows.is_empty() { 120.0 } else { TABLE_HEIGHT };
        let size = egui::vec2(ui.available_width(), height);
        ui.allocate_ui_with_layout(size, egui::Layout::top_down(egui::Align::Min), |ui| {
            ui.set_min_size(size);
            let colour = |row: usize, col: usize| {
                (col == 1).then(|| outcome_colour(theme, self.records[shown[row]].outcome))
            };
            table.show_coloured(ui, &mut self.table, &colour);
        });
        ui.add_space(form::PANE_GAP);
        let picked = self.table.selected.and_then(|i| shown.get(i));
        match picked.map(|&i| &self.records[i]) {
            Some(r) => {
                ui.separator();
                ui.add_space(form::PANE_GAP);
                detail(ui, theme, s, r);
            }
            None if !rows.is_empty() => form::hint(ui, theme, &s.t("audit-pick-row")),
            None => {}
        }
    }

    fn actions(&mut self, ui: &mut egui::Ui, theme: &Theme, s: &Services) {
        form::centred_row_wrapped(ui, |ui| {
            let some = self
                .shown
                .as_ref()
                .is_some_and(|(_, rows, _)| !rows.is_empty());
            let export = s.t("audit-export");
            let export = ui.add_enabled(some, |ui: &mut egui::Ui| {
                form::button(ui, theme, ph::EXPORT, &export)
            });
            if export.clicked() {
                self.ask_export(theme, s);
            }
            let clear = format!("{} {}", ph::BROOM, s.t("audit-clear"));
            let clear = ui.add_enabled(!self.records.is_empty(), |ui: &mut egui::Ui| {
                form::danger_button(ui, theme, &clear)
            });
            if clear.clicked() {
                self.clearing = Some(String::new());
            }
        });
    }

    /// Export what the filters show, in the order it is shown.
    fn ask_export(&mut self, theme: &Theme, s: &Services) {
        let Some((_, shown, rows)) = &self.shown else {
            return;
        };
        let table = DataTable {
            theme,
            columns: &[],
            rows,
            row_height: 0.0,
            show_filter: true,
            copy_row_label: "",
            built_in_menu: false,
            row_icons: None,
            empty_hint: None,
        };
        let records = table
            .order(&self.table)
            .into_iter()
            .map(|i| self.records[shown[i]].clone())
            .collect();
        let (csv, lines) = (s.t("audit-export-csv"), s.t("audit-export-jsonl"));
        self.export.ask(records, || {
            Dialog::new()
                .set_file_name("audit-log.csv")
                .add_filter(csv, &["csv"])
                .add_filter(lines, &["jsonl"])
                .save_file()
        });
    }

    fn confirm_clear(&mut self, ctx: &egui::Context, theme: &Theme, s: &Services) {
        let Some(mut typed) = self.clearing.take() else {
            return;
        };
        let answer = dialog::typed_confirm(
            ctx,
            theme,
            "audit-clear",
            &TypedConfirm {
                title: &s.t("audit-clear-title"),
                body: &s.t("audit-clear-body"),
                name: &s.t("audit-clear-word"),
                ok_label: &format!("{} {}", ph::BROOM, s.t("audit-clear")),
                cancel_label: &s.t("cancel"),
            },
            &mut typed,
        );
        match answer {
            DialogResult::Open => self.clearing = Some(typed),
            DialogResult::Cancel => {}
            DialogResult::Ok => {
                let (audit, done) = (s.audit.clone(), self.done.clone());
                let ctx = ctx.clone();
                let base = Record {
                    workspace: s.workspace.read().meta.name.clone(),
                    tool: "app".into(),
                    ..Default::default()
                };
                let ok = s.t("audit-cleared");
                s.runtime.spawn_blocking(move || {
                    let r = audit.clear(base);
                    *done.lock() = Some(r.map(|()| ok).map_err(|e| e.to_string()));
                    ctx.request_repaint();
                });
            }
        }
    }
}

/// One picked record in full.
fn detail(ui: &mut egui::Ui, theme: &Theme, s: &Services, r: &Record) {
    let protected = if r.protected {
        s.i18n
            .t_args("audit-protected-env", &[("env", &r.environment)])
    } else {
        r.environment.clone()
    };
    let facts = [
        ("audit-col-time", local_time(&r.at)),
        ("audit-col-outcome", s.t(outcome_key(r.outcome))),
        ("audit-error", r.error.clone()),
        ("audit-col-verb", r.verb.clone()),
        ("audit-col-target", r.target.clone()),
        ("audit-detail", r.detail.clone()),
        ("audit-col-tool", tool_name(s, &r.tool)),
        ("audit-col-connection", r.connection.clone()),
        ("audit-col-environment", protected),
        ("audit-workspace", r.workspace.clone()),
        ("audit-user", r.os_user.clone()),
    ];
    let facts: Vec<(String, String)> = facts
        .into_iter()
        .filter(|(_, v)| !v.is_empty())
        .map(|(k, v)| (s.t(k), v))
        .collect();
    form::detail_table(
        ui,
        theme,
        ("audit-detail", &r.at),
        facts.iter().map(|(k, v)| (k.as_str(), v.as_str())),
    );
}

/// A dropdown of `values` under an "all" row.
fn choice<V: Clone + PartialEq>(
    ui: &mut egui::Ui,
    id: &'static str,
    picked: &mut Option<V>,
    values: &[V],
    all: (String, Mark),
    words: impl Fn(&V) -> (String, Mark),
) {
    let (text, mark) = picked.as_ref().map_or_else(|| all.clone(), &words);
    let combo = form::growing_combo(ui, egui::Id::new(id));
    form::mark_combo(ui, combo, mark, text, |ui| {
        form::mark_selectable_value(ui, picked, None, all.1, all.0);
        for v in values {
            let (text, mark) = words(v);
            form::mark_selectable_value(ui, picked, Some(v.clone()), mark, text);
        }
    });
}

/// The values a field has among the records, each once, by name.
fn distinct(records: &[Record], of: impl Fn(&Record) -> &String) -> Vec<String> {
    let set: std::collections::BTreeSet<&String> =
        records.iter().map(of).filter(|v| !v.is_empty()).collect();
    set.into_iter().cloned().collect()
}

/// Write the records as CSV, or as JSON lines when the file is named so.
fn export(path: &Path, records: &[Record]) -> std::io::Result<()> {
    let lines = path.extension().is_some_and(|x| x == "jsonl");
    let mut out = String::new();
    if !lines {
        out.push_str(
            "at,workspace,tool,connection_id,connection,environment,protected,verb,target,detail,outcome,error,os_user\r\n",
        );
    }
    for r in records {
        if lines {
            out.push_str(&serde_json::to_string(r).map_err(std::io::Error::other)?);
            out.push('\n');
            continue;
        }
        let outcome = match r.outcome {
            Outcome::Ok => "ok",
            Outcome::Failed => "failed",
            Outcome::Refused => "refused",
        };
        let protected = r.protected.to_string();
        let cells = [
            &r.at,
            &r.workspace,
            &r.tool,
            &r.connection_id,
            &r.connection,
            &r.environment,
            &protected,
            &r.verb,
            &r.target,
            &r.detail,
            outcome,
            &r.error,
            &r.os_user,
        ];
        let cells: Vec<String> = cells.iter().map(|c| csv_cell(c)).collect();
        out.push_str(&cells.join(","));
        out.push_str("\r\n");
    }
    std::fs::write(path, out)
}

/// One CSV cell. A server names some of these: one that a spreadsheet would
/// run as a formula is led by an apostrophe.
fn csv_cell(text: &str) -> String {
    let formula = text.starts_with(['=', '+', '-', '@']);
    let text = if formula {
        format!("'{text}")
    } else {
        text.to_string()
    };
    if text.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(at: &str, tool: &str, environment: &str, outcome: Outcome) -> Record {
        Record {
            at: at.into(),
            tool: tool.into(),
            environment: environment.into(),
            outcome,
            detail: "a \"b\", c".into(),
            ..Default::default()
        }
    }

    #[test]
    fn the_filters_narrow_together() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-12-28T12:00:00Z")
            .expect("a time")
            .to_utc();
        let all = [
            record("2026-12-28T11:00:00.000Z", "db", "Prod", Outcome::Refused),
            record("2026-12-27T13:00:00.000Z", "db", "Dev", Outcome::Ok),
            record("2026-12-20T11:00:00.000Z", "redis", "Prod", Outcome::Ok),
        ];
        let shown = |f: Filters| f.pass(&all, now);
        assert_eq!(shown(Filters::default()), [0, 1, 2]);
        let tool = Some("db".to_string());
        assert_eq!(
            shown(Filters {
                tool: tool.clone(),
                ..Default::default()
            }),
            [0, 1]
        );
        assert_eq!(
            shown(Filters {
                tool,
                environment: Some("Prod".into()),
                outcome: Some(Outcome::Refused),
                since: Since::Day,
                ..Default::default()
            }),
            [0]
        );
        assert_eq!(
            shown(Filters {
                since: Since::Week,
                ..Default::default()
            }),
            [0, 1]
        );
    }

    #[test]
    fn an_export_is_csv_or_json_lines_by_its_name() {
        let tmp = tempfile::tempdir().expect("a folder");
        let all = [record(
            "2026-12-28T11:00:00.000Z",
            "db",
            "Prod",
            Outcome::Failed,
        )];
        let csv = tmp.path().join("a.csv");
        export(&csv, &all).expect("csv");
        let text = std::fs::read_to_string(csv).expect("read");
        let row = text.lines().nth(1).expect("a row");
        assert!(row.contains(r#","a ""b"", c",failed,"#), "{row}");
        assert_eq!(csv_cell("=1+1"), "'=1+1");
        let lines = tmp.path().join("a.jsonl");
        export(&lines, &all).expect("json lines");
        let text = std::fs::read_to_string(lines).expect("read");
        let back: Record = serde_json::from_str(text.trim()).expect("a record");
        assert_eq!(back, all[0]);
    }
}
